use super::*;
use crate::config;
use std::{
    cell::RefCell,
    sync::{Arc, mpsc},
};
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
use windows_sys::{
    Win32::{
        Graphics::Dwm::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
    },
    core::w,
};

thread_local! {static HOST:RefCell<Option<Host>>=const{RefCell::new(None)};}
const CLASS: *const u16 = w!("YTune.Window.1");

pub fn run() -> Result<()> {
    if crate::update::run_helper()? {
        return Ok(());
    }
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if let Some(theme) = picker::mode() {
            return picker::show(FindWindowW(CLASS, null()), theme);
        }
        let mutex = CreateMutexW(null(), 0, w!("Local\\YTune.Instance.1"));
        ensure!(!mutex.is_null(), "Could not initialize YTune.");
        if GetLastError() == ERROR_ALREADY_EXISTS {
            for _ in 0..30 {
                let existing = FindWindowW(CLASS, null());
                if !existing.is_null() {
                    if IsIconic(existing) != 0 {
                        ShowWindow(existing, SW_RESTORE);
                    }
                    SetForegroundWindow(existing);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(35));
            }
            CloseHandle(mutex);
            return Ok(());
        }
        RoInitialize(RO_INIT_SINGLETHREADED)?;
        let result = config::data_dir().and_then(|dir| create(dir, |_| Ok(())));
        HOST.with(|h| {
            h.borrow_mut().take();
        });
        RoUninitialize();
        CloseHandle(mutex);
        result
    }
}

fn create(dir: PathBuf, prepare: impl FnOnce(&mut Host) -> Result<()>) -> Result<()> {
    let mut recovered = false;
    let cfg = match Settings::load(&dir) {
        Ok(settings) => settings,
        Err(_) => {
            let backup = dir.join(format!("settings-invalid-{}.json", crate::auth::now()));
            fs::copy(dir.join("settings.json"), backup)
                .context("Could not back up unreadable settings")?;
            recovered = true;
            Settings::default()
        }
    };
    let icon = mark();
    unsafe {
        let module = GetModuleHandleW(null());
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(procedure),
            hInstance: module,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: icon,
            hIconSm: icon,
            lpszClassName: CLASS,
            ..Default::default()
        };
        ensure!(
            RegisterClassExW(&class) != 0,
            "Could not register window class"
        );
        let dpi = GetDpiForSystem() as i32;
        let mut work = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
        let width = px(1200, dpi).min(work.right - work.left);
        let height = px(792, dpi).min(work.bottom - work.top);
        let default = Window {
            x: (work.left + work.right - width) / 2,
            y: (work.top + work.bottom - height) / 2,
            width,
            height,
            maximized: false,
        };
        let place = cfg
            .window
            .filter(|s| {
                let r = RECT {
                    left: s.x,
                    top: s.y,
                    right: s.x + s.width,
                    bottom: s.y + 60,
                };
                !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_null()
            })
            .unwrap_or(default);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            w!("YTune"),
            // WS_SYSMENU makes DWM draw a second set of caption buttons
            // through the extended glass frame. Retain native sizing and zoom.
            (WS_OVERLAPPEDWINDOW & !WS_SYSMENU) | WS_CLIPCHILDREN,
            place.x,
            place.y,
            place.width,
            place.height,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        ensure!(!hwnd.is_null(), "Could not create main window");
        let dark: i32 = 1;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const i32).cast(),
            4,
        );
        let edit = CreateWindowExW(
            0,
            w!("EDIT"),
            null(),
            WS_CHILD | ES_AUTOHSCROLL as u32,
            0,
            0,
            0,
            0,
            hwnd,
            null_mut(),
            module,
            null(),
        );
        ensure!(!edit.is_null(), "Could not create search field");
        SendMessageW(edit, EM_SETLIMITTEXT, 500, 0);
        let (tx, rx) = mpsc::channel();
        let target = hwnd as usize;
        let send = Arc::new(move |e| {
            if tx.send(e).is_ok() {
                PostMessageW(target as HWND, WAKE, 0, 0);
            }
        });
        let mut app = App::new(dir, cfg, send);
        if recovered {
            app.notify("Unreadable settings backed up. Defaults restored.")
        }
        let mut host = Host::new(hwnd, edit, icon, app, rx);
        host.resize();
        if host.app.cfg.backdrop != Backdrop::Solid {
            host.set_backdrop(host.app.cfg.backdrop);
        }
        prepare(&mut host)?;
        host.update(Ok(()));
        HOST.with(|h| *h.borrow_mut() = Some(host));
        ShowWindow(
            hwnd,
            if place.maximized {
                SW_MAXIMIZE
            } else {
                SW_SHOW
            },
        );
        UpdateWindow(hwnd);
        if let Some(message) = crate::update::confirm_startup() {
            HOST.with(|h| {
                if let Some(host) = h.borrow_mut().as_mut() {
                    host.app.notify(message);
                    host.update(Ok(()));
                }
            });
        }
        let mut msg = MSG::default();
        loop {
            let code = GetMessageW(&mut msg, null_mut(), 0, 0);
            if code <= 0 {
                break;
            }
            // Keep Alt+F4 available even without the native system menu.
            if msg.message == WM_SYSKEYDOWN
                && msg.wParam == VK_F4 as usize
                && msg.lParam & (1 << 29) != 0
            {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
                continue;
            }
            if matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN)
                && HOST.with(|h| {
                    h.borrow_mut()
                        .as_mut()
                        .is_some_and(|a| a.key(msg.wParam as u16))
                })
            {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !icon.is_null() {
            DestroyIcon(icon);
        }
    }
    Ok(())
}

// Let Windows select the system material and its battery/contrast fallback.
// A nonzero frame extension is only used with the alpha-aware back buffer.
pub(super) fn backdrop(hwnd: HWND, mode: Backdrop) -> bool {
    let kind = match mode {
        Backdrop::Solid => DWMSBT_NONE,
        Backdrop::Mica => DWMSBT_MAINWINDOW,
        Backdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
    };
    let enabled = mode != Backdrop::Solid;
    let margins = windows_sys::Win32::UI::Controls::MARGINS {
        cxLeftWidth: if enabled { -1 } else { 0 },
        ..Default::default()
    };
    unsafe {
        let hr = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            (&kind as *const i32).cast(),
            size_of_val(&kind) as u32,
        );
        if enabled && hr < 0 {
            return false;
        }
        let extended = DwmExtendFrameIntoClientArea(hwnd, &margins) >= 0;
        !enabled || extended
    }
}

fn non_client(hwnd: HWND, lp: isize) -> LRESULT {
    unsafe {
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        let mut pt = POINT {
            x: lp as i16 as i32,
            y: (lp >> 16) as i16 as i32,
        };
        ScreenToClient(hwnd, &mut pt);
        let dpi = (GetDpiForWindow(hwnd) as i32).max(96);
        let (x, y, w, h) = (
            pt.x * 96 / dpi,
            pt.y * 96 / dpi,
            rect.right * 96 / dpi,
            rect.bottom * 96 / dpi,
        );
        if IsZoomed(hwnd) == 0 {
            let edge = match (x < 6, y < 6, x >= w - 6, y >= h - 6) {
                (true, true, _, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, _, true, true) => HTBOTTOMRIGHT,
                (true, _, _, _) => HTLEFT,
                (_, true, _, _) => HTTOP,
                (_, _, true, _) => HTRIGHT,
                (_, _, _, true) => HTBOTTOM,
                _ => 0,
            };
            if edge != 0 {
                return edge as isize;
            }
        }
        let field = search(w);
        if y < TOP
            && (x < rail(w) + 12
                || (x >= field.0 + field.2 && x < w - 230)
                || (!(12..46).contains(&y) && x < w - 230))
        {
            HTCAPTION as isize
        } else {
            HTCLIENT as isize
        }
    }
}

// Native modal dialogs and focus changes run nested message loops. Never
// borrow Host twice; defer asynchronous results until the outer dispatch returns.
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE => {
                if wp != 0 && IsZoomed(hwnd) != 0 {
                    let r = &mut *(lp as *mut RECT);
                    let mut info = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(MonitorFromRect(r, MONITOR_DEFAULTTONEAREST), &mut info) != 0
                    {
                        *r = info.rcWork;
                    }
                }
                return 0;
            }
            WM_GETMINMAXINFO => {
                let p = &mut *(lp as *mut MINMAXINFO);
                let dpi = (GetDpiForWindow(hwnd) as i32).max(96);
                p.ptMinTrackSize = POINT {
                    x: px(816, dpi),
                    y: px(568, dpi),
                };
                return 0;
            }
            WM_NCHITTEST => return non_client(hwnd, lp),
            WM_DPICHANGED => {
                let r = &*(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                return 0;
            }
            WM_ERASEBKGND => return 1,
            WM_CLOSE => {
                HOST.with(|cell| {
                    if let Ok(mut host) = cell.try_borrow_mut()
                        && let Some(a) = host.as_mut()
                    {
                        a.store_placement();
                        a.app.deck.stop();
                    }
                });
                DestroyWindow(hwnd);
                return 0;
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return 0;
            }
            _ => (),
        }
        let handled = HOST.with(|cell| {
            let Ok(mut owner) = cell.try_borrow_mut() else {
                if msg == WAKE {
                    SetTimer(hwnd, WAKE as usize, 70, None);
                }
                return None;
            };
            let host = owner.as_mut()?;
            match msg {
                WAKE => host.drain(),
                WM_PAINT => host.paint(),
                WM_DWMCOMPOSITIONCHANGED if host.app.cfg.backdrop != Backdrop::Solid => {
                    host.set_backdrop(host.app.cfg.backdrop);
                    host.redraw();
                }
                WM_SIZE => {
                    host.resize();
                    host.update(Ok(()))
                }
                WM_CTLCOLOREDIT => return Some(host.edit_color(wp as HDC)),
                WM_SETCURSOR if lp as u16 == HTCLIENT as u16 => {
                    SetCursor(LoadCursorW(
                        null_mut(),
                        if host.hit().is_some() {
                            IDC_HAND
                        } else {
                            IDC_ARROW
                        },
                    ));
                    return Some(1);
                }
                WM_MOUSELEAVE => {
                    host.mouse = (-1, -1);
                    host.tip = false;
                    host.redraw();
                }
                WM_CAPTURECHANGED => {
                    host.drag = None;
                    host.seek = None;
                    host.redraw();
                }
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_XBUTTONUP
                | WM_MOUSEWHEEL => {
                    let hover = msg == WM_MOUSEMOVE && host.drag.is_none() && !host.tip;
                    let wheel = msg == WM_MOUSEWHEEL && host.menu.is_none() && !host.tip;
                    let previous = host.mouse;
                    let r = host.mouse_event(msg, wp, lp);
                    if (hover || (wheel && !volume_area(host.w, host.h).has(host.mouse)))
                        && r.is_ok()
                    {
                        // The pointer only changes a control when crossing its
                        // bounds. Include parent rows and slider thumb overhang.
                        for hit in &host.hits {
                            if hit.r.has(previous) != hit.r.has(host.mouse) {
                                InvalidateRect(hwnd, &hit.r.inset(-6).physical(host.dpi), 0);
                            }
                        }
                    } else {
                        host.update(r);
                    }
                    if msg == WM_XBUTTONUP {
                        return Some(1);
                    }
                }
                WM_TIMER if wp == WAKE as usize => {
                    KillTimer(hwnd, wp);
                    host.drain()
                }
                WM_TIMER => host.timer(wp),
                WM_APPCOMMAND => {
                    let r = match (lp >> 16) & 0xfff {
                        1 => host.invoke(Act::Back),
                        2 => host.invoke(Act::Forward),
                        11 => host.app.advance(false),
                        12 => host.app.previous(),
                        13 => {
                            host.app.deck.stop();
                            Ok(())
                        }
                        14 => host.app.toggle(),
                        46 if !host.app.deck.playing => host.app.toggle(),
                        47 if host.app.deck.playing => host.app.toggle(),
                        _ => return None,
                    };
                    host.update(r);
                    return Some(1);
                }
                _ => return None,
            }
            Some(0)
        });
        handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Duration};

    #[test]
    #[ignore = "opens a temporary Settings window in an unconfigured local build"]
    fn window_update_check() {
        assert!(crate::release::repository().is_none());
        let dir = std::env::temp_dir().join(format!("ytune-settings-{}", fastrand::u64(..)));
        fs::create_dir(&dir).unwrap();
        Settings {
            homepage: crate::config::Homepage::Library,
            ..Settings::default()
        }
        .save(&dir)
        .unwrap();
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            RoInitialize(RO_INIT_SINGLETHREADED).unwrap();
        }
        create(dir.clone(), |host| {
            host.invoke(Act::Go(View::Settings))?;
            host.paint();
            host.app.scroll = host.max_scroll;
            host.redraw();
            host.paint();
            let r = host
                .hits
                .iter()
                .find(|h| h.act == Act::UpdatePlayer)
                .unwrap()
                .r;
            assert!(
                host.hits
                    .iter()
                    .any(|h| h.act == Act::Update && h.r.1 > r.1)
            );
            let x = px(r.0 + r.2 / 2, host.dpi);
            let y = px(r.1 + r.3 / 2, host.dpi);
            host.mouse_event(WM_LBUTTONDOWN, 0, ((y << 16) | x) as isize)?;
            assert!(matches!(
                host.app.app_update,
                crate::app::AppUpdate::Checking
            ));
            let hwnd = host.hwnd as usize;
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(750));
                unsafe {
                    PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
                }
            });
            Ok(())
        })
        .unwrap();
        let host = HOST.with(|h| h.borrow_mut().take().unwrap());
        assert!(matches!(host.app.app_update, crate::app::AppUpdate::Idle));
        assert!(!host.app.updating);
        assert!(host.app.notice.as_ref().unwrap().1.contains("local build"));
        drop(host);
        unsafe {
            RoUninitialize();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "interactive Windows run with YTUNE_TEST_AUDIO set to a generated 12-second test tone URI"]
    fn window_queue() {
        let uri = std::env::var("YTUNE_TEST_AUDIO").unwrap();
        let dir = std::env::temp_dir().join(format!("ytune-window-{}", fastrand::u64(..)));
        fs::create_dir(&dir).unwrap();
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            RoInitialize(RO_INIT_SINGLETHREADED).unwrap();
        }
        create(dir.clone(), |host| {
            let app = &mut host.app;
            app.cfg.volume = 0;
            app.cfg.autoplay = false;
            let tracks = ["First tone", "Second tone"].map(|title| Item {
                id: title.into(),
                title: title.into(),
                subtitle: "Generated audio".into(),
                seconds: 12,
                ..Item::default()
            });
            for item in &tracks {
                app.deck.prime(&item.id, uri.clone());
                let words = crate::lyrics::lrc(concat!(
                    "[00:00.00]Start of test\n",
                    "[00:03.00]Three seconds\n",
                    "[00:06.00]Halfway through the test\n",
                    "[00:09.00]Last three seconds"
                ));
                app.lyrics.push_back((item.id.clone(), Some(words)));
            }
            app.start(tracks.to_vec(), 0)?;
            app.visit(View::Lyrics);
            let hwnd = host.hwnd as usize;
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(17));
                unsafe {
                    PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
                }
            });
            Ok(())
        })
        .unwrap();
        let host = HOST.with(|h| h.borrow_mut().take().unwrap());
        assert_eq!(host.app.deck.queue.cursor, 1, "First track did not advance");
        assert!(host.hits.iter().any(|h| matches!(h.act, Act::Jump(6000))));
        drop(host);
        unsafe {
            RoUninitialize();
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
