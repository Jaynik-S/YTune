#![windows_subsystem = "windows"]

#[cfg(not(windows))]
compile_error!("PearLite requires Windows.");

#[cfg(windows)]
fn main() {
    if let Err(e) = pearlite::ui::run() {
        use windows_sys::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW},
            core::w,
        };
        let message: Vec<_> = format!("{e:#}").encode_utf16().chain([0]).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                w!("PearLite"),
                MB_ICONERROR,
            );
        }
    }
}
