//! Only invoked by Update & restart. Keep the verified file, helper and backup
//! beside the player so both installation and rollback use same-volume renames.
use crate::release::{self, Release};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{self, Command},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

const APPLY: &str = "--pearlite-apply";
const RESTART: &str = "--pearlite-restarted";
const RESTORED: &str = "--pearlite-restored";

fn directory(player: &Path, id: u64) -> PathBuf {
    player.with_file_name(format!(".pearlite-update-{id:016x}"))
}

fn retry<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..30 {
        match op() {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
    op()
}

fn validate_image(path: &Path) -> Result<()> {
    // Check the PE signature and machine type before asking the player to exit.
    let mut file = fs::File::open(path)?;
    let mut header = [0; 64];
    file.read_exact(&mut header)?;
    ensure!(&header[..2] == b"MZ", "Invalid update executable.");
    let offset = u32::from_le_bytes(header[60..].try_into().unwrap());
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe)?;
    let machine = if cfg!(target_arch = "aarch64") {
        0xaa64
    } else {
        0x8664
    };
    ensure!(
        &pe[..4] == b"PE\0\0" && u16::from_le_bytes([pe[4], pe[5]]) == machine,
        "Update is for a different Windows architecture."
    );
    Ok(())
}

pub struct Staged {
    dir: PathBuf,
    helper: PathBuf,
    sha256: String,
    launched: bool,
}

pub fn stage(release: Release) -> Result<Staged> {
    let player = env::current_exe()?;
    let dir = directory(&player, fastrand::u64(..));
    fs::create_dir(&dir).context("Move PearLite to a writable folder to update.")?;
    let staged = Staged {
        helper: dir.join(player.file_name().context("Missing player name")?),
        dir,
        sha256: release.sha256.clone(),
        launched: false,
    };
    let next = staged.dir.join("new.bin");
    release::download(&release, &next)?;
    validate_image(&next)?;
    fs::copy(player, &staged.helper).context("Could not prepare the update helper.")?;
    Ok(staged)
}

impl Staged {
    pub fn launch(mut self) -> Result<()> {
        Command::new(&self.helper)
            .arg(APPLY)
            .arg(process::id().to_string())
            .arg(&self.sha256)
            .spawn()
            .context("Could not start the update helper.")?;
        self.launched = true;
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.launched {
            let _ = fs::remove_file(self.dir.join("new.bin"));
            let _ = fs::remove_file(&self.helper);
            let _ = fs::remove_dir(&self.dir);
        }
    }
}

fn wait_for_exit(pid: u32) -> Result<()> {
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            let error = io::Error::last_os_error();
            // The parent may already have exited before the helper started.
            if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                return Ok(());
            }
            return Err(error.into());
        }
        let status = WaitForSingleObject(handle, 30_000);
        CloseHandle(handle);
        ensure!(
            status == WAIT_OBJECT_0,
            "PearLite did not exit. Update cancelled."
        );
    }
    Ok(())
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn start_and_confirm(player: &Path, id: u64) -> Result<()> {
    let ready = directory(player, id).join("ready");
    ensure!(!ready.try_exists()?, "Stale update confirmation.");
    let mut child = Command::new(player)
        .arg(RESTART)
        .arg(id.to_string())
        .spawn()?;
    let start = Instant::now();
    loop {
        if ready.is_file() {
            return Ok(());
        }
        ensure!(
            child.try_wait()?.is_none(),
            "New player exited before startup."
        );
        if start.elapsed() >= Duration::from_secs(30) {
            child.kill()?;
            child.wait()?;
            bail!("New player did not start in time.");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn install(player: &Path, id: u64, expected: &str) -> Result<()> {
    let dir = directory(player, id);
    let next = dir.join("new.bin");
    let backup = dir.join("previous.bin");
    ensure!(
        digest(&next)?.eq_ignore_ascii_case(expected),
        "Update changed after verification."
    );
    // Never move the installed EXE out of the way. Keep it at its original
    // path until the atomic rename succeeds, even if the disk is full.
    fs::hard_link(player, &backup).or_else(|_| {
        let mut out = fs::File::create_new(&backup)?;
        io::copy(&mut fs::File::open(player)?, &mut out)?;
        out.sync_all()
    })?;
    if let Err(e) = retry(|| fs::rename(&next, player)) {
        let _ = fs::remove_file(backup);
        return Err(e.into());
    }
    if let Err(e) = start_and_confirm(player, id) {
        retry(|| fs::rename(&backup, player))
            .with_context(|| format!("Restore PearLite manually from {}", backup.display()))?;
        return Err(e);
    }
    let _ = retry(|| fs::remove_file(&backup));
    let _ = fs::remove_file(dir.join("ready"));
    Ok(())
}

// The helper runs before the single-instance mutex, COM or the player UI.
pub fn run_helper() -> Result<bool> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(APPLY.as_ref()) {
        return Ok(false);
    }
    let pid = args
        .next()
        .context("Missing parent")?
        .to_string_lossy()
        .parse()?;
    let hash = args.next().context("Missing digest")?;
    let helper = env::current_exe()?;
    let dir = helper.parent().context("Missing staging folder")?;
    let id = dir
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix(".pearlite-update-"))
        .and_then(|s| u64::from_str_radix(s, 16).ok())
        .context("Invalid staging folder")?;
    let player = dir
        .parent()
        .context("Missing installation folder")?
        .join(helper.file_name().context("Missing executable name")?);
    ensure!(directory(&player, id) == dir, "Unexpected helper path.");
    wait_for_exit(pid)?;
    ensure!(
        digest(&helper)? == digest(&player)?,
        "Installed player has changed. Update cancelled."
    );
    if let Err(e) = install(&player, id, &hash.to_string_lossy()) {
        // Never launch an unconfirmed build if rollback itself failed.
        if digest(&helper)? != digest(&player)? {
            return Err(e);
        }
        let _ = fs::remove_file(dir.join("new.bin"));
        Command::new(player)
            .arg(RESTORED)
            .arg(id.to_string())
            .spawn()
            .context("Update failed. Please reopen PearLite.")?;
    }
    Ok(true)
}

// Called after the first window paint. Only an update restart does disk work.
pub fn confirm_startup() -> Option<&'static str> {
    let mut args = env::args_os().skip(1);
    let mode = args.next()?;
    let restored = mode == RESTORED;
    if !restored && mode != RESTART {
        return None;
    }
    let id = args.next()?.to_str()?.parse().ok()?;
    let player = env::current_exe().ok()?;
    let dir = directory(&player, id);
    let helper = dir.join(player.file_name()?);
    if !helper.is_file() {
        return None;
    }
    if !restored {
        fs::File::create_new(dir.join("ready")).ok()?;
    }
    thread::spawn(move || {
        // Windows releases the helper image after the helper exits.
        let _ = retry(|| fs::remove_file(&helper));
        let _ = fs::remove_dir(dir);
    });
    Some(if restored {
        "Update failed. Your previous version is still installed."
    } else {
        "PearLite updated."
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_windows_images_pass_preflight() {
        if cfg!(any(target_arch = "aarch64", target_arch = "x86_64")) {
            validate_image(&env::current_exe().unwrap()).unwrap();
        }
        let path = env::temp_dir().join(format!("pear-image-{}", fastrand::u64(..)));
        fs::write(&path, b"truncated").unwrap();
        assert!(validate_image(&path).is_err());
        let mut image = [0; 70];
        image[..2].copy_from_slice(b"MZ");
        image[60] = 64;
        image[64..].copy_from_slice(b"PE\0\0\x4c\x01"); // x86
        fs::write(&path, image).unwrap();
        assert!(validate_image(&path).is_err());
        fs::remove_file(path).unwrap();
    }
}
