//! A persistent GDI back buffer with device-independent coordinates.
use crate::{
    art::Bitmap,
    config::{Settings, Theme, color},
};
use std::{cell::RefCell, collections::HashMap, ptr::null_mut};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct R(pub i32, pub i32, pub i32, pub i32);
impl R {
    pub fn has(self, (x, y): (i32, i32)) -> bool {
        x >= self.0 && y >= self.1 && x < self.0 + self.2 && y < self.1 + self.3
    }
    pub fn inset(self, d: i32) -> Self {
        Self(self.0 + d, self.1 + d, self.2 - 2 * d, self.3 - 2 * d)
    }
    pub fn physical(self, dpi: i32) -> RECT {
        RECT {
            left: px(self.0, dpi),
            top: px(self.1, dpi),
            right: px(self.0 + self.2, dpi),
            bottom: px(self.1 + self.3, dpi),
        }
    }
}
pub fn px(n: i32, dpi: i32) -> i32 {
    (n * dpi + 48) / 96
}
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn win(c: u32) -> u32 {
    c.swap_bytes() >> 8
}
pub fn mix(a: u32, b: u32, p: u32) -> u32 {
    [0, 8, 16]
        .into_iter()
        .map(|i| ((((a >> i) & 255) * (100 - p) + ((b >> i) & 255) * p) / 100) << i)
        .sum()
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: u32,
    pub background_opacity: u8,
    pub surface_opacity: u8,
    pub surface: u32,
    pub text: u32,
    pub accent: u32,
    pub accent_text: u32,
    pub selected: u32,
    pub current: u32,
    pub popup: u32,
    pub soft: u32,
    pub line: u32,
    pub hover: u32,
    pub field: u32,
    pub ink: u32,
    pub rail: u32,
}
impl Palette {
    pub fn new(s: &Settings) -> Self {
        let default = Theme::default();
        let theme = s.active().unwrap_or(&default);
        let [bg, surface, text, accent] =
            theme.colors().unwrap_or_else(|_| default.colors().unwrap());
        let e = &theme.extras;
        let optional = |s: &Option<String>| s.as_deref().and_then(color);
        let rail = optional(&e.rail).unwrap_or_else(|| mix(bg, surface, 48));
        let l = (accent >> 16) * 299 + ((accent >> 8) & 255) * 587 + (accent & 255) * 114;
        Self {
            bg,
            background_opacity: e.background_opacity.unwrap_or(30),
            surface_opacity: e.surface_opacity.unwrap_or(44),
            surface,
            text,
            accent,
            accent_text: optional(&e.accent_text).unwrap_or(accent),
            selected: optional(&e.selected).unwrap_or_else(|| mix(rail, accent, 10)),
            current: optional(&e.selected).unwrap_or_else(|| mix(bg, accent, 7)),
            popup: optional(&e.popup).unwrap_or(surface),
            soft: optional(&e.muted).unwrap_or_else(|| mix(bg, text, 64)),
            line: optional(&e.line).unwrap_or_else(|| mix(bg, text, 11)),
            hover: optional(&e.hover).unwrap_or_else(|| mix(bg, text, 9)),
            field: optional(&e.field).unwrap_or_else(|| mix(bg, text, 6)),
            ink: if l >= 140000 { 0x131711 } else { 0xffffff },
            rail,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Regular,
    Semibold,
    Bold,
    Emoji,
    Icon,
}

const MAX_TEXT_UNITS: usize = 2048;

impl Face {
    fn for_text(self, text: &str) -> Self {
        // The semibold GDI fallback thickens small pictographs. Give Windows
        // the entire run so it can shape joiners, modifiers and mixed scripts.
        if !text.is_ascii()
            && text.chars().take(MAX_TEXT_UNITS).any(|ch| {
                matches!(ch,
                    '\u{1f000}'..='\u{1faff}' | '\u{2600}'..='\u{27bf}' |
                    '\u{231a}'..='\u{231b}' | '\u{23e9}'..='\u{23f3}' | '\u{23f8}'..='\u{23fa}' |
                    '\u{2b50}' | '\u{2b55}' | '\u{fe0f}' | '\u{20e3}'
                )
            })
        {
            Self::Emoji
        } else {
            self
        }
    }
}

fn text_units(s: &str) -> Vec<u16> {
    let mut units = Vec::with_capacity(s.len().min(MAX_TEXT_UNITS));
    units.extend(s.encode_utf16().take(MAX_TEXT_UNITS));
    if matches!(units.last(), Some(0xd800..=0xdbff)) {
        units.pop();
    }
    units
}

// Bound the amount of writable pixel memory independent of window height.
// GDI still owns the main bitmap. Only the invalidated rows pass through here.
const BAND_ROWS: i32 = 32;
struct Band {
    dc: HDC,
    bitmap: HBITMAP,
    data: *mut u32,
    width: i32,
}
impl Band {
    fn new(target: HDC, width: i32) -> Option<Self> {
        if width <= 0 || width > i32::MAX / (BAND_ROWS * 4) {
            return None;
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -BAND_ROWS;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        unsafe {
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(target, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                return None;
            }
            if bits.is_null() {
                DeleteObject(bitmap);
                return None;
            }
            // A partial paint may leave the end of each scanline untouched.
            bits.cast::<u32>()
                .write_bytes(0, (width * BAND_ROWS) as usize);
            let dc = CreateCompatibleDC(target);
            let band = Self {
                dc,
                bitmap,
                data: bits.cast(),
                width,
            };
            if dc.is_null() || SelectObject(dc, bitmap).is_null() {
                return None;
            }
            Some(band)
        }
    }
    fn write(&self, rows: i32, fill: Option<u32>) {
        assert!((1..=BAND_ROWS).contains(&rows));
        // Only this UI thread accesses the DIB. Flush GDI before the CPU
        // write and keep the slice within the selected bitmap's lifetime.
        let pixels = unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.data, (rows * self.width) as usize)
        };
        if let Some(tint) = fill {
            pixels.fill(tint);
        } else {
            for p in pixels {
                *p ^= 0xff000000;
            }
        }
    }
}
impl Drop for Band {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}

pub struct Buffer {
    pub dc: HDC,
    bitmap: HBITMAP,
    band: Option<Band>,
    previous: HGDIOBJ,
    fonts: RefCell<HashMap<(i32, Face), HFONT>>,
    emoji: RefCell<super::emoji::Cache>,
    pub dpi: i32,
}
impl Buffer {
    pub fn new(target: HDC, w: i32, h: i32, dpi: i32, translucent: bool) -> Self {
        unsafe {
            let dc = CreateCompatibleDC(target);
            let bitmap = CreateCompatibleBitmap(target, w, h);
            let previous = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT as i32);
            SetStretchBltMode(dc, HALFTONE);
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(DC_PEN));
            Self {
                dc,
                bitmap,
                band: if translucent && GetDeviceCaps(target, BITSPIXEL as i32) == 32 {
                    Band::new(target, w)
                } else {
                    None
                },
                previous,
                fonts: RefCell::default(),
                emoji: RefCell::default(),
                dpi,
            }
        }
    }
    pub fn font(&self, size: i32, face: Face) -> HFONT {
        *self
            .fonts
            .borrow_mut()
            .entry((size, face))
            .or_insert_with(|| {
                let (name, weight) = match face {
                    Face::Icon => ("Segoe MDL2 Assets", 400),
                    Face::Regular => ("Segoe UI", 400),
                    Face::Semibold => ("Segoe UI Semibold", 600),
                    Face::Bold => ("Segoe UI", 700),
                    Face::Emoji => ("Segoe UI Emoji", 400),
                };
                unsafe {
                    CreateFontW(
                        -px(size, self.dpi),
                        0,
                        0,
                        0,
                        weight,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET as u32,
                        0,
                        0,
                        CLEARTYPE_QUALITY as u32,
                        0,
                        wide(name).as_ptr(),
                    )
                }
            })
    }
    pub fn has_alpha(&self) -> bool {
        self.band.is_some()
    }
    pub fn background(&self, r: R, color: u32, opacity: u8) {
        let Some(band) = &self.band else {
            return self.fill(r, color);
        };
        let percent = u32::from(opacity);
        let alpha = (percent * 255 + 50) / 100;
        let tint = ((255 - alpha) << 24) | mix(0, color, percent);
        let rect = r.physical(self.dpi);
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let mut rows = height.min(4);
        if rows <= 0 || width <= 0 {
            return;
        }
        // Duplicate a few prepared rows with native copies. Standard
        // FillRect would discard the alpha channel.
        band.write(rows, Some(tint));
        unsafe {
            BitBlt(
                self.dc, rect.left, rect.top, width, rows, band.dc, 0, 0, SRCCOPY,
            );
            while rows < height {
                let n = (height - rows).min(rows);
                BitBlt(
                    self.dc,
                    rect.left,
                    rect.top + rows,
                    width,
                    n,
                    self.dc,
                    rect.left,
                    rect.top,
                    SRCCOPY,
                );
                rows += n;
            }
        }
    }
    pub fn present(&self, target: HDC, r: RECT, icon: HICON) {
        let width = r.right - r.left;
        unsafe {
            // Composite before copying to the window. For glass, DrawIconEx
            // needs normal alpha, so draw into each restored band.
            let x = px(18, self.dpi);
            let y = px(13, self.dpi);
            let size = px(32, self.dpi);
            let draw_mark = |dc, left, top: i32, bottom| {
                if !icon.is_null()
                    && r.left < x + size
                    && r.right > x
                    && top.max(r.top) < y + size
                    && bottom > y
                {
                    DrawIconEx(
                        dc,
                        x - left,
                        y - top,
                        icon,
                        size,
                        size,
                        0,
                        null_mut(),
                        DI_NORMAL,
                    );
                }
            };
            let Some(band) = &self.band else {
                draw_mark(self.dc, 0, 0, r.bottom);
                BitBlt(
                    target,
                    r.left,
                    r.top,
                    width,
                    r.bottom - r.top,
                    self.dc,
                    r.left,
                    r.top,
                    SRCCOPY,
                );
                return;
            };
            // GDI writes foreground pixels with alpha zero. The background
            // stores inverse alpha, so one XOR restores both in the same pass.
            for y in (r.top..r.bottom).step_by(BAND_ROWS as usize) {
                let rows = (r.bottom - y).min(BAND_ROWS);
                BitBlt(band.dc, 0, 0, width, rows, self.dc, r.left, y, SRCCOPY);
                band.write(rows, None);
                draw_mark(band.dc, r.left, y, y + rows);
                BitBlt(target, r.left, y, width, rows, band.dc, 0, 0, SRCCOPY);
            }
        }
    }
    pub fn fill(&self, r: R, c: u32) {
        if r.2 <= 0 || r.3 <= 0 {
            return;
        }
        unsafe {
            SetDCBrushColor(self.dc, win(c));
            FillRect(self.dc, &r.physical(self.dpi), GetStockObject(DC_BRUSH));
        }
    }
    pub fn rounded(&self, r: R, rad: i32, c: u32) {
        let q = r.physical(self.dpi);
        let d = px(rad * 2, self.dpi);
        unsafe {
            SetDCBrushColor(self.dc, win(c));
            SetDCPenColor(self.dc, win(c));
            RoundRect(self.dc, q.left, q.top, q.right, q.bottom, d, d);
        }
    }
    pub fn clip(&self, r: R) {
        let p = r.physical(self.dpi);
        unsafe {
            IntersectClipRect(self.dc, p.left, p.top, p.right, p.bottom);
        }
    }
    pub fn unclip(&self) {
        unsafe {
            SelectClipRgn(self.dc, null_mut());
        }
    }
    fn draw(&self, r: R, chars: &mut [u16], size: i32, face: Face, c: u32, align: u32) {
        if chars.is_empty() || r.2 <= 0 || r.3 <= 0 {
            return;
        }
        unsafe {
            SelectObject(self.dc, self.font(size, face));
            let mut bounds = r.physical(self.dpi);
            let saved = if face == Face::Emoji && RectVisible(self.dc, &bounds) != 0 {
                self.emoji.borrow_mut().paint(self.dc, chars, bounds, align)
            } else {
                0
            };
            SetTextColor(self.dc, win(c));
            DrawTextW(
                self.dc,
                chars.as_mut_ptr(),
                chars.len() as i32,
                &mut bounds,
                DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | align,
            );
            if saved != 0 {
                RestoreDC(self.dc, saved);
            }
        }
    }
    fn line(&self, r: R, s: &str, size: i32, face: Face, c: u32, align: u32) {
        self.draw(r, &mut text_units(s), size, face.for_text(s), c, align)
    }
    pub fn text(&self, r: R, s: &str, size: i32, c: u32) {
        self.line(r, s, size, Face::Regular, c, DT_LEFT)
    }
    pub fn label(&self, r: R, s: &str, size: i32, c: u32) {
        self.line(r, s, size, Face::Semibold, c, DT_LEFT)
    }
    pub fn bold(&self, r: R, s: &str, size: i32, c: u32) {
        self.line(r, s, size, Face::Bold, c, DT_LEFT)
    }
    pub fn center(&self, r: R, s: &str, size: i32, c: u32) {
        self.line(r, s, size, Face::Semibold, c, DT_CENTER)
    }
    pub fn right(&self, r: R, s: &str, size: i32, c: u32) {
        self.line(r, s, size, Face::Regular, c, DT_RIGHT)
    }
    pub fn icon(&self, r: R, ch: u16, size: i32, c: u32) {
        self.draw(r, &mut [ch], size, Face::Icon, c, DT_CENTER)
    }
    pub fn lyric(&self, r: R, s: &str, size: i32, c: u32) {
        let mut chars = text_units(s);
        let mut bounds = r.physical(self.dpi);
        let mut measured = bounds;
        let flags = DT_NOPREFIX | DT_WORDBREAK | DT_EDITCONTROL;
        unsafe {
            let face = Face::Semibold.for_text(s);
            SelectObject(self.dc, self.font(size, face));
            SetTextColor(self.dc, win(c));
            DrawTextW(
                self.dc,
                chars.as_mut_ptr(),
                chars.len() as i32,
                &mut measured,
                flags | DT_CALCRECT,
            );
            // Single-line lyrics share the label renderer. Keep GDI wrapping
            // for longer passages with multiple baselines.
            if face == Face::Emoji {
                let mut metrics = TEXTMETRICW::default();
                if GetTextMetricsW(self.dc, &mut metrics) != 0
                    && measured.bottom - measured.top <= metrics.tmHeight
                {
                    return self.draw(r, &mut chars, size, face, c, DT_LEFT);
                }
            }
            let extra = (bounds.bottom - measured.bottom).max(0);
            bounds.top += extra / 2;
            DrawTextW(
                self.dc,
                chars.as_mut_ptr(),
                chars.len() as i32,
                &mut bounds,
                flags | DT_END_ELLIPSIS,
            );
        }
    }
    pub fn bitmap(&self, r: R, image: &Bitmap) {
        let rect = r.physical(self.dpi);
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = image.width;
        info.bmiHeader.biHeight = -image.width;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        unsafe {
            StretchDIBits(
                self.dc,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                0,
                0,
                image.width,
                image.width,
                image.pixels.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }
}
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
            for f in self.fonts.get_mut().values() {
                DeleteObject(*f);
            }
        }
    }
}

fn mark_pixels() -> [u32; 64 * 64] {
    let mut data = [0u32; 64 * 64];
    for (n, p) in data.iter_mut().enumerate() {
        let mut a = 0u32;
        let mut r = 0u32;
        let mut g = 0u32;
        let mut b = 0u32;
        for i in 0..16 {
            let u = ((n % 64) as f32 + (i % 4) as f32 * 0.25 + 0.125) * 0.5;
            let v = ((n / 64) as f32 + (i / 4) as f32 * 0.25 + 0.125) * 0.5;
            let dx = u - 16.0;
            let dy = v - 16.0;
            let dist2 = dx * dx + dy * dy;
            if dist2 <= 15.0 * 15.0 {
                let dist = dist2.sqrt();
                let open_gap = dx > 0.0 && dy.abs() < dx * 1.8;
                let ring = (dist - 10.3).abs() <= 1.15 && !open_gap;
                let cap_top = (u - 21.0).powi(2) + (v - 7.0).powi(2) <= 1.15 * 1.15;
                let cap_bot = (u - 21.0).powi(2) + (v - 25.0).powi(2) <= 1.15 * 1.15;
                let play =
                    (13.0..=24.0).contains(&u) && (v - 16.0).abs() <= (24.0 - u) * (6.5 / 11.0);
                a += 255;
                if ring || cap_top || cap_bot || play {
                    r += 255;
                    g += 255;
                    b += 255;
                } else {
                    r += 255;
                    g += 22;
                    b += 60;
                }
            }
        }
        let avg = |sum: u32| (sum + 8) / 16;
        *p = (avg(a) << 24) | (avg(r) << 16) | (avg(g) << 8) | avg(b);
    }
    data
}

// Orbit app mark: red circle (#FF163C) with a white open orbit ring and play
// triangle. Reuse the same HICON in the non-client area, title bar and taskbar.
pub fn mark() -> HICON {
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = 64;
    info.bmiHeader.biHeight = -64;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut ptr = null_mut();
    unsafe {
        let color = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        if ptr.is_null() {
            return null_mut();
        }
        let data = std::slice::from_raw_parts_mut(ptr.cast::<u32>(), 64 * 64);
        data.copy_from_slice(&mark_pixels());
        let mask = CreateBitmap(64, 64, 1, 1, [0u8; 512].as_ptr().cast());
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: 1,
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        });
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mark_survives_partial_presents_across_band_boundaries() {
        unsafe {
            let screen = GetDC(null_mut());
            let icon = mark();
            let target = Buffer::new(screen, 96, 96, 96, false);
            for glass in [false, true] {
                let src = Buffer::new(screen, 96, 96, 96, glass);
                let full = R(0, 0, 96, 96);
                src.background(full, 0x101010, 44);
                src.present(target.dc, full.physical(96), icon);
                let sample = || {
                    (12..46)
                        .map(|y| GetPixel(target.dc, 26, y))
                        .collect::<Vec<_>>()
                };
                let first = sample();
                assert!(first.contains(&win(0xff163c)));
                target.fill(full, 0);
                src.background(full, 0x101010, 44);
                src.present(target.dc, R(23, 12, 8, 34).physical(96), icon);
                assert_eq!(sample(), first);
                assert_eq!(GetPixel(target.dc, 32, 29), 0);
            }
            DestroyIcon(icon);
            ReleaseDC(null_mut(), screen);
        }
    }

    #[test]
    fn backdrop_preserves_foreground_and_only_copies_dirty_rows() {
        unsafe {
            let screen = GetDC(null_mut());
            let src = Buffer::new(screen, 96, 96, 96, true);
            let target = Buffer::new(screen, 96, 96, 96, false);
            ReleaseDC(null_mut(), screen);
            assert!(!target.has_alpha());
            if !src.has_alpha() {
                return; // A lower depth display uses the opaque path.
            }
            let full = R(0, 0, 96, 96);
            target.fill(full, 0x010203);
            src.background(full, 0x0d1210, 30);
            src.background(R(0, 68, 96, 28), 0x111814, 44);
            src.fill(R(5, 10, 10, 10), 0x000000);
            src.label(R(15, 15, 78, 25), "Song", 14, 0xffffff);
            let art = Bitmap {
                width: 4,
                pixels: [0x51, 0x32, 0x19, 0].repeat(16),
            };
            src.bitmap(R(20, 42, 4, 4), &art);
            src.bitmap(R(32, 42, 12, 12), &art);
            src.present(target.dc, R(3, 7, 90, 80).physical(96), null_mut());
            let mut pixels = [0_u32; 96 * 96];
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = 96;
            info.bmiHeader.biHeight = -96;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            SelectObject(target.dc, target.previous);
            let lines = GetDIBits(
                target.dc,
                target.bitmap,
                0,
                96,
                pixels.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS,
            );
            assert_eq!(lines, 96);
            let at = |x: usize, y: usize| pixels[y * 96 + x];
            assert_eq!(at(3, 7), 0x4d030504);
            assert_eq!(at(12, 12), 0xff000000);
            assert_eq!(at(21, 43), 0xff193251);
            assert_eq!(at(37, 48), 0xff193251);
            assert!(pixels[20 * 96..40 * 96].contains(&0xffffffff));
            assert_eq!(at(42, 86), 0x70070a08);
            assert_eq!(at(42, 87), 0x00010203);
            assert_eq!(at(2, 7), 0x00010203);
        }
    }

    #[test]
    fn custom_colors_override_only_the_supplied_tokens() {
        let mut cfg = Settings::default();
        cfg.import(include_bytes!("../../examples/mist.json"))
            .unwrap();
        let mist = Palette::new(&cfg);
        assert_eq!(mist.accent_text, mist.accent);
        assert_eq!(mist.popup, mist.surface);
        cfg.import(include_bytes!("../../examples/orbit-glass.json"))
            .unwrap();
        let glass = Palette::new(&cfg);
        assert_eq!(glass.soft, 0xc2b8ba);
        assert_eq!(glass.popup, 0x1a1315);
        assert_eq!(glass.accent_text, 0xff5c77);
        cfg.remove("Orbit Glass");
        assert_eq!(Palette::new(&cfg).accent, 0xff163c);
    }

    #[test]
    fn orbit_mark_has_expected_silhouette_and_colors() {
        let pixels = mark_pixels();
        let at = |x: usize, y: usize| pixels[y * 64 + x];
        // Transparent corners outside the r=15 circle.
        assert_eq!(at(0, 0), 0x00000000);
        assert_eq!(at(63, 63), 0x00000000);
        // White play triangle at the center (u=16, v=16).
        assert_eq!(at(32, 32), 0xffffffff);
        // White orbit ring on the left (u=5.7, v=16 -> px x=11, y=32).
        assert_eq!(at(11, 32), 0xffffffff);
        // Red circle fill in the open right gap (u=27, v=16 -> px x=54, y=32).
        assert_eq!(at(54, 32), 0xffff163c);
        // Red circle fill between ring and play triangle (u=20, v=11 -> px x=40, y=22).
        assert_eq!(at(40, 22), 0xffff163c);
        let icon = mark();
        assert!(!icon.is_null());
        unsafe {
            DestroyIcon(icon);
        }
    }

    #[test]
    fn color_emoji_keeps_label_color_and_clip() {
        unsafe {
            let screen = GetDC(null_mut());
            let b = Buffer::new(screen, 240, 56, 96, false);
            ReleaseDC(null_mut(), screen);
            let full = R(0, 0, 240, 56);
            b.fill(full, 0);
            b.clip(R(0, 0, 180, 56));
            b.label(full, "Hi ❤️🔥", 32, 0xffffff);
            // A color font should supply both red and orange pixels while
            // normal letters stay white. Older fonts retain GDI fallback.
            let font = b.font(32, Face::Emoji);
            SelectObject(b.dc, font);
            if GetFontData(b.dc, u32::from_le_bytes(*b"COLR"), 0, null_mut(), 0) != GDI_ERROR as u32
            {
                let mut white = false;
                let mut red = false;
                let mut orange = false;
                for y in 0..56 {
                    for x in 0..160 {
                        let [r, g, blue, _] = GetPixel(b.dc, x, y).to_le_bytes();
                        white |= x < 35 && r == 255 && g == 255 && blue == 255;
                        red |= r > 200 && g < 90 && blue < 100;
                        orange |= r > 220 && g > 110 && g < 205 && blue < 90;
                    }
                }
                assert!(white && red && orange);
            }
            b.fill(full, 0x123456);
            b.unclip();
            assert_eq!(GetPixel(b.dc, 100, 20), win(0x123456));
            assert_eq!(GetPixel(b.dc, 200, 20), 0);
        }
    }

    #[test]
    fn emoji_fallback_preserves_combined_sequences_and_other_scripts() {
        for name in ["Rock 🎧", "🧑🏽‍🚀", "Chill ❤️", "⭐", "1️⃣"] {
            assert_eq!(Face::Semibold.for_text(name), Face::Emoji);
            assert_eq!(String::from_utf16(&text_units(name)).unwrap(), name);
        }
        for name in ["Up next", "Café", "रात", "夜の音楽"] {
            assert_eq!(Face::Semibold.for_text(name), Face::Semibold);
        }
        let long = format!("{}🌙", "a".repeat(2047));
        assert_eq!(text_units(&long).len(), 2047);
    }
}
