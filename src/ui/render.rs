use super::draw::*;
use crate::{
    app::{App, AppUpdate, SongAction},
    art::Art,
    auth::Status,
    config::{Backdrop, Homepage, Repeat, Theme},
    model::*,
};
use std::ops::Deref;

pub const TOP: i32 = 58;
pub const BAR: i32 = 92;
const GUTTER: i32 = 32;
pub const CURRENT: usize = usize::MAX;
pub const HOME: u16 = 0xe80f;
const SEARCH: u16 = 0xe721;
const MUSIC: u16 = 0xec4f;
const LYRICS: u16 = 0xe8bd;
const QUEUE: u16 = 0xe8fd;
const ADD: u16 = 0xe710;
const PLAY: u16 = 0xe768;
const MORE: u16 = 0xe712;

fn date(seconds: Option<u64>) -> String {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::FileTimeToSystemTime,
    };
    let Some(ticks) = seconds
        .and_then(|t| t.checked_add(11_644_473_600))
        .and_then(|t| t.checked_mul(10_000_000))
    else {
        return "Unknown".into();
    };
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut day = SYSTEMTIME::default();
    if unsafe { FileTimeToSystemTime(&file, &mut day) } == 0 {
        return "Unknown".into();
    }
    format!("{:04}-{:02}-{:02}", day.wYear, day.wMonth, day.wDay)
}

pub fn rail(w: i32) -> i32 {
    if w < 960 { 68 } else { 184 }
}
pub fn search(w: i32) -> R {
    let x = rail(w) + 94;
    R(x, 12, (w - x - 260).clamp(192, 440), 34)
}
pub fn volume_area(w: i32, h: i32) -> R {
    R(w - 186, h - BAR / 2 - 28, 170, 56)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Go(View),
    Back,
    Forward,
    Min,
    Max,
    Close,
    Focus,
    Clear,
    Reload,
    LoadMore,
    Row(usize),
    Menu(usize),
    Slide(usize, usize),
    Toggle,
    Next,
    Prev,
    Shuffle,
    Repeat,
    Seek,
    Volume,
    Mute,
    Autoplay,
    TogglePanel,
    Queue(usize),
    Drop(usize),
    Current(SongAction),
    Jump(u64),
    Song(SongAction),
    Dismiss,
    SetHomepage(Homepage),
    Step(i32),
    Cookies,
    Paste,
    CheckSession,
    SignOut,
    Update,
    UpdatePlayer,
    Import,
    SetBackdrop(Backdrop),
    Theme(Option<usize>),
    Delete(usize),
    Scroll,
}
pub type Menu = (i32, i32, Item, bool);
#[derive(Clone)]
pub struct Hit {
    pub r: R,
    pub act: Act,
    pub tip: &'static str,
}
pub struct Frame<'a> {
    pub b: &'a Buffer,
    pub p: Palette,
    pub w: i32,
    pub h: i32,
    pub mouse: (i32, i32),
    pub hits: Vec<Hit>,
    pub max_scroll: i32,
    pub bounds: Option<R>,
    pub maximized: bool,
    pub editing: bool,
    pub seek_preview: Option<f64>,
    pub lyric_offset: i32,
}
impl Deref for Frame<'_> {
    type Target = Buffer;
    fn deref(&self) -> &Buffer {
        self.b
    }
}
impl Frame<'_> {
    pub fn hit(&mut self, mut r: R, act: Act, tip: &'static str) -> bool {
        if let Some(b) = self.bounds {
            let y = r.1.max(b.1);
            r.3 = (r.1 + r.3).min(b.1 + b.3) - y;
            r.1 = y;
        }
        if r.3 <= 0 {
            return false;
        }
        self.hits.push(Hit { r, act, tip });
        r.has(self.mouse)
    }
    fn button(&mut self, r: R, glyph: u16, s: i32, act: Act, tip: &'static str, on: bool) {
        let over = self.hit(r, act, tip);
        if over {
            self.rounded(r.inset(1), 5, self.p.hover)
        }
        self.icon(
            r,
            glyph,
            s,
            if on {
                self.p.accent_text
            } else if over {
                self.p.text
            } else {
                self.p.soft
            },
        );
    }
    fn action(&mut self, r: R, label: &str, a: Act, primary: bool) {
        let over = self.hit(r, a, "");
        let p = self.p;
        let bg = if primary {
            if over {
                mix(p.accent, p.text, 14)
            } else {
                p.accent
            }
        } else if over {
            mix(p.bg, p.text, 15)
        } else {
            p.hover
        };
        self.rounded(r, 5, bg);
        self.center(r, label, 14, if primary { p.ink } else { p.text });
    }
    fn cover(&self, art: &mut Art, r: R, src: &str, large: bool) {
        let size = if large {
            384
        } else if r.2 <= 64 {
            96
        } else if self.h > 1400 {
            128
        } else {
            208
        };
        if let Some(bitmap) = art.get(src, size) {
            self.bitmap(r, bitmap)
        } else {
            self.rounded(r, 4, self.p.hover);
            self.icon(
                r,
                MUSIC,
                (r.2 / 3).clamp(14, 58),
                mix(self.p.bg, self.p.text, 34),
            )
        }
    }
    fn nav(&mut self, y: i32, label: &'static str, glyph: u16, view: View, on: bool) {
        let w = rail(self.w);
        let r = R(12, y, w - 24, 38);
        let over = self.hit(r, Act::Go(view), if w < 90 { label } else { "" });
        let p = self.p;
        if on || over {
            self.rounded(r, 5, if on { p.selected } else { p.hover })
        }
        let c = if on {
            p.accent_text
        } else if over {
            p.text
        } else {
            mix(p.bg, p.text, 77)
        };
        self.icon(R(13, y, 42, 38), glyph, 17, c);
        if w > 90 {
            self.label(R(56, y, w - 72, 38), label, 15, c)
        }
    }
    fn chrome(&mut self, a: &App) {
        let (w, h, s, p) = (self.w, self.h, rail(self.w), self.p);
        let v = &a.history.current;
        self.background(R(0, 0, s, h - BAR), p.rail, p.surface_opacity);
        if self.has_alpha() {
            self.background(R(s, 0, w - s, TOP), p.surface, p.surface_opacity);
        }
        self.fill(R(s - 1, 0, 1, h - BAR), p.line);
        self.fill(R(s, TOP - 1, w - s, 1), p.line);
        if s > 90 {
            self.bold(R(58, 0, 122, TOP), "YTune", 19, p.text)
        }
        for (x, enabled, ch, act, tip) in [
            (
                s + 16,
                a.history.can_back() || a.add_song.is_some(),
                0xe76b,
                Act::Back,
                "Back",
            ),
            (
                s + 48,
                a.history.can_forward(),
                0xe76c,
                Act::Forward,
                "Forward",
            ),
        ] {
            let r = R(x, 13, 32, 32);
            if enabled {
                self.button(r, ch, 15, act, tip, false)
            } else {
                self.icon(r, ch, 14, mix(p.bg, p.text, 24))
            }
        }
        let r = search(w);
        self.rounded(r, 6, p.field);
        self.icon(R(r.0 + 2, r.1, 34, r.3), SEARCH, 14, p.soft);
        self.hit(r, Act::Focus, "");
        if !self.editing {
            if let View::Search(q, _) = v
                && !q.is_empty()
            {
                self.text(R(r.0 + 36, r.1, r.2 - 70, r.3), q, 14, p.text);
                self.button(
                    R(r.0 + r.2 - 31, r.1 + 2, 29, 30),
                    0xe711,
                    11,
                    Act::Clear,
                    "Clear search",
                    false,
                )
            } else {
                self.text(R(r.0 + 36, r.1, r.2 - 93, r.3), "Search music", 14, p.soft);
                self.right(R(r.0 + r.2 - 65, r.1, 52, r.3), "Ctrl K", 12, p.soft);
            }
        }
        if !a.has_session() {
            let sign = R(w - 226, 12, 72, 34);
            let over = self.hit(sign, Act::Go(View::Settings), "");
            self.center(
                sign,
                "Sign in",
                13,
                if over { p.text } else { p.accent_text },
            );
        } else {
            self.button(
                R(w - 200, 12, 34, 34),
                0xe77b,
                16,
                Act::Go(View::Settings),
                "Account",
                false,
            )
        }
        for (i, g, act) in [
            (3, 0xe921, Act::Min),
            (2, if self.maximized { 0xe923 } else { 0xe922 }, Act::Max),
            (1, 0xe8bb, Act::Close),
        ] {
            let r = R(w - i * 46, 0, 46, TOP - 1);
            let over = self.hit(r, act, "");
            if over {
                self.fill(r, if i == 1 { 0xe40028 } else { p.hover })
            }
            self.icon(r, g, 11, if i == 1 && over { 0xffffff } else { p.text })
        }
        self.nav(78, "Home", HOME, View::Home, matches!(v, View::Home));
        self.nav(
            120,
            "Explore",
            0xe774,
            View::Explore,
            matches!(v, View::Explore),
        );
        self.nav(
            162,
            "Search",
            SEARCH,
            View::Search(String::new(), None),
            matches!(v, View::Search(..)),
        );
        self.nav(
            204,
            "Library",
            0xe8f1,
            View::Library(Kind::Playlist),
            matches!(v, View::Library(_)),
        );
        self.fill(R(20, 262, s - 40, 1), p.line);
        self.nav(
            282,
            "Now playing",
            MUSIC,
            View::Playing,
            matches!(v, View::Playing) || a.panel_collapsed,
        );
        self.nav(324, "Lyrics", LYRICS, View::Lyrics, a.lyrics_visible());
        self.nav(
            h - BAR - 56,
            "Settings",
            0xe713,
            View::Settings,
            matches!(v, View::Settings),
        );
    }
    fn metadata(&self, r: R, title: &str, subtitle: &str, color: u32) {
        if subtitle.is_empty() {
            self.label(r, title, 15, color);
        } else {
            let cy = r.1 + r.3 / 2;
            self.label(R(r.0, cy - 23, r.2, 23), title, 15, color);
            self.text(R(r.0, cy, r.2, 21), subtitle, 13, self.p.soft);
        }
    }

    pub(super) fn player(&mut self, a: &mut App) {
        let (w, y, p) = (self.w, self.h - BAR, self.p);
        self.background(R(0, y, w, BAR), p.surface, p.surface_opacity);
        self.fill(R(0, y, w, 1), p.line);
        let mid = w / 2;
        let cy = y + BAR / 2;
        // Keep room for both side groups at the minimum window width.
        let span = (w / 3).min(w - 572).clamp(234, 520);
        let left = mid - span / 2;
        let compact = w < 960;
        let pad = if compact { 16 } else { 20 };
        let size = if compact { 48 } else { 52 };
        let art = R(pad, cy - size / 2, size, size);
        let x = pad + size + 12;
        let add = R(left.min(430) - 46, cy - 18, 36, 36);
        let (title, subtitle) = if let Some(song) = a.deck.queue.current() {
            self.cover(&mut a.art, art, &song.art, false);
            self.hit(
                R(pad, cy - 28, add.0 - pad, 56),
                Act::Go(View::Playing),
                "Now playing",
            );
            self.button(
                add,
                ADD,
                16,
                Act::Current(SongAction::Add),
                "Add to playlist",
                false,
            );
            (
                song.title.as_str(),
                if a.deck.loading {
                    "Opening audio…"
                } else {
                    song.subtitle.as_str()
                },
            )
        } else {
            self.rounded(art, 4, p.hover);
            self.icon(art, MUSIC, 20, p.soft);
            ("Nothing playing", "Choose a song")
        };
        self.metadata(R(x, y, add.0 - x - 6, BAR), title, subtitle, p.text);

        let controls = cy - 15;
        let button = |dx| R(mid + dx - 18, controls - 18, 36, 36);
        self.button(
            button(-96),
            0xe8b1,
            16,
            Act::Shuffle,
            "Shuffle",
            a.cfg.shuffle,
        );
        self.button(button(-50), 0xe892, 17, Act::Prev, "Previous", false);
        self.button(button(50), 0xe893, 17, Act::Next, "Next", false);
        self.button(
            button(96),
            if a.cfg.repeat == Repeat::One {
                0xe8ed
            } else {
                0xe8ee
            },
            16,
            Act::Repeat,
            match a.cfg.repeat {
                Repeat::Off => "Repeat off",
                Repeat::All => "Repeat all",
                Repeat::One => "Repeat one",
            },
            a.cfg.repeat != Repeat::Off,
        );
        let playing = a.deck.playing;
        let r = R(mid - 20, controls - 20, 40, 40);
        let over = self.hit(r, Act::Toggle, if playing { "Pause" } else { "Play" });
        self.rounded(r, 20, if over { p.accent } else { p.text });
        self.icon(
            R(r.0 + i32::from(!playing), r.1, r.2, r.3),
            if playing { 0xe769 } else { PLAY },
            17,
            if over { p.ink } else { p.bg },
        );
        let duration = a.deck.duration();
        let frac = self
            .seek_preview
            .unwrap_or_else(|| a.deck.position() as f64 / duration.max(1) as f64)
            .clamp(0., 1.);
        let timeline = cy + 22;
        let total = clock((duration / 1000) as u32);
        // Reserve equal space for both clocks, including three-digit minutes.
        let time_width = (total.len() as i32 * 8 + 2).max(36);
        let inset = time_width + 10;
        self.right(
            R(left, timeline - 11, time_width, 22),
            &clock((frac * duration as f64 / 1000.) as u32),
            13,
            p.soft,
        );
        self.text(
            R(left + span - time_width, timeline - 11, time_width, 22),
            &total,
            13,
            p.soft,
        );
        self.slider(
            R(left + inset, timeline - 10, span - 2 * inset, 20),
            frac,
            Act::Seek,
            false,
        );

        let volume = volume_area(w, self.h);
        let tool = |dx| R(volume.0 + dx, cy - 18, 36, 36);
        self.button(
            tool(-84),
            LYRICS,
            17,
            Act::Go(View::Lyrics),
            "Lyrics",
            a.lyrics_visible(),
        );
        self.button(
            tool(-44),
            QUEUE,
            17,
            Act::Go(View::Playing),
            "Up next",
            a.history.current == View::Playing && !a.panel_collapsed,
        );
        let vol = a.cfg.volume;
        self.button(
            tool(0),
            if vol == 0 { 0xe74f } else { 0xe767 },
            17,
            Act::Mute,
            "Mute",
            false,
        );
        let slider = R(volume.0 + 42, cy - 10, 78, 20);
        self.slider(slider, vol as f64 / 100., Act::Volume, true);
        let percent = format!("{vol}%");
        self.right(R(w - 60, cy - 11, 40, 22), &percent, 13, p.soft);
        if a.volume_hud.is_some() {
            let hud = R(slider.0, y - 43, slider.2, 32);
            self.rounded(hud, 5, p.text);
            self.center(hud, &percent, 14, p.bg);
        }
    }
    fn slider(&mut self, r: R, frac: f64, a: Act, volume: bool) {
        let active = self.hit(r, a, "");
        let p = self.p;
        let x = (r.2 as f64 * frac).round() as i32;
        self.rounded(R(r.0, r.1 + 8, r.2, 4), 2, mix(p.surface, p.text, 20));
        let color = if active || !volume { p.accent } else { p.text };
        if x > 0 {
            self.rounded(R(r.0, r.1 + 8, x, 4), 2, color)
        }
        if active || self.seek_preview.is_some() && !volume {
            self.rounded(R(r.0 + x - 5, r.1 + 5, 10, 10), 5, color)
        }
    }
    fn tabs(&mut self, mut x: i32, y: i32, choices: &[(&str, View)], active: &View) {
        let p = self.p;
        for (label, view) in choices {
            let width = label.chars().count() as i32 * 7 + 12;
            let on = view == active;
            let over = self.hit(R(x - 3, y, width + 6, 36), Act::Go(view.clone()), "");
            self.label(
                R(x, y, width, 34),
                label,
                15,
                if on {
                    p.accent_text
                } else if over {
                    p.text
                } else {
                    p.soft
                },
            );
            if on {
                self.fill(R(x, y + 34, width - 7, 2), p.accent)
            }
            x += width + 17;
        }
    }
    fn empty(&mut self, y: i32, title: &str, note: &str, button: Option<(&str, Act)>) {
        let x = rail(self.w);
        let w = self.w - x;
        let p = self.p;
        self.center(R(x + 20, y, w - 40, 36), title, 19, p.text);
        self.center(R(x + 25, y + 38, w - 50, 27), note, 14, p.soft);
        if let Some((label, act)) = button {
            self.action(R(x + (w - 144) / 2, y + 84, 144, 34), label, act, true)
        }
    }
    fn tile(&mut self, art: &mut Art, r: R, index: usize, s: &Item) {
        let p = self.p;
        let over = self.hit(r, Act::Row(index), "");
        let R(x, y, w, _) = r;
        self.cover(art, R(x, y, w, w), &s.art, false);
        if over && s.song() {
            self.rounded(R(x + w - 44, y + w - 44, 34, 34), 17, p.accent);
            self.icon(R(x + w - 43, y + w - 44, 34, 34), PLAY, 15, p.ink)
        }
        self.label(
            R(x, y + w + 8, w, 23),
            &s.title,
            15,
            if over { p.accent_text } else { p.text },
        );
        self.text(R(x, y + w + 31, w, 21), &s.subtitle, 13, p.soft)
    }
    fn track(&mut self, art: &mut Art, r: R, i: usize, s: &Item, queue: bool, current: bool) {
        let p = self.p;
        let R(x, y, w, h) = r;
        let over = self.hit(r, if queue { Act::Queue(i) } else { Act::Row(i) }, "");
        if over || current {
            self.rounded(r, 4, if over { p.hover } else { p.current })
        }
        if over && s.song() {
            self.icon(R(x + 7, y, 40, h), PLAY, 17, p.accent_text)
        } else {
            self.cover(art, R(x + 7, y + (h - 40) / 2, 40, 40), &s.art, false)
        }
        let desc = if !s.song() {
            w - 108
        } else if !queue && w > 660 {
            w / 2 - 62
        } else {
            w - 166
        };
        self.metadata(
            R(x + 60, y, desc, h),
            &s.title,
            &s.subtitle,
            if current || over {
                p.accent_text
            } else {
                p.text
            },
        );
        if s.song() {
            if !queue && w > 660 {
                self.text(R(x + w / 2 + 12, y, w / 2 - 170, h), &s.album, 13, p.soft)
            }
            if s.seconds > 0 {
                self.right(R(x + w - 103, y, 53, h), &clock(s.seconds), 13, p.soft)
            }
            if queue && !current {
                self.button(
                    R(x + w - 39, y + 11, 33, 33),
                    0xe711,
                    12,
                    Act::Drop(i),
                    "Remove from queue",
                    false,
                )
            } else {
                self.button(
                    R(x + w - 39, y + 11, 33, 33),
                    MORE,
                    16,
                    Act::Menu(if queue { CURRENT } else { i }),
                    "Song options",
                    false,
                )
            }
        } else {
            self.icon(R(x + w - 43, y, 36, h), 0xe76c, 12, p.soft)
        }
    }

    fn browse(&mut self, a: &mut App, start: i32) -> i32 {
        let (x, p) = (rail(self.w) + GUTTER, self.p);
        let w = self.w - x - GUTTER;
        let v = a.history.current.clone();
        let mut y = start + 24 - a.scroll;
        let heading = match &v {
            View::Search(..) => "Search",
            View::Library(Kind::Collection) => "Recently played",
            View::Library(_) => {
                if a.add_song.is_some() {
                    "Add to playlist"
                } else {
                    "Library"
                }
            }
            View::Detail(item) => &item.title,
            View::Explore => "Explore",
            _ => "Home",
        };
        let mut offset = 0;
        if let View::Detail(item) = &v
            && !item.art.is_empty()
        {
            if y + 98 >= start {
                self.cover(&mut a.art, R(x, y, 94, 94), &item.art, false)
            }
            offset = 114;
            self.text(
                R(x + offset, y + 52, w - offset - 52, 25),
                &item.subtitle,
                14,
                p.soft,
            );
            y += 10;
        }
        self.label(R(x + offset, y, w - offset - 56, 43), heading, 29, p.text);
        if v.remote() && !a.loading {
            self.button(
                R(x + w - 34, y + 5, 34, 34),
                0xe72c,
                15,
                Act::Reload,
                "Refresh",
                false,
            )
        }
        y += if offset > 0 { 109 } else { 53 };
        if let Some(picker) = &a.add_song {
            self.text(R(x, y, w - 96, 34), &picker.song.title, 14, p.soft);
            self.action(R(x + w - 87, y, 86, 32), "Cancel", Act::Back, false);
            y += 52;
        } else if let View::Library(_) = v {
            self.tabs(
                x,
                y,
                &[
                    ("Liked songs", View::Library(Kind::Song)),
                    ("Playlists", View::Library(Kind::Playlist)),
                    ("Albums", View::Library(Kind::Album)),
                    ("Artists", View::Library(Kind::Artist)),
                    ("History", View::Library(Kind::Collection)),
                ],
                &v,
            );
            y += 56;
            if !a.has_session() {
                self.empty(
                    y + 52,
                    "Your music library",
                    "Import your YouTube Music cookies to see your saved music.",
                    Some(("Open settings", Act::Go(View::Settings))),
                );
                return 0;
            }
        } else if let View::Search(q, _) = &v {
            let choices = [
                ("All", None),
                ("Songs", Some(Kind::Song)),
                ("Albums", Some(Kind::Album)),
                ("Artists", Some(Kind::Artist)),
                ("Playlists", Some(Kind::Playlist)),
            ]
            .map(|(name, k)| (name, View::Search(q.clone(), k)));
            self.tabs(x, y, &choices, &v);
            y += 56;
            if q.is_empty() {
                self.empty(
                    y + 58,
                    "Find music",
                    "Search for a song, album, artist or playlist.",
                    Some(("Start typing", Act::Focus)),
                );
                return 0;
            }
        } else if let View::Detail(_) = v
            && let Some(i) = a.page.items().position(Item::song)
        {
            self.action(R(x, y, 110, 34), "Play all", Act::Row(i), true);
            self.text(
                R(x + 129, y, w - 130, 34),
                &format!("{} songs", a.page.items().filter(|s| s.song()).count()),
                13,
                p.soft,
            );
            y += 50;
        }
        let cols = ((w + 18) / 166).clamp(3, 9) as usize;
        let size = (w - 16 * (cols as i32 - 1)) / cols as i32;
        let mut base = 0;
        for group in 0..a.page.shelves.len() {
            let shelf = &a.page.shelves[group];
            let n = shelf.items.len();
            let cards = !shelf.items.iter().any(|s| s.kind == Kind::Collection)
                && shelf.items.iter().all(|s| !s.art.is_empty())
                && (shelf.items.iter().all(|s| !s.song()) || matches!(v, View::Home))
                && !matches!(v, View::Search(..))
                && a.add_song.is_none();
            let sliding = cards
                && (matches!(
                    v,
                    View::Home
                        | View::Explore
                        | View::Detail(Item {
                            kind: Kind::Artist,
                            ..
                        })
                ) && n > cols);
            let first = if sliding {
                a.carousel.get(&group).copied().unwrap_or(0).min(n - cols)
            } else {
                0
            };
            if !shelf.title.is_empty() || sliding {
                self.label(R(x, y, w - 100, 32), &shelf.title, 19, p.text);
                if sliding {
                    for (idx, g, target) in [
                        (0, 0xe76b, first.saturating_sub(cols)),
                        (1, 0xe76c, (first + cols).min(n - cols)),
                    ] {
                        let r = R(x + w - 66 + idx * 34, y, 30, 30);
                        if target != first {
                            self.button(r, g, 13, Act::Slide(group, target), "", false)
                        } else {
                            self.icon(r, g, 13, p.line)
                        }
                    }
                }
                y += 45;
            }
            if cards {
                let count = if sliding { cols } else { n };
                for j in 0..count {
                    let row = j / cols;
                    let cy = y + row as i32 * (size + 72);
                    if cy + size + 55 < start || cy >= self.h - BAR {
                        continue;
                    }
                    let r = R(x + (j % cols) as i32 * (size + 16), cy, size, size + 52);
                    self.tile(&mut a.art, r, base + first + j, &shelf.items[first + j]);
                }
                y += count.div_ceil(cols) as i32 * (size + 72);
            } else {
                for (j, s) in shelf.items.iter().enumerate() {
                    if y + 55 >= start && y < self.h - BAR {
                        if s.kind == Kind::Collection {
                            let r = R(x, y, w, 44);
                            let over = self.hit(r, Act::Row(base + j), "");
                            self.rounded(r, 4, if over { p.hover } else { p.field });
                            self.label(R(x + 18, y, w - 60, 44), &s.title, 14, p.text);
                            self.icon(R(x + w - 41, y, 30, 44), 0xe76c, 13, p.soft)
                        } else {
                            let current = a.deck.queue.current().is_some_and(|v| v.id == s.id);
                            self.track(
                                &mut a.art,
                                R(x - 7, y, w + 14, 55),
                                base + j,
                                s,
                                false,
                                current,
                            )
                        }
                    }
                    y += 55;
                }
                y += 14;
            }
            base += n;
        }
        if a.loading {
            self.text(R(x, y + 10, w, 36), "Loading music…", 14, p.soft);
            y += 62
        } else if let Some(error) = &a.error {
            self.empty(
                y + 28,
                "Couldn’t load music",
                error,
                Some((
                    "Try again",
                    if a.page.continuation.is_some() {
                        Act::LoadMore
                    } else {
                        Act::Reload
                    },
                )),
            );
            y += 164;
        } else {
            if base == 0 {
                let note = if matches!(
                    v,
                    View::Detail(Item {
                        kind: Kind::Playlist,
                        ..
                    })
                ) {
                    "This playlist may contain only videos or unavailable tracks."
                } else {
                    "Try a different search or refresh the page."
                };
                self.empty(y + 40, "No music to show", note, None);
                y += 130;
            }
            if a.page.continuation.is_some() {
                self.action(
                    R(x + (w - 126) / 2, y + 4, 126, 34),
                    "Load more",
                    Act::LoadMore,
                    false,
                );
                y += 52;
            }
        }
        y + 20 + a.scroll - (self.h - BAR)
    }
    fn playing(&mut self, a: &mut App, start: i32) -> i32 {
        let p = self.p;
        let left = rail(self.w);
        let avail = self.w - left;
        let area = self.h - start - BAR;
        let Some(s) = a.deck.queue.current() else {
            self.empty(
                start + area / 3,
                "Nothing playing",
                "Pick a song to see your queue and lyrics.",
                Some(("Search music", Act::Go(View::Search(String::new(), None)))),
            );
            return 0;
        };
        let split = if a.panel_collapsed {
            self.w
        } else {
            left + (avail * 48 / 100).min(650)
        };
        let side = (split - left - 70).min(area - 210).clamp(140, 410);
        let mid = (left + split) / 2;
        let y = start + ((area - side - 146) / 2).max(24);
        self.cover(&mut a.art, R(mid - side / 2, y, side, side), &s.art, true);
        self.center(
            R(left + 20, y + side + 16, split - left - 40, 32),
            &s.title,
            20,
            p.text,
        );
        self.center(
            R(left + 20, y + side + 48, split - left - 40, 24),
            &s.subtitle,
            14,
            p.soft,
        );
        if let Some(quality) = &a.deck.quality {
            self.center(
                R(left + 20, y + side + 74, split - left - 40, 20),
                quality,
                12,
                p.soft,
            );
        }
        let sy = y + side + 104;
        self.button(
            R(mid - 43, sy, 38, 38),
            0xe93e,
            18,
            Act::Current(SongAction::Radio),
            "Start radio",
            false,
        );
        self.button(
            R(mid + 5, sy, 38, 38),
            MORE,
            17,
            Act::Menu(CURRENT),
            "Song options",
            false,
        );
        let toggle = R(self.w - 53, start + 22, 34, 34);
        if a.panel_collapsed {
            self.button(
                toggle,
                0xe76b,
                14,
                Act::TogglePanel,
                "Show up next and lyrics",
                false,
            );
            return 0;
        }
        self.button(
            toggle,
            0xe76c,
            14,
            Act::TogglePanel,
            "Hide up next and lyrics",
            false,
        );
        self.fill(R(split, start, 1, area), p.line);
        let words = a.lyrics_visible();
        let x = split + 25;
        let w = self.w - x - 25;
        let header_end = toggle.0 - 14;
        self.tabs(
            x,
            start + 22,
            &[("Up next", View::Playing), ("Lyrics", View::Lyrics)],
            &a.history.current,
        );
        if !words {
            let auto = R(header_end - 106, start + 23, 106, 32);
            let hot = self.hit(auto, Act::Autoplay, "Continue with radio");
            self.right(
                R(auto.0, auto.1, 66, 32),
                "Autoplay",
                13,
                if hot { p.text } else { p.soft },
            );
            self.toggle(R(header_end - 30, start + 31, 30, 16), a.cfg.autoplay);
        }
        let top = start + 78;
        let h = self.h - BAR - top - 10;
        let bounds = R(x - 8, top, w + 16, h);
        self.clip(bounds);
        self.bounds = Some(bounds);
        let mut max = 0;
        if words {
            if let Some(Some(l)) = a.words() {
                let active = l.active(a.deck.position());
                let synced = l.synced();
                let line_height = if w < 480 { 66 } else { 58 };
                let first_line = if synced {
                    let current = active.unwrap_or(0) as i32 * line_height;
                    let end = l.lines.len().saturating_sub(1) as i32 * line_height;
                    top + h * 2 / 5 - (current + self.lyric_offset).clamp(0, end)
                } else {
                    top + 5 - a.scroll
                };
                for (i, (time, line)) in l.lines.iter().enumerate() {
                    let cy = first_line + i as i32 * line_height;
                    if cy + line_height < top || cy > top + h {
                        continue;
                    }
                    let r = R(x, cy, w, line_height);
                    let hot = time.is_some_and(|t| self.hit(r, Act::Jump(t), "Seek to line"));
                    let on = active == Some(i);
                    self.lyric(
                        r,
                        line,
                        if on { 19 } else { 16 },
                        if on {
                            p.accent_text
                        } else if hot || !synced {
                            p.text
                        } else {
                            p.soft
                        },
                    );
                }
                if !synced {
                    max = l.lines.len() as i32 * line_height + 8 - h
                }
                self.unclip();
                self.right(
                    R(header_end - 132, start + 22, 132, 34),
                    l.source,
                    12,
                    p.soft,
                );
            } else {
                self.text(
                    R(x, top, w, 37),
                    if a.words().is_some() {
                        "No lyrics available for this song."
                    } else {
                        "Finding lyrics…"
                    },
                    14,
                    p.soft,
                );
            }
        } else {
            let n = a.deck.queue.iter().count();
            let first = (a.scroll / 55).max(0) as usize;
            for i in first..n.min(first + (h / 55) as usize + 2) {
                if let Some(s) = a.deck.queue.at(i) {
                    self.track(
                        &mut a.art,
                        R(x - 7, top + i as i32 * 55 - a.scroll, w + 14, 55),
                        i,
                        s,
                        true,
                        i == a.deck.queue.cursor,
                    )
                }
            }
            let total = n as i32 * 55;
            if a.deck.radio.is_some() {
                self.text(
                    R(x, top + total - a.scroll, w, 34),
                    "Finding more songs…",
                    13,
                    p.soft,
                )
            }
            max = total + if a.deck.radio.is_some() { 40 } else { 0 } - h;
        }
        self.unclip();
        max
    }
    fn toggle(&self, r: R, on: bool) {
        let p = self.p;
        self.rounded(r, 8, if on { p.accent } else { mix(p.bg, p.text, 30) });
        self.rounded(
            R(r.0 + if on { r.2 - 13 } else { 3 }, r.1 + 3, 10, 10),
            5,
            if on { p.ink } else { p.text },
        )
    }
    fn settings(&mut self, a: &App, start: i32) -> i32 {
        let x = rail(self.w) + GUTTER;
        let w = (self.w - x - GUTTER).min(860);
        let p = self.p;
        let end = x + w;
        let mut y = start + 24 - a.scroll;
        self.label(R(x, y, w, 42), "Settings", 29, p.text);
        y += 60;
        self.label(R(x, y, w - 192, 34), "Default homepage", 15, p.text);
        for (offset, label, page) in [
            (176, "Home", Homepage::Home),
            (84, "Library", Homepage::Library),
        ] {
            self.action(
                R(end - offset, y, 84, 34),
                label,
                Act::SetHomepage(page),
                a.cfg.homepage == page,
            );
        }
        y += 56;
        self.fill(R(x, y, w, 1), p.line);
        y += 21;
        self.label(R(x, y, w, 28), "YouTube Music", 19, p.text);
        y += 37;
        if let Some(session) = &a.api.session {
            let info = &session.info;
            let status = if a.checking {
                "Checking Library access…"
            } else {
                match info.status {
                    Status::Verified => "Session verified",
                    Status::Expired => "Session expired",
                    Status::Unverified => "Session unverified",
                }
            };
            self.label(R(x, y, w - 252, 32), status, 15, p.text);
            if !a.checking {
                self.action(
                    R(end - 240, y, 132, 32),
                    "Check session",
                    Act::CheckSession,
                    false,
                );
            }
            self.action(R(end - 98, y, 98, 32), "Sign out", Act::SignOut, false);
            y += 36;
            self.text(
                R(x, y, w, 22),
                &format!(
                    "Imported {}    ·    Last verified {}    ·    UTC",
                    date(info.imported),
                    date(info.verified)
                ),
                13,
                p.soft,
            );
            y += 22;
            if let Some(expiry) = session.sign_in_expiry() {
                self.text(
                    R(x, y, w, 22),
                    &format!(
                        "Sign-in cookie expires {} UTC. YouTube may end the session earlier.",
                        date(Some(expiry))
                    ),
                    13,
                    p.soft,
                );
                y += 22;
            }
            y += 10;
        }
        for line in [
            "1. Sign in at music.youtube.com in a single private tab.",
            "2. In that tab, open www.youtube.com/robots.txt and export youtube.com cookies as cookies.txt.",
            "3. Close all private windows without signing out. Import the file below.",
            "Or paste just the Cookie header from DevTools. Windows encrypts your saved copy.",
        ] {
            self.text(R(x, y, w, 22), line, 13, p.soft);
            y += 22;
        }
        y += 12;
        self.action(R(x, y, 162, 34), "Import cookies.txt", Act::Cookies, true);
        self.action(
            R(x + 172, y, 170, 34),
            "Paste Cookie header",
            Act::Paste,
            false,
        );
        y += 60;
        self.fill(R(x, y, w, 1), p.line);
        y += 21;
        self.label(R(x, y, w, 28), "Playback", 19, p.text);
        y += 42;
        self.text(R(x, y, w - 190, 33), "Volume step", 14, p.text);
        self.action(R(end - 136, y, 34, 32), "−", Act::Step(-1), false);
        self.center(
            R(end - 102, y, 68, 32),
            &format!("{}%", a.cfg.volume_step),
            14,
            p.text,
        );
        self.action(R(end - 34, y, 34, 32), "+", Act::Step(1), false);
        y += 47;
        let hot = self.hit(R(x, y, w, 34), Act::Autoplay, "");
        self.text(
            R(x, y, w - 88, 34),
            "Continue with radio when the queue ends",
            14,
            if hot { p.accent_text } else { p.text },
        );
        self.toggle(R(end - 33, y + 9, 32, 16), a.cfg.autoplay);
        y += 51;
        self.fill(R(x, y, w, 1), p.line);
        y += 21;
        self.label(R(x, y, w, 28), "Updates", 19, p.text);
        y += 42;
        let build = crate::release::installed_build();
        let version = if build == 0 {
            format!("YTune  ·  v{} (local)", env!("CARGO_PKG_VERSION"))
        } else {
            format!("YTune  ·  Build {build}")
        };
        let (button, detail) = match &a.app_update {
            AppUpdate::Idle if crate::release::repository().is_none() => (
                "Check for updates",
                "Install a GitHub release to enable updates.".into(),
            ),
            AppUpdate::Idle => (
                "Check for updates",
                "Checks GitHub only when you click.".into(),
            ),
            AppUpdate::Checking => ("Checking…", "Looking for a newer build on GitHub.".into()),
            AppUpdate::Available(new) => (
                "Update & restart",
                format!("Build {} available. Restarting stops playback.", new.build),
            ),
            AppUpdate::Downloading => (
                "Downloading…",
                "YTune will restart after verification.".into(),
            ),
            AppUpdate::Restarting => ("Restarting…", "Installing the verified update.".into()),
        };
        self.label(R(x, y, w - 170, 23), &version, 14, p.text);
        self.text(R(x, y + 24, w - 170, 24), &detail, 12, p.soft);
        self.action(
            R(end - 154, y + 6, 154, 34),
            button,
            Act::UpdatePlayer,
            matches!(a.app_update, AppUpdate::Available(_)),
        );
        y += 62;
        self.label(R(x, y, w - 160, 23), "yt-dlp", 14, p.text);
        self.text(
            R(x, y + 24, w - 160, 24),
            &a.resolver_path
                .as_ref()
                .map(|d| d.display().to_string())
                .unwrap_or_else(|| "Install the stream resolver before playing music.".into()),
            12,
            p.soft,
        );
        self.action(
            R(end - 154, y + 6, 154, 34),
            if a.updating {
                "Updating…"
            } else if a.resolver_path.is_some() {
                "Update yt-dlp"
            } else {
                "Install yt-dlp"
            },
            Act::Update,
            false,
        );
        y += 72;
        self.fill(R(x, y, w, 1), p.line);
        y += 21;
        self.label(R(x, y, w - 150, 34), "Appearance", 19, p.text);
        self.action(R(end - 144, y, 144, 34), "Import theme", Act::Import, false);
        y += 48;
        self.label(R(x, y, w - 270, 23), "Window backdrop", 15, p.text);
        let hint = match a.cfg.backdrop {
            Backdrop::Solid => "Lowest GPU usage. Effects require Windows 11 22H2 or later.",
            Backdrop::Mica => "Tint the window with your desktop wallpaper.",
            Backdrop::Acrylic => "Blur windows behind YTune. Uses more GPU and battery.",
        };
        self.text(R(x, y + 23, w - 270, 22), hint, 13, p.soft);
        for (offset, label, mode) in [
            (256, "Solid", Backdrop::Solid),
            (168, "Mica", Backdrop::Mica),
            (80, "Acrylic", Backdrop::Acrylic),
        ] {
            self.action(
                R(end - offset, y + 6, 80, 34),
                label,
                Act::SetBackdrop(mode),
                a.cfg.backdrop == mode,
            );
        }
        y += 60;
        let default_theme = Theme::default();
        let default_accent = default_theme.colors().unwrap_or([0; 4])[3];
        for (index, name, color) in std::iter::once((
            None,
            default_theme.name.as_str(),
            default_accent,
        ))
        .chain(
            a.cfg
                .themes
                .iter()
                .enumerate()
                .map(|(i, t)| (Some(i), t.name.as_str(), t.colors().unwrap_or([0; 4])[3])),
        ) {
            let r = R(x, y, w, 42);
            let active = index.map(|_| name) == a.cfg.theme.as_deref();
            if self.hit(r, Act::Theme(index), "") {
                self.rounded(r, 4, p.hover)
            }
            self.rounded(R(x + 5, y + 13, 16, 16), 8, color);
            self.text(R(x + 36, y, w - 150, 42), name, 14, p.text);
            if active {
                self.icon(R(end - 100, y, 46, 42), 0xe73e, 15, p.accent_text)
            }
            if let Some(i) = index {
                self.button(
                    R(end - 35, y + 5, 33, 33),
                    0xe74d,
                    15,
                    Act::Delete(i),
                    "Remove theme",
                    false,
                )
            }
            y += 44;
        }
        y + 32 + a.scroll - (self.h - BAR)
    }
    fn menu(&mut self, (x, y, _, can_remove): &Menu) {
        use SongAction::*;
        let mut items = vec![
            (Next, "Play next"),
            (Append, "Add to queue"),
            (Radio, "Start radio"),
            (Add, "Add to playlist"),
        ];
        if *can_remove {
            items.push((Remove, "Remove from playlist"))
        }
        let height = items.len() as i32 * 34 + 12;
        let x = (*x - 192).max(5);
        let y = (*y + 8).min(self.h - height - 6);
        let p = self.p;
        self.hits.clear();
        self.hit(R(0, 0, self.w, self.h), Act::Dismiss, "");
        self.rounded(R(x - 1, y - 1, 207, height + 2), 7, p.line);
        self.rounded(R(x, y, 205, height), 7, p.popup);
        for (i, (cmd, label)) in items.iter().enumerate() {
            let r = R(x + 5, y + 6 + 34 * i as i32, 195, 34);
            if self.hit(r, Act::Song(*cmd), "") {
                self.rounded(r, 4, p.hover)
            }
            self.text(R(x + 15, r.1, 182, 34), label, 14, p.text);
        }
    }
    pub fn render(&mut self, a: &mut App, menu: Option<&Menu>, tip: bool) {
        let (w, h, p) = (self.w, self.h, self.p);
        self.background(
            R(rail(w), 0, w - rail(w), h - BAR),
            p.bg,
            p.background_opacity,
        );
        self.chrome(a);
        let mut top = TOP;
        if a.expired() {
            let x = rail(w);
            self.fill(R(x, top, w - x, 46), mix(p.bg, p.accent, 12));
            self.label(
                R(x + GUTTER, top, w - x - 222, 46),
                "Session expired. Sign in again to restore account access.",
                14,
                p.text,
            );
            self.action(
                R(w - GUTTER - 150, top + 7, 150, 32),
                "Import cookies.txt",
                Act::Cookies,
                true,
            );
            top += 46;
        }
        let r = R(rail(w), top, w - rail(w), h - top - BAR);
        self.clip(r);
        self.bounds = Some(r);
        self.max_scroll = match a.history.current {
            View::Playing | View::Lyrics => self.playing(a, top),
            View::Settings => self.settings(a, top),
            _ => self.browse(a, top),
        }
        .max(0);
        self.unclip();
        self.bounds = None;
        if self.max_scroll > 0 {
            let height = (r.3 * r.3 / (self.max_scroll + r.3)).max(36);
            let offset = ((r.3 - height) as i64 * a.scroll as i64 / self.max_scroll as i64) as i32;
            let over = self.hit(R(w - 13, top, 13, r.3), Act::Scroll, "");
            self.rounded(
                R(w - 8, top + offset, 5, height),
                2,
                mix(p.bg, p.text, if over { 54 } else { 25 }),
            )
        }
        self.player(a);
        if let Some((_, msg)) = &a.notice {
            let width = (msg.chars().count() as i32 * 7 + 40).clamp(120, w - 90);
            let r = R((w - width) / 2, h - BAR - 53, width, 38);
            self.rounded(r, 5, p.text);
            self.center(r.inset(5), msg, 13, p.bg)
        }
        if let Some(menu) = menu {
            self.menu(menu)
        } else if tip
            && let Some(hit) = self.hits.iter().rev().find(|t| t.r.has(self.mouse))
            && !hit.tip.is_empty()
        {
            let width = hit.tip.len() as i32 * 7 + 22;
            let r = R(
                (self.mouse.0 - width / 2).clamp(5, w - width - 5),
                (hit.r.1 - 35).max(0),
                width,
                28,
            );
            self.rounded(r, 3, p.text);
            self.center(r, hit.tip, 12, p.bg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::Session,
        config::{Homepage, Settings},
    };
    use std::{ptr::null_mut, sync::Arc};
    use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC};

    #[test]
    fn expired_banner_keeps_import_visible_while_scrolling() {
        assert_eq!(date(Some(0)), "1970-01-01");
        assert_eq!(date(Some(u64::MAX)), "Unknown");
        let dir = std::env::temp_dir().join(format!("ytune-banner-{}", fastrand::u64(..)));
        let cfg = Settings {
            homepage: Homepage::Library,
            ..Settings::default()
        };
        let mut app = App::new(dir, cfg, Arc::new(|_| {}));
        app.visit(View::Settings);
        let mut session = Session::parse("SAPISID=fixture").unwrap();
        session.info.status = Status::Expired;
        app.api.session = Some(Arc::new(session));
        let buffer = unsafe {
            let dc = GetDC(null_mut());
            let b = Buffer::new(dc, 816, 568, 96, false);
            ReleaseDC(null_mut(), dc);
            b
        };
        let mut frame = Frame {
            b: &buffer,
            p: Palette::new(&app.cfg),
            w: 816,
            h: 568,
            mouse: (0, 0),
            hits: vec![],
            max_scroll: 0,
            bounds: None,
            maximized: false,
            editing: false,
            seek_preview: None,
            lyric_offset: 0,
        };
        frame.render(&mut app, None, false);
        assert!(frame.hits.iter().any(|h| h.act == Act::CheckSession));
        app.scroll = frame.max_scroll;
        frame.hits.clear();
        frame.render(&mut app, None, false);
        assert!(
            frame
                .hits
                .iter()
                .any(|h| h.act == Act::Cookies && h.r.1 < TOP + 46)
        );
        Arc::make_mut(app.api.session.as_mut().unwrap()).info.status = Status::Verified;
        frame.hits.clear();
        frame.render(&mut app, None, false);
        assert!(
            !frame
                .hits
                .iter()
                .any(|h| h.act == Act::Cookies && h.r.1 < TOP + 46)
        );
    }
}
