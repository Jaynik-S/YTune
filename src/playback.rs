use crate::{
    app::{App, Event, work},
    audio::{self, Player},
    config::Repeat,
    model::{Item, Queue, View},
    resolver::{self, Cache, Cancel, Stream},
};
use anyhow::{Context, Result, bail};
use std::{sync::Arc, time::Instant};

pub enum PlayerEvent {
    Audio(u64, audio::Event),
    Resolved(u64, Result<Stream>),
    Radio(u64, Result<Vec<Item>>),
}
struct Flight {
    id: String,
    key: u64,
    cancel: Arc<Cancel>,
}
impl Drop for Flight {
    fn drop(&mut self) {
        self.cancel.signal()
    }
}

#[derive(Default)]
pub struct Deck {
    pub queue: Queue,
    pub player: Option<Player>,
    pub quality: Option<String>,
    pub playing: bool,
    pub loading: bool,
    pub radio: Option<u64>,
    pub waiting: bool,
    flight: Option<Flight>,
    cache: Cache,
    generation: u64,
    retry: bool,
    opened: bool,
    last_radio: Option<String>,
    pending_seek: Option<u64>,
}
impl Deck {
    #[cfg(test)]
    pub(crate) fn prime(&mut self, id: &str, url: String) {
        self.cache.insert(id.into(), Stream::fixture(url));
    }
    pub fn position(&self) -> u64 {
        self.pending_seek
            .unwrap_or_else(|| self.player.as_ref().map_or(0, Player::position))
    }
    pub fn duration(&self) -> u64 {
        self.player
            .as_ref()
            .map(Player::duration)
            .filter(|&d| d > 0)
            .unwrap_or_else(|| self.queue.current().map_or(0, |i| i.seconds as u64 * 1000))
    }
    fn clear_player(&mut self) {
        self.generation = fastrand::u64(..);
        self.player = None;
        self.quality = None;
        self.opened = false;
        self.pending_seek = None;
        self.waiting = false;
        self.loading = false;
        self.playing = false;
    }
    pub fn stop(&mut self) {
        self.clear_player();
        self.flight = None;
        self.radio = None;
    }
}

impl App {
    pub fn start(&mut self, tracks: Vec<Item>, at: usize) -> Result<()> {
        if tracks.is_empty() {
            return Ok(());
        }
        self.deck.radio = None;
        self.deck.last_radio = None;
        self.deck.queue.start(tracks, at, self.cfg.shuffle);
        self.select(self.deck.queue.cursor)
    }
    pub fn select(&mut self, index: usize) -> Result<()> {
        let Some(song) = self.deck.queue.at(index) else {
            return Ok(());
        };
        let id = song.id.clone();
        self.deck.queue.cursor = index;
        self.deck.clear_player();
        self.deck.retry = false;
        self.deck.playing = true;
        self.deck.loading = true;
        if self.history.current == View::Playing {
            self.scroll = index.saturating_sub(1) as i32 * 55
        }
        self.want_lyrics();
        let result = if let Some(stream) = self.deck.cache.get(&id) {
            self.open_stream(stream)
        } else {
            self.resolve(&id, false)
        };
        if result.is_err() {
            self.deck.stop()
        }
        result
    }
    fn resolve(&mut self, id: &str, aac: bool) -> Result<()> {
        if self.deck.flight.as_ref().is_some_and(|f| f.id == id) && !aac {
            return Ok(());
        }
        let key = fastrand::u64(..);
        let cancel = Arc::new(Cancel::new()?);
        self.deck.flight = Some(Flight {
            key,
            id: id.into(),
            cancel: cancel.clone(),
        });
        let (dir, session, id) = (self.dir.clone(), self.api.session.clone(), id.to_string());
        work(self.send.clone(), move || {
            Event::Player(PlayerEvent::Resolved(
                key,
                resolver::resolve(&dir, &id, session.as_deref(), aac, &cancel),
            ))
        });
        Ok(())
    }
    fn open_stream(&mut self, stream: Stream) -> Result<()> {
        let Some(song) = self.deck.queue.current() else {
            return Ok(());
        };
        let gen_id = self.deck.generation;
        let wake = self.send.clone();
        match Player::open(&stream.url, song, self.cfg.volume, move |e| {
            wake(Event::Player(PlayerEvent::Audio(gen_id, e)))
        }) {
            Ok(player) => {
                self.deck.player = Some(player);
                self.deck.quality = Some(stream.quality);
                Ok(())
            }
            Err(_) => self.recover(),
        }
    }
    fn recover(&mut self) -> Result<()> {
        let Some(id) = self.deck.queue.current().map(|s| s.id.clone()) else {
            return Ok(());
        };
        let position = self.deck.position();
        self.deck.cache.forget(&id);
        self.deck.stop();
        if self.deck.retry {
            bail!("Windows could not play this stream. Try updating yt-dlp in Settings.")
        }
        self.deck.retry = true;
        self.deck.loading = true;
        self.deck.playing = true;
        self.deck.pending_seek = Some(position);
        self.resolve(&id, true)
    }
    pub fn prefetch(&mut self) {
        if !self.deck.opened || !self.deck.playing {
            return;
        }
        if self.deck.queue.left() == 0 && self.cfg.autoplay && self.cfg.repeat == Repeat::Off {
            self.request_radio(false)
        }
        if let Some(i) = self.deck.queue.next(self.cfg.repeat, false)
            && let Some(id) = self.deck.queue.at(i).map(|t| t.id.clone())
            && self.deck.cache.get(&id).is_none()
        {
            let _ = self.resolve(&id, false);
        }
    }
    pub fn request_radio(&mut self, explicit: bool) {
        let Some(song) = self.deck.queue.current() else {
            return;
        };
        if self.deck.radio.is_some()
            || (!explicit && self.deck.last_radio.as_ref() == Some(&song.id))
        {
            return;
        }
        let id = song.id.clone();
        self.deck.last_radio = Some(id.clone());
        let key = fastrand::u64(..);
        self.deck.radio = Some(key);
        let api = self.api.clone();
        work(self.send.clone(), move || {
            Event::Player(PlayerEvent::Radio(key, api.radio(&id)))
        })
    }
    pub fn toggle(&mut self) -> Result<()> {
        if self.deck.loading && !self.deck.opened {
            self.deck.stop();
            return Ok(());
        }
        if let Some(p) = &self.deck.player {
            if self.deck.playing {
                p.pause()?
            } else {
                p.play()?
            }
            self.deck.playing = !self.deck.playing;
            self.prefetch();
        } else if self.deck.queue.current().is_some() {
            self.select(self.deck.queue.cursor)?
        } else if let Some(i) = {
            let mut rows = self.page.items();
            rows.position(|i| i.song())
        } {
            self.click(i)?
        } else {
            self.visit(View::Search(String::new(), None))
        }
        Ok(())
    }
    pub fn advance(&mut self, ended: bool) -> Result<()> {
        if let Some(i) = self.deck.queue.next(self.cfg.repeat, ended) {
            if ended
                && self.cfg.repeat == Repeat::One
                && let Some(p) = &self.deck.player
            {
                p.seek(0)?;
                p.play()?;
                self.deck.playing = true;
                return Ok(());
            }
            return self.select(i);
        }
        if self.cfg.autoplay && self.deck.queue.current().is_some() {
            self.request_radio(!ended);
            if self.deck.radio.is_some() {
                self.deck.clear_player();
                self.deck.waiting = true;
                self.deck.loading = true;
                self.deck.playing = true;
                return Ok(());
            }
        }
        self.deck.stop();
        Ok(())
    }
    pub fn previous(&mut self) -> Result<()> {
        if self.deck.position() > 3000 {
            self.seek(0)
        } else {
            self.select(self.deck.queue.previous(self.cfg.repeat))
        }
    }
    pub fn seek(&mut self, ms: u64) -> Result<()> {
        if let Some(p) = &self.deck.player
            && self.deck.opened
        {
            p.seek(ms)?
        } else if self.deck.queue.current().is_some() {
            if !self.deck.loading {
                self.select(self.deck.queue.cursor)?
            }
            self.deck.pending_seek = Some(ms)
        }
        Ok(())
    }
    pub fn volume(&mut self, n: i32) -> Result<()> {
        self.cfg.volume = n.clamp(0, 100) as u8;
        self.volume_hud = Some(Instant::now());
        if let Some(p) = &self.deck.player {
            p.volume(self.cfg.volume)?
        }
        Ok(())
    }
    pub fn player_event(&mut self, e: PlayerEvent) -> Result<()> {
        match e {
            PlayerEvent::Resolved(key, res)
                if self.deck.flight.as_ref().is_some_and(|f| f.key == key) =>
            {
                let Some(job) = self.deck.flight.take() else {
                    return Ok(());
                };
                let wanted =
                    self.deck.loading && self.deck.queue.current().is_some_and(|s| s.id == job.id);
                match res {
                    Ok(stream) => {
                        self.deck.cache.insert(job.id.clone(), stream.clone());
                        if wanted {
                            self.open_stream(stream)?
                        }
                    }
                    Err(e) if wanted => {
                        self.deck.stop();
                        return Err(e);
                    }
                    Err(_) => (),
                }
            }
            PlayerEvent::Radio(key, result) if self.deck.radio == Some(key) => {
                self.deck.radio = None;
                let waiting = self.deck.waiting;
                match result {
                    Ok(songs) => self.deck.queue.extend_radio(songs),
                    Err(e) => {
                        if waiting {
                            self.deck.stop()
                        }
                        return Err(e);
                    }
                }
                if self.deck.queue.left() == 0 {
                    if waiting {
                        self.deck.stop()
                    }
                    self.notify("Radio has no more songs for this queue.");
                } else if waiting {
                    self.select(self.deck.queue.cursor + 1)?
                } else {
                    self.prefetch()
                }
            }
            PlayerEvent::Audio(key, e) if key == self.deck.generation => {
                use audio::Event::*;
                match e {
                    Opened => {
                        self.deck.opened = true;
                        self.deck.loading = false;
                        if let Some(ms) = self.deck.pending_seek.take()
                            && ms > 0
                        {
                            self.seek(ms)?
                        }
                        self.prefetch();
                    }
                    State => {
                        if let Some(p) = &self.deck.player {
                            p.update_status()
                        }
                    }
                    Ended => self.advance(true)?,
                    Failed => self
                        .recover()
                        .context("Stream playback failed. Refresh yt-dlp or your sign-in.")?,
                    Play if !self.deck.playing => self.toggle()?,
                    Pause if self.deck.playing => self.toggle()?,
                    Next => self.advance(false)?,
                    Previous => self.previous()?,
                    Stop => self.deck.stop(),
                    _ => (),
                }
            }
            _ => (),
        }
        Ok(())
    }
}
