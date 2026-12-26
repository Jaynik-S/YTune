//! The Explorer dialog loads shell extensions that remain resident after close.
//! Run it on demand in a copy of this executable. Only the selected path goes
//! through its anonymous stdout pipe. File contents stay in the main process.
use super::*;
use std::{
    env,
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::Command,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const COOKIE: &str = "--pick-pearlite-cookies";
const THEME: &str = "--pick-pearlite-theme";

pub(super) fn mode() -> Option<bool> {
    match env::args_os().nth(1)?.to_str()? {
        COOKIE => Some(false),
        THEME => Some(true),
        _ => None,
    }
}
pub(super) fn show(owner: HWND, theme: bool) -> Result<()> {
    if owner.is_null() {
        return Ok(());
    }
    let mut path = vec![0u16; 32768];
    let filter = wide(if theme {
        "PearLite theme\0*.json\0All files\0*.*\0"
    } else {
        "Netscape cookies\0*.txt\0All files\0*.*\0"
    });
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } != 0 {
        let n = path.iter().position(|&x| x == 0).unwrap_or(path.len());
        let bytes: Vec<_> = path[..n].iter().flat_map(|x| x.to_le_bytes()).collect();
        std::io::stdout().write_all(&bytes)?;
    } else {
        ensure!(
            unsafe { CommDlgExtendedError() } == 0,
            "File picker failed to open"
        );
    }
    Ok(())
}

pub(super) fn read(theme: bool) -> Result<Option<Vec<u8>>> {
    let out = Command::new(env::current_exe()?)
        .arg(if theme { THEME } else { COOKIE })
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    ensure!(out.status.success(), "Could not open file picker.");
    if out.stdout.is_empty() {
        return Ok(None);
    }
    let (pairs, tail) = out.stdout.as_chunks::<2>();
    ensure!(tail.is_empty(), "Unexpected file selection.");
    let path: Vec<u16> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    let mut data = Vec::new();
    fs::File::open(OsString::from_wide(&path))?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= 4 * 1024 * 1024, "File too large.");
    Ok(Some(data))
}
