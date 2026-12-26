//! A persistent GDI back buffer with device-independent coordinates.
use crate::{
    art::Bitmap,
    config::{Settings, Theme},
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
    pub surface: u32,
    pub text: u32,
    pub accent: u32,
    pub soft: u32,
    pub line: u32,
    pub hover: u32,
    pub field: u32,
    pub ink: u32,
    pub rail: u32,
}
impl Palette {
    pub fn new(s: &Settings) -> Self {
        let [bg, surface, text, accent] = s
            .active()
            .and_then(|t| t.colors().ok())
            .unwrap_or_else(|| Theme::default().colors().unwrap());
        let l = (accent >> 16) * 299 + ((accent >> 8) & 255) * 587 + (accent & 255) * 114;
        Self {
            bg,
            surface,
            text,
            accent,
            soft: mix(bg, text, 64),
            line: mix(bg, text, 11),
            hover: mix(bg, text, 9),
            field: mix(bg, text, 6),
            ink: if l >= 140000 { 0x131711 } else { 0xffffff },
            rail: mix(bg, surface, 48),
        }
    }
}

pub struct Buffer {
    pub dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    fonts: RefCell<HashMap<(i32, i32), HFONT>>,
    pub dpi: i32,
}
impl Buffer {
    pub fn new(target: HDC, w: i32, h: i32, dpi: i32) -> Self {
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
                previous,
                fonts: RefCell::default(),
                dpi,
            }
        }
    }
    pub fn font(&self, size: i32, weight: i32) -> HFONT {
        *self
            .fonts
            .borrow_mut()
            .entry((size, weight))
            .or_insert_with(|| {
                let face = match weight {
                    0 => "Segoe MDL2 Assets",
                    600 => "Segoe UI Semibold",
                    _ => "Segoe UI",
                };
                unsafe {
                    CreateFontW(
                        -px(size, self.dpi),
                        0,
                        0,
                        0,
                        if weight == 0 { 400 } else { weight },
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET as u32,
                        0,
                        0,
                        CLEARTYPE_QUALITY as u32,
                        0,
                        wide(face).as_ptr(),
                    )
                }
            })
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
    fn draw(&self, r: R, s: &str, size: i32, weight: i32, c: u32, align: u32) {
        if s.is_empty() || r.2 <= 0 || r.3 <= 0 {
            return;
        }
        let mut chars: Vec<u16> = s.encode_utf16().take(2048).collect();
        unsafe {
            SelectObject(self.dc, self.font(size, weight));
            SetTextColor(self.dc, win(c));
            DrawTextW(
                self.dc,
                chars.as_mut_ptr(),
                chars.len() as i32,
                &mut r.physical(self.dpi),
                DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | align,
            );
        }
    }
    pub fn text(&self, r: R, s: &str, size: i32, c: u32) {
        self.draw(r, s, size, 400, c, DT_LEFT)
    }
    pub fn label(&self, r: R, s: &str, size: i32, c: u32) {
        self.draw(r, s, size, 600, c, DT_LEFT)
    }
    pub fn center(&self, r: R, s: &str, size: i32, c: u32) {
        self.draw(r, s, size, 600, c, DT_CENTER)
    }
    pub fn right(&self, r: R, s: &str, size: i32, c: u32) {
        self.draw(r, s, size, 400, c, DT_RIGHT)
    }
    pub fn icon(&self, r: R, ch: u16, size: i32, c: u32) {
        if let Some(ch) = char::from_u32(ch as u32) {
            self.draw(r, &ch.to_string(), size, 0, c, DT_CENTER)
        }
    }
    pub fn lyric(&self, r: R, s: &str, size: i32, c: u32) {
        let mut chars: Vec<u16> = s.encode_utf16().take(2048).collect();
        let mut bounds = r.physical(self.dpi);
        let mut measured = bounds;
        let flags = DT_NOPREFIX | DT_WORDBREAK | DT_EDITCONTROL;
        unsafe {
            SelectObject(self.dc, self.font(size, 600));
            SetTextColor(self.dc, win(c));
            DrawTextW(
                self.dc,
                chars.as_mut_ptr(),
                chars.len() as i32,
                &mut measured,
                flags | DT_CALCRECT,
            );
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

// A small alpha-masked pear and play mark. Reuse the same HICON in the
// non-client area, title bar, task switcher and taskbar.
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
        for (n, p) in data.iter_mut().enumerate() {
            let mut count = 0;
            for i in 0..16 {
                let x = (n % 64) as f32 + (i % 4) as f32 * 0.25 - 31.5;
                let y = (n / 64) as f32 + (i / 4) as f32 * 0.25;
                let leaf = ((x - 10.) * 0.8 - (y - 7.) * 0.6).powi(2) / 96.
                    + ((x - 10.) * 0.6 + (y - 7.) * 0.8).powi(2) / 18.
                    < 1.;
                let body = ((y - 40.) / 23.).powi(2)
                    + (x / (19.5 + 6. * ((y - 39.) / 9.).tanh())).powi(2)
                    < 1.;
                let play = (-6.0..=11.0).contains(&x) && (y - 43.).abs() < (11. - x) * 0.59;
                if leaf || (body && !play) {
                    count += 1
                }
            }
            let channel = |n: u32| n * count / 16;
            *p = channel(255) << 24 | channel(193) << 16 | channel(232) << 8 | channel(147);
        }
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
