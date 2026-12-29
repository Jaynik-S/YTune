use crate::config::{Homepage, Repeat};
use std::collections::HashSet;

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy, Hash)]
pub enum Kind {
    #[default]
    Song,
    Album,
    Artist,
    Playlist,
    Collection,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub subtitle: String,
    pub album: String,
    pub art: String,
    pub seconds: u32,
    pub params: String,
    pub set_id: Option<String>,
}
impl Item {
    pub fn song(&self) -> bool {
        self.kind == Kind::Song
    }
}

#[derive(Debug, Default, Clone)]
pub struct Shelf {
    pub title: String,
    pub items: Vec<Item>,
}
#[derive(Debug, Default, Clone)]
pub struct Page {
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
}
impl Page {
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.shelves.iter().flat_map(|s| &s.items)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum View {
    #[default]
    Home,
    Explore,
    Library(Kind),
    Search(String, Option<Kind>),
    Detail(Item),
    Settings,
    Playing,
    Lyrics,
}
impl View {
    pub fn remote(&self) -> bool {
        matches!(
            self,
            Self::Home | Self::Explore | Self::Library(_) | Self::Detail(_)
        ) || matches!(self,Self::Search(q,_) if !q.is_empty())
    }
}
#[derive(Default)]
pub struct History {
    pub current: View,
    back: Vec<View>,
    forward: Vec<View>,
}
impl History {
    pub fn new(homepage: Homepage) -> Self {
        let current = match homepage {
            Homepage::Home => View::Home,
            Homepage::Library => View::Library(Kind::Playlist),
        };
        Self {
            current,
            ..Self::default()
        }
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
    pub fn visit(&mut self, v: View) {
        if self.current == v {
            return;
        }
        if self.back.len() >= 64 {
            self.back.remove(0);
        }
        self.back.push(std::mem::replace(&mut self.current, v));
        self.forward.clear();
    }
    pub fn go(&mut self, forward: bool) -> bool {
        let (from, to) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        if let Some(v) = from.pop() {
            to.push(std::mem::replace(&mut self.current, v));
            true
        } else {
            false
        }
    }
}

#[derive(Default)]
pub struct Queue {
    tracks: Vec<Item>,
    order: Vec<usize>,
    pub cursor: usize,
}
impl Queue {
    pub fn start(&mut self, tracks: Vec<Item>, at: usize, shuffle: bool) {
        self.tracks = tracks;
        self.order = (0..self.tracks.len()).collect();
        self.cursor = at.min(self.order.len().saturating_sub(1));
        if shuffle {
            self.shuffle(true)
        }
    }
    pub fn shuffle(&mut self, on: bool) {
        if let Some(&index) = self.order.get(self.cursor) {
            if on {
                self.order.swap(0, self.cursor);
                self.cursor = 0;
                fastrand::shuffle(&mut self.order[1..]);
            } else {
                self.order.sort_unstable();
                self.cursor = index;
            }
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = &Item> {
        self.order.iter().map(|i| &self.tracks[*i])
    }
    pub fn at(&self, index: usize) -> Option<&Item> {
        self.order.get(index).map(|&i| &self.tracks[i])
    }
    pub fn current(&self) -> Option<&Item> {
        self.at(self.cursor)
    }
    pub fn left(&self) -> usize {
        self.order.len().saturating_sub(self.cursor + 1)
    }
    pub fn upcoming(&self, step: usize, repeat: Repeat) -> Option<&Item> {
        let index = self.cursor + step;
        if repeat == Repeat::All && !self.order.is_empty() {
            self.at(index % self.order.len())
        } else {
            self.at(index)
        }
    }
    pub fn next(&self, repeat: Repeat, ended: bool) -> Option<usize> {
        if self.order.is_empty() {
            return None;
        }
        match repeat {
            Repeat::One if ended => Some(self.cursor),
            _ if self.left() > 0 => Some(self.cursor + 1),
            Repeat::All => Some(0),
            _ => None,
        }
    }
    pub fn previous(&self, repeat: Repeat) -> usize {
        if self.cursor == 0 && repeat == Repeat::All {
            self.order.len().saturating_sub(1)
        } else {
            self.cursor.saturating_sub(1)
        }
    }
    pub fn add(&mut self, song: Item, next: bool) {
        if !song.song() {
            return;
        }
        let i = self.tracks.len();
        self.tracks.push(song);
        if next && i > 0 {
            self.order.insert(self.cursor + 1, i)
        } else {
            self.order.push(i)
        }
    }
    pub fn extend_radio(&mut self, songs: Vec<Item>) {
        let mut known: HashSet<_> = self.iter().map(|t| t.id.clone()).collect();
        for song in songs {
            if known.insert(song.id.clone()) {
                self.add(song, false)
            }
        }
    }
    pub fn remove(&mut self, at: usize) {
        if at == self.cursor || at >= self.order.len() {
            return;
        }
        let idx = self.order.remove(at);
        self.tracks.remove(idx);
        for i in &mut self.order {
            if *i > idx {
                *i -= 1
            }
        }
        if at < self.cursor {
            self.cursor -= 1
        }
    }
}

pub fn clock(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn track(id: &str) -> Item {
        Item {
            id: id.into(),
            ..Item::default()
        }
    }
    #[test]
    fn navigate_and_branch() {
        let mut h = History::default();
        h.visit(View::Explore);
        h.visit(View::Playing);
        assert!(h.go(false));
        assert_eq!(h.current, View::Explore);
        assert!(h.go(true));
        assert_eq!(h.current, View::Playing);
        h.go(false);
        h.visit(View::Settings);
        assert!(!h.go(true));
        assert!(h.go(false));
        assert!(h.go(false));
        assert!(!h.go(false));
    }
    #[test]
    fn order_and_end_behavior() {
        let mut q = Queue::default();
        assert_eq!(q.next(Repeat::All, true), None);
        q.start(vec![track("a"), track("b"), track("c")], 1, true);
        assert_eq!(q.current().unwrap().id, "b");
        q.shuffle(false);
        assert_eq!(q.cursor, 1);
        assert_eq!(q.next(Repeat::One, true), Some(1));
        assert_eq!(q.next(Repeat::One, false), Some(2));
        q.cursor = 2;
        assert_eq!(q.next(Repeat::Off, true), None);
        assert_eq!(q.next(Repeat::All, true), Some(0));
        q.extend_radio(vec![track("a"), track("d"), track("d")]);
        q.remove(0);
        q.add(track("e"), true);
        assert_eq!(q.current().unwrap().id, "c");
        assert_eq!(
            q.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["b", "c", "e", "d"]
        );
    }
}
