mod draw;
mod emoji;
mod picker;
mod render;
mod window;
pub use window::run;

use crate::{
    app::{App, Event},
    config::{Backdrop, Settings, Window},
    model::*,
};
use anyhow::{Context, Result, ensure};
use draw::*;
use render::*;
use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::mpsc::Receiver,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{DataExchange::*, Memory::*},
    UI::{
        Controls::{Dialogs::*, EM_SETLIMITTEXT, EM_SETSEL, WM_MOUSELEAVE},
        HiDpi::*,
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::*,
    },
};

const WAKE: u32 = WM_APP + 72;
const TICK: usize = 1;
const NOTICE: usize = 2;
const VOLUME: usize = 3;
const HINT: usize = 4;
const LYRICS: usize = 5;

// Preserve sub-notch input from precision devices without scheduling frames.
fn wheel_delta(remainder: &mut i32, delta: i32, distance: i32) -> i32 {
    let total = *remainder + delta * distance;
    *remainder = total % 120;
    total / 120
}

struct Host {
    app: App,
    hwnd: HWND,
    edit: HWND,
    icon: HICON,
    rx: Receiver<Event>,
    palette: Palette,
    buffer: Option<Buffer>,
    hits: Vec<Hit>,
    menu: Option<Menu>,
    drag: Option<Hit>,
    mouse: (i32, i32),
    dpi: i32,
    w: i32,
    h: i32,
    editing: bool,
    tip: bool,
    scroll_remainder: i32,
    volume_remainder: i32,
    seek: Option<f64>,
    max_scroll: i32,
    unmuted: i32,
    lyric_offset: i32,
    active_line: Option<usize>,
    clock: bool,
    brush: HBRUSH,
    field_color: u32,
}
impl Host {
    fn new(hwnd: HWND, edit: HWND, icon: HICON, app: App, rx: Receiver<Event>) -> Self {
        Self {
            palette: Palette::new(&app.cfg),
            app,
            hwnd,
            edit,
            icon,
            rx,
            buffer: None,
            hits: vec![],
            menu: None,
            drag: None,
            mouse: (-1, -1),
            dpi: 96,
            w: 0,
            h: 0,
            editing: false,
            tip: false,
            scroll_remainder: 0,
            volume_remainder: 0,
            seek: None,
            max_scroll: 0,
            unmuted: 60,
            lyric_offset: 0,
            active_line: None,
            clock: false,
            brush: null_mut(),
            field_color: 0,
        }
    }
    fn update(&mut self, res: Result<()>) {
        if let Err(e) = res {
            self.app.notify(e.to_string())
        }
        let a = &self.app;
        unsafe {
            let ticking = a.deck.playing && a.deck.player.is_some() && IsIconic(self.hwnd) == 0;
            if ticking != self.clock {
                self.clock = ticking;
                if ticking {
                    SetTimer(self.hwnd, TICK, 240, None);
                } else {
                    KillTimer(self.hwnd, TICK);
                }
            }
            if let Some((t, _)) = &a.notice {
                SetTimer(
                    self.hwnd,
                    NOTICE,
                    4200u32
                        .saturating_sub(t.elapsed().as_millis() as u32)
                        .max(12),
                    None,
                );
            }
            if let Some(t) = a.volume_hud {
                SetTimer(
                    self.hwnd,
                    VOLUME,
                    900u32
                        .saturating_sub(t.elapsed().as_millis() as u32)
                        .max(12),
                    None,
                );
            }
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
    fn redraw(&self) {
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
    fn store_placement(&mut self) {
        let mut p = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(self.hwnd, &mut p) } != 0 {
            let r = p.rcNormalPosition;
            self.app.cfg.window = Some(Window {
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
                maximized: p.showCmd == SW_SHOWMAXIMIZED as u32
                    || p.flags & WPF_RESTORETOMAXIMIZED != 0,
            });
        }
        self.app.save()
    }
    fn resize(&mut self) {
        unsafe {
            if IsIconic(self.hwnd) != 0 {
                return;
            }
            let mut rect = RECT::default();
            GetClientRect(self.hwnd, &mut rect);
            self.dpi = (GetDpiForWindow(self.hwnd) as i32).max(96);
            self.w = (rect.right * 96 + self.dpi / 2) / self.dpi;
            self.h = (rect.bottom * 96 + self.dpi / 2) / self.dpi;
            let r = search(self.w);
            let ed = R(r.0 + 36, r.1 + 7, r.2 - 47, 21).physical(self.dpi);
            MoveWindow(
                self.edit,
                ed.left,
                ed.top,
                ed.right - ed.left,
                ed.bottom - ed.top,
                1,
            );
            self.buffer = None;
            self.redraw();
        }
    }
    fn set_backdrop(&mut self, requested: Backdrop) {
        let previous = self.app.cfg.backdrop;
        let applied = if window::backdrop(self.hwnd, requested) {
            requested
        } else {
            window::backdrop(self.hwnd, Backdrop::Solid);
            self.app
                .notify("Window effect unavailable. Using solid colors.");
            Backdrop::Solid
        };
        if (previous == Backdrop::Solid) != (applied == Backdrop::Solid) {
            self.buffer = None;
            self.hits.clear();
        }
        self.app.cfg.backdrop = applied;
    }
    fn current_line(&self) -> Option<usize> {
        if !self.app.lyrics_visible() {
            return None;
        }
        self.app.words()?.as_ref()?.active(self.app.deck.position())
    }
    fn paint(&mut self) {
        self.active_line = self.current_line();
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(self.hwnd, &mut ps);
            if self.w >= 400 && self.h >= 350 && IsIconic(self.hwnd) == 0 {
                if self.buffer.is_none() {
                    let b = Buffer::new(
                        dc,
                        px(self.w, self.dpi) + 2,
                        px(self.h, self.dpi) + 2,
                        self.dpi,
                        self.app.cfg.backdrop != Backdrop::Solid,
                    );
                    if self.app.cfg.backdrop != Backdrop::Solid && !b.has_alpha() {
                        self.set_backdrop(Backdrop::Solid);
                        self.app
                            .notify("Window effect unavailable. Using solid colors.");
                    }
                    SendMessageW(self.edit, WM_SETFONT, b.font(14, Face::Regular) as usize, 1);
                    self.buffer = Some(b);
                }
                let b = self.buffer.as_ref().unwrap();
                let p = self.palette;
                let mut f = Frame {
                    b,
                    p,
                    w: self.w,
                    h: self.h,
                    mouse: self.mouse,
                    hits: Vec::with_capacity(64),
                    max_scroll: 0,
                    bounds: None,
                    maximized: IsZoomed(self.hwnd) != 0,
                    editing: self.editing,
                    seek_preview: self.seek,
                    lyric_offset: self.lyric_offset,
                };
                let r = ps.rcPaint;
                if r.top >= px(self.h - BAR, self.dpi)
                    && self.menu.is_none()
                    && !self.hits.is_empty()
                {
                    // The clock invalidates just the transport strip. Retain the
                    // content pixels and hit targets until the next full update.
                    f.player(&mut self.app);
                } else {
                    f.render(&mut self.app, self.menu.as_ref(), self.tip);
                    self.max_scroll = f.max_scroll;
                    self.hits = f.hits;
                }
                b.present(dc, r, self.icon);
            }
            EndPaint(self.hwnd, &ps);
            if !self.app.panel_collapsed && self.app.scroll > self.max_scroll {
                self.app.scroll = self.max_scroll;
                self.redraw()
            }
        }
    }
    fn edit_color(&mut self, dc: HDC) -> isize {
        let p = self.palette;
        unsafe {
            if self.brush.is_null() || self.field_color != p.field {
                if !self.brush.is_null() {
                    DeleteObject(self.brush);
                }
                self.brush = CreateSolidBrush(win(p.field));
                self.field_color = p.field;
            }
            SetBkColor(dc, win(p.field));
            SetTextColor(dc, win(p.text));
            self.brush as isize
        }
    }
    fn focus(&mut self) {
        let q = match &self.app.history.current {
            View::Search(q, _) => q.as_str(),
            _ => "",
        };
        self.editing = true;
        unsafe {
            SetWindowTextW(self.edit, wide(q).as_ptr());
            ShowWindow(self.edit, SW_SHOW);
            SetFocus(self.edit);
            SendMessageW(self.edit, EM_SETSEL, 0, -1);
        }
        self.redraw()
    }
    fn hide_edit(&mut self) {
        if self.editing {
            self.editing = false;
            unsafe {
                ShowWindow(self.edit, SW_HIDE);
                SetFocus(self.hwnd);
            }
            self.redraw()
        }
    }
    fn search(&mut self) {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(self.edit, buf.as_mut_ptr(), 512) };
        let q = String::from_utf16_lossy(&buf[..n as usize])
            .trim()
            .to_string();
        self.hide_edit();
        let kind = if let View::Search(_, kind) = self.app.history.current {
            kind
        } else {
            None
        };
        self.app.visit(View::Search(q, kind));
    }
    fn clipboard(&self) -> Result<String> {
        unsafe {
            ensure!(OpenClipboard(self.hwnd) != 0, "Clipboard busy. Try again.");
            let mem = GetClipboardData(13); // CF_UNICODETEXT
            let mut text = None;
            if !mem.is_null() {
                let len = GlobalSize(mem) / 2;
                let ptr = GlobalLock(mem).cast::<u16>();
                if !ptr.is_null() {
                    let chars = std::slice::from_raw_parts(ptr, len.min(131072));
                    if let Some(n) = chars.iter().position(|c| *c == 0) {
                        text = Some(String::from_utf16_lossy(&chars[..n]));
                    }
                    GlobalUnlock(mem);
                }
            }
            CloseClipboard();
            text.context("Copy a Cookie request header first.")
        }
    }
    fn open_menu(&mut self, i: usize) {
        let item = if i == CURRENT {
            self.app.deck.queue.current()
        } else {
            self.app.row(i)
        };
        if let Some(song) = item.filter(|s| s.song()) {
            let can_remove = i != CURRENT
                && song.set_id.is_some()
                && matches!(&self.app.history.current,View::Detail(p) if p.kind==Kind::Playlist);
            self.menu = Some((self.mouse.0, self.mouse.1, song.clone(), can_remove));
        }
    }
    fn volume(&mut self, n: i32) -> Result<()> {
        if n == 0 && self.app.cfg.volume > 0 {
            self.unmuted = self.app.cfg.volume as i32
        }
        self.app.volume(n)
    }
    fn invoke(&mut self, act: Act) -> Result<()> {
        use Act::*;
        self.lyric_offset = 0;
        if !matches!(act, Song(_)) {
            self.menu = None
        }
        match act {
            Go(view) => {
                let search = matches!(&view,View::Search(q,_) if q.is_empty());
                self.app.visit(view);
                if search {
                    self.focus()
                }
            }
            Back | Forward => self.app.history(act == Forward),
            Min | Max | Close => unsafe {
                let command = match act {
                    Min => SC_MINIMIZE,
                    Close => SC_CLOSE,
                    _ if IsZoomed(self.hwnd) != 0 => SC_RESTORE,
                    _ => SC_MAXIMIZE,
                };
                PostMessageW(self.hwnd, WM_SYSCOMMAND, command as usize, 0);
            },
            Clear => {
                self.app.visit(View::Search(String::new(), None));
                self.focus()
            }
            Focus => self.focus(),
            Reload | LoadMore => self.app.load(act == LoadMore),
            Row(i) => self.app.click(i)?,
            Menu(i) => self.open_menu(i),
            Slide(group, index) => {
                self.app.carousel.insert(group, index);
            }
            Toggle => self.app.toggle()?,
            Prev => self.app.previous()?,
            Next => self.app.advance(false)?,
            Shuffle => {
                let shuffle = !self.app.cfg.shuffle;
                self.app.cfg.shuffle = shuffle;
                self.app.deck.queue.shuffle(shuffle);
                self.app.prefetch();
                self.app.save()
            }
            Repeat => self.app.repeat(),
            Mute => self.volume(if self.app.cfg.volume > 0 {
                0
            } else {
                self.unmuted
            })?,
            Autoplay => {
                self.app.cfg.autoplay = !self.app.cfg.autoplay;
                if !self.app.cfg.autoplay {
                    self.app.deck.radio = None;
                    if self.app.deck.waiting {
                        self.app.deck.stop()
                    }
                }
                self.app.save();
                self.app.prefetch()
            }
            TogglePanel => self.app.toggle_panel(),
            Queue(i) => self.app.select(i)?,
            Drop(i) => {
                self.app.deck.queue.remove(i);
                self.app.prefetch()
            }
            Current(cmd) => {
                if let Some(song) = self.app.deck.queue.current().cloned() {
                    self.app.song_action(song, cmd)?
                }
            }
            Jump(ms) => self.app.seek(ms)?,
            Song(cmd) => {
                if let Some((_, _, s, _)) = self.menu.take() {
                    self.app.song_action(s, cmd)?
                }
            }
            SetHomepage(page) => {
                self.app.cfg.homepage = page;
                self.app.save()
            }
            Step(n) => {
                self.app.cfg.volume_step = (self.app.cfg.volume_step as i32 + n).clamp(1, 10) as u8;
                self.app.save()
            }
            Cookies | Import
                if matches!(
                    self.app.app_update,
                    crate::app::AppUpdate::Downloading | crate::app::AppUpdate::Restarting
                ) =>
            {
                self.app
                    .notify("Wait for YTune to restart before importing.");
            }
            Cookies | Import if !self.app.importing => {
                self.app.importing = true;
                let theme = act == Import;
                let epoch = self.app.epoch;
                crate::app::work(self.app.send.clone(), move || {
                    Event::Import(epoch, theme, picker::read(theme))
                });
            }
            Cookies | Import => (),
            Paste => {
                let header = self.clipboard()?;
                self.app.sign_in(Some(&header))?
            }
            CheckSession => self.app.check_session(),
            SignOut => self.app.sign_in(None)?,
            Update => self.app.update(),
            UpdatePlayer => self.app.update_player(),
            SetBackdrop(mode) => {
                if self.app.cfg.backdrop != mode {
                    self.set_backdrop(mode);
                    self.app.save()
                }
            }
            Theme(i) => {
                self.app.cfg.theme = i
                    .and_then(|i| self.app.cfg.themes.get(i))
                    .map(|t| t.name.clone());
                self.palette = Palette::new(&self.app.cfg);
                self.app.save()
            }
            Delete(i) => {
                if let Some(t) = self.app.cfg.themes.get(i) {
                    let name = t.name.clone();
                    self.app.cfg.remove(&name);
                    self.palette = Palette::new(&self.app.cfg);
                    self.app.save()
                }
            }
            Dismiss | Seek | Volume | Scroll => (),
        }
        Ok(())
    }
    fn hit(&self) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.r.has(self.mouse))
    }
    fn drag_to(&mut self) -> Result<()> {
        if let Some(hit) = &self.drag {
            let R(x, y, w, h) = hit.r;
            let frac = ((self.mouse.0 - x) as f64 / w.max(1) as f64).clamp(0., 1.);
            match hit.act {
                Act::Seek => self.seek = Some(frac),
                Act::Volume => self.volume((frac * 100.).round() as i32)?,
                Act::Scroll => {
                    let thumb = (h * h / (self.max_scroll + h)).max(36);
                    self.app.scroll = (((self.mouse.1 - y - thumb / 2) as f64
                        / (h - thumb).max(1) as f64)
                        .clamp(0., 1.)
                        * self.max_scroll as f64) as i32
                }
                _ => (),
            }
        }
        Ok(())
    }
    fn mouse_event(&mut self, msg: u32, wp: usize, lp: isize) -> Result<()> {
        let mut pt = POINT {
            x: lp as i16 as i32,
            y: (lp >> 16) as i16 as i32,
        };
        if msg == WM_MOUSEWHEEL {
            unsafe {
                ScreenToClient(self.hwnd, &mut pt);
            }
        }
        self.mouse = (pt.x * 96 / self.dpi, pt.y * 96 / self.dpi);
        self.tip = false;
        unsafe {
            KillTimer(self.hwnd, HINT);
        }
        match msg {
            WM_MOUSEMOVE => {
                unsafe {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    });
                    if self.hit().is_some_and(|h| !h.tip.is_empty()) {
                        SetTimer(self.hwnd, HINT, 580, None);
                    }
                }
                self.drag_to()?;
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                self.hide_edit();
                let hit = self.hit().cloned();
                if let Some(h) = hit {
                    if msg == WM_RBUTTONDOWN {
                        if let Act::Row(i) = h.act {
                            self.open_menu(i)
                        } else if let Act::Go(View::Playing) = h.act {
                            self.open_menu(CURRENT)
                        } else {
                            self.menu = None
                        }
                    } else if matches!(h.act, Act::Volume | Act::Seek | Act::Scroll) {
                        self.drag = Some(h);
                        unsafe {
                            SetCapture(self.hwnd);
                        }
                        self.drag_to()?
                    } else {
                        self.invoke(h.act)?
                    }
                } else {
                    self.menu = None
                }
            }
            WM_LBUTTONUP if self.drag.is_some() => {
                self.drag_to()?;
                self.drag = None;
                unsafe {
                    ReleaseCapture();
                }
                if let Some(frac) = self.seek.take() {
                    self.app
                        .seek((frac * self.app.deck.duration() as f64) as u64)?
                }
            }
            WM_MOUSEWHEEL => {
                self.menu = None;
                let delta = (wp >> 16) as i16 as i32;
                if volume_area(self.w, self.h).has(self.mouse) {
                    let steps = wheel_delta(&mut self.volume_remainder, delta, 1);
                    self.volume(
                        self.app.cfg.volume as i32 + steps * self.app.cfg.volume_step as i32,
                    )?
                } else if !self.app.panel_collapsed {
                    let (offset, distance, min, max) = if self.app.lyrics_visible()
                        && self
                            .app
                            .words()
                            .and_then(Option::as_ref)
                            .is_some_and(|l| l.synced())
                    {
                        unsafe {
                            SetTimer(self.hwnd, LYRICS, 3800, None);
                        }
                        (&mut self.lyric_offset, 72, -20000, 20000)
                    } else {
                        (&mut self.app.scroll, 94, 0, self.max_scroll)
                    };
                    let dy = wheel_delta(&mut self.scroll_remainder, delta, distance);
                    let next = (*offset - dy).clamp(min, max);
                    if next != *offset {
                        *offset = next;
                        let left = rail(self.w);
                        let body = R(left, TOP, self.w - left, self.h - TOP - BAR);
                        unsafe {
                            InvalidateRect(self.hwnd, &body.physical(self.dpi), 0);
                        }
                    }
                }
            }
            WM_XBUTTONUP => self.invoke(if wp >> 16 == 1 {
                Act::Back
            } else {
                Act::Forward
            })?,
            _ => (),
        }
        Ok(())
    }
    fn key(&mut self, key: u16) -> bool {
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
        let alt = unsafe { GetKeyState(VK_MENU as i32) } < 0;
        if ctrl && matches!(key, VK_K | VK_L) {
            self.focus();
            return true;
        }
        if self.editing {
            match key {
                VK_RETURN => self.search(),
                VK_ESCAPE => self.hide_edit(),
                _ => return false,
            }
            self.update(Ok(()));
            return true;
        }
        let result = match key {
            VK_BROWSER_BACK => self.invoke(Act::Back),
            VK_BROWSER_FORWARD => self.invoke(Act::Forward),
            VK_LEFT | VK_RIGHT if alt => self.invoke(if key == VK_LEFT {
                Act::Back
            } else {
                Act::Forward
            }),
            VK_SPACE | VK_MEDIA_PLAY_PAUSE => self.app.toggle(),
            VK_MEDIA_NEXT_TRACK => self.app.advance(false),
            VK_MEDIA_PREV_TRACK => self.app.previous(),
            VK_MEDIA_STOP => {
                self.app.deck.stop();
                Ok(())
            }
            VK_F5 => self.invoke(Act::Reload),
            VK_ESCAPE => {
                if self.menu.take().is_none() {
                    self.app.history(false)
                }
                Ok(())
            }
            VK_UP | VK_DOWN if ctrl => self.volume(
                self.app.cfg.volume as i32
                    + (if key == VK_UP { 1 } else { -1 }) * self.app.cfg.volume_step as i32,
            ),
            VK_LEFT | VK_RIGHT if self.app.deck.player.is_some() => {
                let pos = self.app.deck.position();
                self.app.seek(if key == VK_LEFT {
                    pos.saturating_sub(5000)
                } else {
                    pos + 5000
                })
            }
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END
                if !self.app.panel_collapsed =>
            {
                let delta = match key {
                    VK_UP => -55,
                    VK_DOWN => 55,
                    VK_PRIOR => -400,
                    VK_NEXT => 400,
                    VK_HOME => -self.app.scroll,
                    _ => self.max_scroll,
                };
                self.app.scroll = (self.app.scroll + delta).clamp(0, self.max_scroll);
                Ok(())
            }
            _ => return false,
        };
        self.update(result);
        true
    }
    fn timer(&mut self, id: usize) {
        if id != TICK {
            unsafe {
                KillTimer(self.hwnd, id);
            }
        }
        match id {
            TICK if self.active_line == self.current_line() && self.menu.is_none() => {
                let bar = R(0, self.h - BAR, self.w, BAR).physical(self.dpi);
                unsafe {
                    InvalidateRect(self.hwnd, &bar, 0);
                }
                return;
            }
            NOTICE => self.app.notice = None,
            VOLUME => {
                self.app.volume_hud = None;
                self.app.save()
            }
            HINT => self.tip = true,
            LYRICS => self.lyric_offset = 0,
            _ => (),
        }
        self.redraw()
    }
    fn drain(&mut self) {
        while let Ok(evt) = self.rx.try_recv() {
            let theme = matches!(evt, Event::Import(_, true, _));
            if let Err(e) = self.app.event(evt) {
                self.app.notify(e.to_string())
            } else if matches!(self.app.app_update, crate::app::AppUpdate::Restarting) {
                unsafe {
                    PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
                }
                break;
            } else if theme {
                self.palette = Palette::new(&self.app.cfg);
            }
        }
        self.update(Ok(()))
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        if !self.brush.is_null() {
            unsafe {
                DeleteObject(self.brush);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::wheel_delta;

    #[test]
    fn precision_wheel_moves_before_a_full_notch_and_preserves_total_distance() {
        let mut remainder = 0;
        assert_eq!(wheel_delta(&mut remainder, 30, 94), 23);
        assert_eq!(wheel_delta(&mut remainder, 90, 94), 71);
        assert_eq!(wheel_delta(&mut remainder, -120, 94), -94);
        assert_eq!(
            (0..120)
                .map(|_| wheel_delta(&mut remainder, -1, 72))
                .sum::<i32>(),
            -72
        );
        assert_eq!(remainder, 0);
    }
}
