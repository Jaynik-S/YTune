//! Short-lived yt-dlp jobs. URLs and sign-in headers never enter logs or settings.
use crate::{
    api,
    auth::{Session, now},
    net,
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::null,
    thread,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{JobObjects::*, SystemInformation::GetSystemDirectoryW, Threading::*},
};

const BEST: &str = "ba[protocol=https][abr>=200]/ba[protocol=https][ext=m4a]/ba[protocol=https]";
const AAC: &str = "ba[protocol=https][ext=m4a]";
const CACHE_LIMIT: usize = 32;
const MAX_AGE: u64 = 30 * 60;
const BUNDLE: &str = "yt-dlp-bin";
const EXECUTABLES: [&str; 3] = ["yt-dlp.exe", "yt-dlp_arm64.exe", "yt-dlp_x86.exe"];

fn bundled(dir: &Path) -> Option<PathBuf> {
    if !dir.join("_internal").is_dir() {
        return None;
    }
    EXECUTABLES
        .iter()
        .map(|name| dir.join(name))
        .find(|p| p.is_file())
}

pub fn locate(dir: &Path) -> Option<PathBuf> {
    if dir.is_absolute()
        && let Some(bin) = bundled(&dir.join(BUNDLE))
    {
        return Some(bin);
    }
    let exe = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned));
    let path = env::var_os("PATH").unwrap_or_default();
    std::iter::once(dir.to_owned())
        .chain(exe)
        .chain(env::split_paths(&path))
        .filter(|d| d.is_absolute())
        .flat_map(|d| EXECUTABLES.map(|name| d.join(name)))
        .find(|p| p.is_file())
}

// Use the OS archive tool by absolute path, never a program from the working directory.
fn system_tar() -> Option<PathBuf> {
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let tar = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])).join("tar.exe");
    tar.is_file().then_some(tar)
}

fn install_bundle(dir: &Path, archive: &Path, tar: &Path) -> Result<()> {
    let active = dir.join(BUNDLE);
    let stage = dir.join(format!("yt-dlp-stage-{:016x}", fastrand::u64(..)));
    let old = stage.with_extension("old");
    fs::create_dir(&stage)?;
    let install = || -> Result<()> {
        let status = Command::new(tar)
            .creation_flags(CREATE_NO_WINDOW)
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(&stage)
            .env_remove("TAR_OPTIONS")
            .status()?;
        ensure!(status.success(), "Could not unpack yt-dlp");
        let bin = bundled(&stage).context("Invalid yt-dlp bundle")?;
        let check = Command::new(bin)
            .creation_flags(CREATE_NO_WINDOW)
            .args(["--ignore-config", "--no-plugin-dirs", "--version"])
            .output()?;
        ensure!(
            check.status.success() && !check.stdout.is_empty(),
            "Could not start new yt-dlp"
        );
        fs::write(stage.join(".ytune-managed"), b"")?;
        let replacing = active.exists();
        if replacing {
            ensure!(
                active.join(".ytune-managed").is_file(),
                "Unmanaged yt-dlp directory"
            );
            fs::rename(&active, &old).context("Close active yt-dlp jobs and retry")?;
        }
        if let Err(e) = fs::rename(&stage, &active) {
            if replacing {
                fs::rename(&old, &active).context("Could not restore yt-dlp bundle")?;
            }
            return Err(e.into());
        }
        if replacing {
            let _ = fs::remove_dir_all(&old);
        }
        Ok(())
    };
    let result = install();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

pub fn update(dir: &Path) -> Result<()> {
    let tar = system_tar();
    ensure!(
        tar.is_some() || bundled(&dir.join(BUNDLE)).is_none(),
        "Windows tar is required to update this yt-dlp bundle"
    );
    let (archive, standalone) = if cfg!(target_arch = "aarch64") {
        ("yt-dlp_win_arm64.zip", "yt-dlp_arm64.exe")
    } else if cfg!(target_arch = "x86") {
        ("yt-dlp_win_x86.zip", "yt-dlp_x86.exe")
    } else {
        ("yt-dlp_win.zip", "yt-dlp.exe")
    };
    let asset = if tar.is_some() { archive } else { standalone };
    let http = net::agent(100, 6);
    let base = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
    let sums = http
        .get(format!("{base}/SHA2-256SUMS"))
        .call()?
        .into_body()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()?;
    let expected = sums
        .lines()
        .find_map(|l| {
            let mut parts = l.split_whitespace();
            let hash = parts.next()?;
            (parts.next()?.trim_start_matches('*') == asset).then_some(hash)
        })
        .context("Missing release checksum")?;
    let temp = dir.join(format!("yt-dlp-{:016x}.part", fastrand::u64(..)));
    let download = || -> Result<()> {
        let mut stream = http
            .get(format!("{base}/{asset}"))
            .call()?
            .into_body()
            .into_reader()
            .take(80 * 1024 * 1024);
        let mut hash = Sha256::new();
        let mut buf = [0u8; 32768];
        let mut f = fs::File::create_new(&temp)?;
        loop {
            let n = stream.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            f.write_all(&buf[..n])?;
        }
        drop(f);
        ensure!(
            format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected),
            "Download checksum mismatch"
        );
        if let Some(tar) = &tar {
            install_bundle(dir, &temp, tar)?;
        } else {
            fs::rename(&temp, dir.join("yt-dlp.exe"))?;
        }
        Ok(())
    };
    let result = download();
    let _ = fs::remove_file(temp);
    result
}

#[derive(Clone)]
pub struct Stream {
    pub url: String,
    pub quality: String,
    expires: u64,
}

fn quality(codec: &str, rate: &str) -> String {
    let name = match codec.split('.').next() {
        Some("mp4a" | "aac") => "AAC",
        Some("opus") => "Opus",
        Some("vorbis") => "Vorbis",
        _ => "Audio",
    };
    match rate.parse::<f64>() {
        Ok(n) if (1.0..=10000.0).contains(&n) => format!("{name} · {n:.0} kbps"),
        _ if name == "Audio" => "Quality unavailable".into(),
        _ => format!("{name} · Bitrate unavailable"),
    }
}

impl Stream {
    #[cfg(test)]
    pub(crate) fn fixture(url: String) -> Self {
        Self {
            url,
            quality: "AAC · Test signal".into(),
            expires: now() + 60,
        }
    }
    fn parse(output: &str, time: u64) -> Result<Self> {
        ensure!(!output.contains(['\n', '\r']), "Unexpected resolver output");
        let mut fields = output.split('\t');
        let url = fields.next().unwrap_or_default();
        let codec = fields.next().unwrap_or_default();
        let rate = fields.next().unwrap_or_default();
        ensure!(fields.next().is_none(), "Unexpected resolver output");
        let (host, _) = url
            .strip_prefix("https://")
            .and_then(|s| s.split_once('/'))
            .context("No direct audio stream")?;
        ensure!(
            host.ends_with(".googlevideo.com")
                && host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
            "Unexpected stream address"
        );
        let expires = url
            .split(['?', '&'])
            .find_map(|p| p.strip_prefix("expire=")?.parse::<u64>().ok())
            .map(|t| t.saturating_sub(90))
            .unwrap_or(time + 180)
            .min(time + MAX_AGE);
        ensure!(expires > time, "Stream expired. Try again.");
        Ok(Self {
            url: url.into(),
            quality: quality(codec, rate),
            expires,
        })
    }
}
#[derive(Default)]
pub struct Cache(VecDeque<(String, Stream)>);
impl Cache {
    pub fn get(&mut self, id: &str) -> Option<Stream> {
        let now = now();
        self.0.retain(|(_, s)| s.expires > now);
        self.0.iter().find(|(k, _)| k == id).map(|(_, s)| s.clone())
    }
    pub fn forget(&mut self, id: &str) {
        self.0.retain(|(k, _)| k != id)
    }
    pub fn insert(&mut self, id: String, stream: Stream) {
        self.forget(&id);
        self.0.push_front((id, stream));
        self.0.truncate(CACHE_LIMIT);
    }
}

fn handle(raw: HANDLE) -> Result<OwnedHandle> {
    if raw.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}
pub struct Cancel(OwnedHandle);
impl Cancel {
    pub fn new() -> Result<Self> {
        Ok(Self(handle(unsafe { CreateEventW(null(), 1, 0, null()) })?))
    }
    pub fn signal(&self) {
        unsafe {
            SetEvent(self.0.as_raw_handle());
        }
    }
}

// Closing the job kills the resolver and any helper it launched, even on app exit.
fn job() -> Result<OwnedHandle> {
    let h = handle(unsafe { CreateJobObjectW(null(), null()) })?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            h.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(h)
}

fn config_input(session: &Session) -> String {
    // yt-dlp parses config stdin using shlex. The URL uses youtube.com so the
    // resolver scopes this cookie jar to YouTube and its subdomains.
    format!(
        "--add-headers 'Cookie:{}'\n",
        session.header().replace('\'', "'\\''")
    )
}

// Never surface raw stderr: extractor diagnostics can contain signed URLs,
// file paths and authentication data. Keep actionable failure classes only.
fn diagnostic(bytes: &[u8]) -> &'static str {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if text.contains("sign in") || text.contains("cookies are no longer valid") {
        "YouTube needs sign-in. Import fresh cookies in Settings."
    } else if text.contains("javascript runtime") || text.contains("challenge solving") {
        "Check Deno on PATH and update yt-dlp in Settings."
    } else if text.contains("not available in your country") {
        "This song is unavailable in your region."
    } else if text.contains("unavailable") || text.contains("private video") {
        "This song is unavailable. Try another track."
    } else {
        "No audio stream. Update yt-dlp, check Deno or refresh your cookies."
    }
}

pub fn resolve(
    dir: &Path,
    id: &str,
    session: Option<&Session>,
    aac: bool,
    cancel: &Cancel,
) -> Result<Stream> {
    ensure!(api::valid_id(id), "Invalid track identifier");
    let bin = locate(dir).context("Install yt-dlp in Settings to play music.")?;
    let start = Instant::now();
    for skip_manifests in [true, false] {
        ensure!(
            unsafe { WaitForSingleObject(cancel.0.as_raw_handle(), 0) } == WAIT_TIMEOUT,
            "Cancelled"
        );
        let mut cmd = command(&bin, id, aac);
        if skip_manifests {
            cmd.args(["--extractor-args", "youtube:skip=hls,dash"]);
        }
        if let Some(stream) = attempt(cmd, session, cancel, start)? {
            return Ok(stream);
        }
    }
    bail!("No audio stream. Update yt-dlp, check Deno or refresh your cookies.")
}

// Only retry a missing format. Never double an authentication or network failure.
fn missing_format(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("requested format is not available") || text.contains("no video formats found")
}

fn command(bin: &Path, id: &str, aac: bool) -> Command {
    let mut cmd = Command::new(bin);
    cmd.args([
        "--ignore-config",
        "--no-plugin-dirs",
        "--no-cache-dir",
        "--no-playlist",
        "--simulate",
        "--no-warnings",
        "--socket-timeout",
        "10",
        "--retries",
        "1",
        "--extractor-retries",
        "1",
        "-f",
        if aac { AAC } else { BEST },
        "--print",
        // Every selected format is audio-only, so total bitrate is a
        // useful fallback when the extractor omits the audio bitrate.
        "%(url)s\t%(acodec)s\t%(abr,tbr)s",
    ]);
    cmd.arg(format!("https://youtube.com/watch?v={id}"));
    cmd
}

fn attempt(
    mut cmd: Command,
    session: Option<&Session>,
    cancel: &Cancel,
    start: Instant,
) -> Result<Option<Stream>> {
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if session.is_some() {
        cmd.args(["--config-locations", "-"]).stdin(Stdio::piped());
    }
    let job = job()?;
    let mut child = cmd.spawn().context("Could not start yt-dlp")?;
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        let _ = child.kill();
        let _ = child.wait();
        bail!("Windows could not isolate yt-dlp")
    }
    if let (Some(session), Some(mut pipe)) = (session, child.stdin.take()) {
        let data = config_input(session);
        thread::spawn(move || {
            let _ = pipe.write_all(data.as_bytes());
        });
    }
    let output = child.stdout.take().context("Missing yt-dlp output")?;
    let stderr = child.stderr.take().context("Missing yt-dlp status")?;
    let reason = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.take(65536).read_to_end(&mut bytes);
        bytes
    });
    let reader = thread::spawn(move || {
        let mut s = String::new();
        BufReader::new(output.take(65536))
            .read_line(&mut s)
            .map(|_| s)
    });
    let wait = |handle| -> Result<()> {
        let handles = [cancel.0.as_raw_handle(), handle];
        let remaining = 45000u128.saturating_sub(start.elapsed().as_millis()) as u32;
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, remaining) } {
            WAIT_TIMEOUT => bail!("yt-dlp timed out. Check your connection and try again."),
            WAIT_OBJECT_0 => bail!("Cancelled"),
            n if n == WAIT_OBJECT_0 + 1 => Ok(()),
            _ => bail!("Could not wait for yt-dlp"),
        }
    };
    wait(reader.as_raw_handle())?;
    let output = reader
        .join()
        .map_err(|_| anyhow::anyhow!("yt-dlp stopped unexpectedly"))??;
    if !output.is_empty() {
        ensure!(output.ends_with('\n'), "Incomplete resolver output");
        let stream = Stream::parse(output.trim_end(), now())?;
        // A single ID and a single selected format produce one complete line.
        // Keep the job alive during PyInstaller cleanup, but bound its lifetime.
        thread::spawn(move || {
            unsafe { WaitForSingleObject(child.as_raw_handle(), 5000) };
            drop(job);
            let _ = child.wait();
        });
        return Ok(Some(stream));
    }
    wait(child.as_raw_handle())?;
    drop(job);
    let _ = child.wait()?;
    let stderr = reason.join().unwrap_or_default();
    if missing_format(&stderr) {
        return Ok(None);
    }
    bail!("{}", diagnostic(&stderr))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(script: &str) -> Command {
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        cmd
    }
    #[test]
    fn returns_validated_line_before_exit_and_honors_cancellation() {
        let cancel = Cancel::new().unwrap();
        let t = Instant::now();
        let cmd = fixture("Write-Output 'https://abc.googlevideo.com/v'; Start-Sleep -Seconds 5");
        let stream = attempt(cmd, None, &cancel, t).unwrap().unwrap();
        assert_eq!(stream.url, "https://abc.googlevideo.com/v");
        assert!(t.elapsed().as_secs() < 5);
        cancel.signal();
        let cmd = fixture("Start-Sleep -Seconds 5");
        let err = attempt(cmd, None, &cancel, Instant::now()).err().unwrap();
        assert_eq!(err.to_string(), "Cancelled");
    }
    #[test]
    fn only_format_failures_request_manifest_retry() {
        let cancel = Cancel::new().unwrap();
        let cmd =
            fixture("[Console]::Error.WriteLine('Requested format is not available'); exit 1");
        assert!(
            attempt(cmd, None, &cancel, Instant::now())
                .unwrap()
                .is_none()
        );
        assert!(!missing_format(b"Sign in to confirm"));
        assert!(!missing_format(b"Video unavailable"));
        let cmd = fixture("Write-Output 'https://example.com/v'");
        assert!(attempt(cmd, None, &cancel, Instant::now()).is_err());
    }
    #[test]
    fn quality_stays_with_the_cached_stream_and_omits_untrusted_fields() {
        let url = "https://abc.googlevideo.com/videoplayback?x=1";
        let stream = Stream::parse(&format!("{url}\tmp4a.40.2\t255.8"), now()).unwrap();
        assert_eq!(stream.url, url);
        let mut cache = Cache::default();
        cache.insert("a".into(), stream);
        let next = Stream::parse(&format!("{url}\topus\t130"), now()).unwrap();
        cache.insert("b".into(), next);
        assert_eq!(cache.get("a").unwrap().quality, "AAC · 256 kbps");
        assert_eq!(cache.get("b").unwrap().quality, "Opus · 130 kbps");
        assert_eq!(quality("unknown-secret", "NaN"), "Quality unavailable");
        assert_eq!(quality("opus", "NA"), "Opus · Bitrate unavailable");
        assert!(Stream::parse(&format!("{url}\topus\t130\n{url}"), now()).is_err());
    }
    #[test]
    fn bounded_cache_and_expiry_margin() {
        let now = now();
        let url = format!(
            "https://abc.googlevideo.com/videoplayback?x=1&expire={}",
            now + 200
        );
        let s = Stream::parse(&url, now).unwrap();
        assert_eq!(s.expires, now + 110);
        assert!(Stream::parse(&url, now + 150).is_err());
        assert!(Stream::parse("https://example.com/v", now).is_err());
        let mut cache = Cache::default();
        let long = format!("https://abc.googlevideo.com/v?expire={}", now + 7200);
        assert_eq!(Stream::parse(&long, now).unwrap().expires, now + 1800);
        assert_eq!(
            Stream::parse("https://abc.googlevideo.com/v", now)
                .unwrap()
                .expires,
            now + 180
        );
        for i in 0..=CACHE_LIMIT {
            cache.insert(i.to_string(), s.clone())
        }
        assert!(cache.get("0").is_none());
        assert!(cache.get("1").is_some());
        assert!(cache.get(&CACHE_LIMIT.to_string()).is_some());
    }
    #[test]
    fn stdin_escapes_quotes() {
        let s = Session::parse("SAPISID=test'quoted").unwrap();
        assert_eq!(
            config_input(&s),
            "--add-headers 'Cookie:SAPISID=test'\\''quoted'\n"
        );
    }
    #[test]
    fn sign_in_errors_are_actionable_and_redacted() {
        let msg = diagnostic(b"Sign in to confirm you're not a bot. https://host/?secret=123");
        assert!(msg.contains("Settings"));
        assert!(!msg.contains("secret"));
    }
    #[test]
    fn incomplete_bundle_does_not_displace_standalone() {
        let dir = env::temp_dir().join(format!("ytune-locate-{}", fastrand::u64(..)));
        let bundle = dir.join(BUNDLE);
        fs::create_dir_all(&bundle).unwrap();
        let standalone = dir.join("yt-dlp.exe");
        let extracted = bundle.join("yt-dlp_arm64.exe");
        fs::write(&standalone, b"").unwrap();
        fs::write(&extracted, b"").unwrap();
        assert_eq!(locate(&dir), Some(standalone));
        fs::create_dir(bundle.join("_internal")).unwrap();
        assert_eq!(locate(&dir), Some(extracted));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    #[ignore = "downloads the official yt-dlp release to an isolated temporary directory"]
    fn update_install() {
        let dir = env::temp_dir().join(format!("ytune-update-{}", fastrand::u64(..)));
        fs::create_dir(&dir).unwrap();
        if system_tar().is_some() {
            let old = dir.join(BUNDLE);
            fs::create_dir(&old).unwrap();
            fs::write(old.join(".ytune-managed"), b"").unwrap();
            fs::write(old.join("previous"), b"").unwrap();
        }
        update(&dir).unwrap();
        assert!(!dir.join(BUNDLE).join("previous").exists());
        let bin = locate(&dir).unwrap();
        if system_tar().is_some() {
            assert!(bin.starts_with(dir.join(BUNDLE)));
        } else {
            assert_eq!(bin, dir.join("yt-dlp.exe"));
        }
        assert!(fs::metadata(&bin).unwrap().len() > 1_000_000);
        assert!(
            Command::new(bin)
                .args(["--ignore-config", "--version"])
                .status()
                .unwrap()
                .success()
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
