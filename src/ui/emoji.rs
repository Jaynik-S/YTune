//! Paint the system emoji font's COLR layers using the existing GDI target.
use std::{
    cmp::Ordering,
    collections::HashMap,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Foundation::*, Globalization::*, Graphics::Gdi::*};

const COLR: u32 = u32::from_le_bytes(*b"COLR");
const CPAL: u32 = u32::from_le_bytes(*b"CPAL");

fn read<const N: usize>(dc: HDC, tag: u32, offset: u32) -> Option<[u8; N]> {
    let mut data = [0; N];
    let n = unsafe { GetFontData(dc, tag, offset, data.as_mut_ptr().cast(), N as u32) };
    (n == N as u32).then_some(data)
}

type Layer = (u16, u32);

// COLR v0 records are also present in Segoe UI Emoji v1. Binary-search
// the sorted base glyphs in place instead of copying the multi-MB table.
fn layers(dc: HDC, glyph: u16) -> Option<Vec<Layer>> {
    let header = read::<14>(dc, COLR, 0)?;
    let bases = u32::from_be_bytes(header[4..8].try_into().ok()?);
    let records = u32::from_be_bytes(header[8..12].try_into().ok()?);
    let mut lo = 0;
    let mut hi = u16::from_be_bytes([header[2], header[3]]) as u32;
    while lo < hi {
        let mid = (lo + hi) / 2;
        let [a, b, c, d, e, f] = read(dc, COLR, bases.checked_add(6 * mid)?)?;
        match u16::from_be_bytes([a, b]).cmp(&glyph) {
            Ordering::Less => lo = mid + 1,
            Ordering::Greater => hi = mid,
            Ordering::Equal => {
                let first = u16::from_be_bytes([c, d]) as u32;
                let count = u16::from_be_bytes([e, f]) as u32;
                if count > 128
                    || first + count > u16::from_be_bytes([header[12], header[13]]) as u32
                {
                    return None;
                }
                let [a, b, c, d, e, f] = read(dc, CPAL, 8)?;
                let palette = u32::from_be_bytes([a, b, c, d])
                    .checked_add(4 * u16::from_be_bytes([e, f]) as u32)?;
                return (first..first + count)
                    .map(|i| {
                        let [a, b, c, d] = read(dc, COLR, records.checked_add(4 * i)?)?;
                        let entry = u16::from_be_bytes([c, d]);
                        // Preserve native fallback for foreground or translucent layers.
                        if entry == 0xffff {
                            return None;
                        }
                        let [blue, green, red, 255] =
                            read(dc, CPAL, palette.checked_add(4 * entry as u32)?)?
                        else {
                            return None;
                        };
                        Some((
                            u16::from_be_bytes([a, b]),
                            u32::from_le_bytes([red, green, blue, 0]),
                        ))
                    })
                    .collect();
            }
        }
    }
    None
}

#[derive(Default)]
pub(super) struct Cache(HashMap<u16, Vec<Layer>>);
impl Cache {
    // Let Uniscribe handle variation selectors, modifiers and joiners. Keep
    // DrawText's normal fallback and ellipsis by clipping out only painted cells.
    pub fn paint(&mut self, dc: HDC, text: &[u16], bounds: RECT, align: u32) -> i32 {
        let n = text.len() as i32;
        let mut items = vec![SCRIPT_ITEM::default(); text.len() + 2];
        let mut count = 0;
        let mut size = SIZE::default();
        let mut widths = vec![0; text.len() + 1];
        unsafe {
            if ScriptItemize(
                text.as_ptr(),
                n,
                n + 1,
                null(),
                null(),
                items.as_mut_ptr(),
                &mut count,
            ) < 0
                // Logical advances cannot place visually reordered RTL runs.
                || items[..count as usize]
                    .iter()
                    .any(|it| it.a.s._bitfield & 1 != 0)
                || GetTextExtentExPointW(
                    dc,
                    text.as_ptr(),
                    n,
                    i32::MAX,
                    null_mut(),
                    widths[1..].as_mut_ptr(),
                    &mut size,
                ) == 0
            {
                return 0;
            }
            let saved = SaveDC(dc);
            if saved == 0 {
                return 0;
            }
            let slack = (bounds.right - bounds.left - size.cx).max(0);
            let x = bounds.left
                + match align {
                    DT_CENTER => slack / 2,
                    DT_RIGHT => slack,
                    _ => 0,
                };
            let y = bounds.top + (bounds.bottom - bounds.top - size.cy) / 2;
            let mut limit = bounds.right;
            if size.cx > bounds.right - bounds.left {
                let mut dots = SIZE::default();
                GetTextExtentPoint32W(dc, [46; 3].as_ptr(), 3, &mut dots);
                limit -= dots.cx;
            }
            let mut cache = null_mut();
            for pair in items.windows(2).take(count as usize) {
                let start = pair[0].iCharPos as usize;
                let end = pair[1].iCharPos as usize;
                let run = &text[start..end];
                if x + widths[start] >= limit {
                    break;
                }
                if run.iter().all(|&u| u < 0x2000) || run.contains(&0xfe0e) {
                    continue;
                }
                let mut analysis = pair[0].a;
                let mut clusters = vec![0; run.len()];
                let mut glyphs = vec![0; run.len() * 2 + 16];
                let mut attrs = vec![SCRIPT_VISATTR::default(); glyphs.len()];
                let mut len = 0;
                if ScriptShape(
                    dc,
                    &mut cache,
                    run.as_ptr(),
                    run.len() as i32,
                    glyphs.len() as i32,
                    &mut analysis,
                    glyphs.as_mut_ptr(),
                    clusters.as_mut_ptr(),
                    attrs.as_mut_ptr(),
                    &mut len,
                ) < 0
                {
                    continue;
                }
                for (i, &idx) in clusters.iter().enumerate() {
                    if i > 0 && clusters[i - 1] == idx {
                        continue;
                    }
                    let Some(&id) = glyphs[..len as usize].get(idx as usize) else {
                        continue;
                    };
                    if id == 0 || run[i] == 32 {
                        continue;
                    }
                    let left = x + widths[start + i];
                    let next = clusters[i..]
                        .iter()
                        .position(|&v| v != idx)
                        .map_or(end, |k| start + i + k);
                    let right = x + widths[next];
                    if right > limit || right <= left {
                        continue;
                    }
                    if self.0.len() >= 64 && !self.0.contains_key(&id) {
                        self.0.clear();
                    }
                    let colors = self
                        .0
                        .entry(id)
                        .or_insert_with(|| layers(dc, id).unwrap_or_default());
                    if colors.is_empty() {
                        continue;
                    }
                    for &(index, color) in colors.iter() {
                        SetTextColor(dc, color);
                        ExtTextOutW(
                            dc,
                            left,
                            y,
                            ETO_GLYPH_INDEX | ETO_CLIPPED,
                            &bounds,
                            &index,
                            1,
                            null(),
                        );
                    }
                    ExcludeClipRect(dc, left, bounds.top, right, bounds.bottom);
                }
            }
            ScriptFreeCache(&mut cache);
            saved
        }
    }
}
