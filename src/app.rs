//! UI-thread state. Only owned values cross worker boundaries. Results carry
//! generation numbers so navigation, skips and account changes invalidate old work.
use crate::{
    api::Api,
    art::{Art, Loaded},
    auth::{Session, Status, now},
    config::{Repeat, Settings},
    lyrics::Lyrics,
    model::*,
    playback::{Deck, PlayerEvent},
    release, resolver, update,
};
use anyhow::{Context, Result};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Arc,
    thread,
    time::Instant,
};

pub type SendEvent = Arc<dyn Fn(Event) + Send + Sync>;
pub enum Event {
    Page(u64, bool, Result<Page>),
    Art(Loaded),
    Player(PlayerEvent),
    Words(u64, String, Result<Lyrics>),
    Edited(u64, bool, Result<()>),
    Updated(Result<()>),
    PearChecked(Result<Option<release::Release>>),
    PearStaged(Result<update::Staged>),
    Import(u64, bool, Result<Option<Vec<u8>>>),
    Session {
        epoch: u64,
        started: Instant,
        status: Status,
        manual: bool,
    },
}
pub fn work(send: SendEvent, f: impl FnOnce() -> Event + Send + 'static) {
    thread::spawn(move || send(f()));
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SongAction {
    Next,
    Append,
    Radio,
    Add,
    Remove,
}

pub struct PlaylistPick {
    pub song: Item,
    previous_scroll: Option<i32>,
}

#[derive(Default)]
pub enum PearUpdate {
    #[default]
    Idle,
    Checking,
    Available(Box<release::Release>),
    Downloading,
    Restarting,
}

pub struct App {
    pub dir: PathBuf,
    pub cfg: Settings,
    pub api: Api,
    pub send: SendEvent,
    pub art: Art,
    pub history: History,
    pub page: Page,
    pub loading: bool,
    pub error: Option<String>,
    pub scroll: i32,
    pub panel_collapsed: bool,
    pub carousel: HashMap<usize, usize>,
    pub notice: Option<(Instant, String)>,
    pub volume_hud: Option<Instant>,
    pub add_song: Option<PlaylistPick>,
    pub updating: bool,
    pub pear_update: PearUpdate,
    pub importing: bool,
    pub checking: bool,
    last_observation: Option<Instant>,
    pub resolver_path: Option<PathBuf>,
    pub deck: Deck,
    pub lyrics: VecDeque<(String, Option<Lyrics>)>,
    pub fetching: Option<String>,
    pub epoch: u64,
    request: u64,
    cached: VecDeque<(Instant, View, Page)>,
}

impl App {
    pub fn new(dir: PathBuf, cfg: Settings, send: SendEvent) -> Self {
        let wake = send.clone();
        let art = Art::new(dir.clone(), move |a| wake(Event::Art(a)));
        let session = Session::load(&dir);
        let mut app = Self {
            resolver_path: resolver::locate(&dir),
            history: History::new(cfg.homepage),
            cfg,
            dir,
            api: Api::new(None),
            send,
            art,
            page: Page::default(),
            loading: false,
            error: None,
            scroll: 0,
            panel_collapsed: false,
            carousel: HashMap::new(),
            notice: None,
            volume_hud: None,
            add_song: None,
            updating: false,
            pear_update: PearUpdate::Idle,
            importing: false,
            checking: false,
            last_observation: None,
            deck: Deck::default(),
            lyrics: VecDeque::new(),
            fetching: None,
            epoch: 0,
            request: 0,
            cached: VecDeque::new(),
        };
        match session {
            Ok(Some(s)) => app.attach_session(s),
            Ok(None) => (),
            Err(_) => app.notify("Session could not be opened. Import cookies again."),
        }
        app.open_view();
        app
    }
    pub fn save(&mut self) {
        if self.cfg.save(&self.dir).is_err() {
            self.notify("Could not save settings.")
        }
    }
    pub fn notify(&mut self, msg: impl Into<String>) {
        self.notice = Some((Instant::now(), msg.into()))
    }
    pub fn has_session(&self) -> bool {
        self.api.session.is_some()
    }
    pub fn expired(&self) -> bool {
        self.api
            .session
            .as_ref()
            .is_some_and(|s| s.info.status == Status::Expired)
    }
    fn attach_session(&mut self, session: Session) {
        let (send, epoch) = (self.send.clone(), self.epoch);
        self.api.session = Some(Arc::new(session));
        self.api.on_status = Some(Arc::new(move |started, status| {
            send(Event::Session {
                epoch,
                started,
                status,
                manual: false,
            });
        }));
    }
    pub fn check_session(&mut self) {
        if self.checking || !self.has_session() {
            return;
        }
        self.checking = true;
        let (api, epoch, started) = (self.api.clone(), self.epoch, Instant::now());
        work(self.send.clone(), move || Event::Session {
            epoch,
            started,
            status: api.check_session(),
            manual: true,
        });
    }
    fn observe(&mut self, started: Instant, status: Status, manual: bool) -> Result<()> {
        if manual {
            self.checking = false;
        }
        if self.last_observation.is_some_and(|last| started < last) {
            return Ok(());
        }
        let Some(session) = &mut self.api.session else {
            return Ok(());
        };
        if status == Status::Unverified && session.info.status == Status::Expired {
            self.notify("Check inconclusive. Your saved cookies were kept.");
            return Ok(());
        }
        self.last_observation = Some(started);
        let time = now();
        let changed = session.info.status != status;
        // The UI shows UTC dates. Avoid rewriting DPAPI storage on each request.
        let update_date = status == Status::Verified
            && session
                .info
                .verified
                .is_none_or(|t| t / 86400 != time / 86400);
        if changed || update_date {
            let session = Arc::make_mut(session);
            session.info.status = status;
            if status == Status::Verified {
                session.info.verified = Some(time);
            }
            session
                .save(&self.dir)
                .context("Could not save session status.")?;
            if changed {
                self.cached.clear();
            }
        }
        if manual {
            self.notify(match status {
                Status::Verified => "YouTube Music session verified.",
                Status::Expired => "YouTube signed you out. Import fresh cookies.",
                Status::Unverified => "Could not verify access. Cookies kept. Try again later.",
            });
        }
        Ok(())
    }
    pub fn sign_in(&mut self, data: Option<&str>) -> Result<()> {
        let session = if let Some(raw) = data {
            let s = Session::parse(raw)?;
            s.save(&self.dir)?;
            Some(s)
        } else {
            Session::clear(&self.dir)?;
            None
        };
        self.epoch += 1;
        self.api = Api::new(None);
        self.checking = false;
        self.last_observation = None;
        self.deck = Deck::default();
        self.fetching = None;
        self.lyrics.clear();
        self.history = History::new(self.cfg.homepage);
        self.cached.clear();
        self.add_song = None;
        if let Some(session) = session {
            self.attach_session(session);
            self.visit(View::Settings);
            self.check_session();
            self.notify("Cookies saved. Checking Library access…");
        } else {
            self.open_view();
            self.notify("Signed out");
        }
        Ok(())
    }
    pub fn visit(&mut self, v: View) {
        self.add_song = None;
        if self.history.current == v {
            if self.panel_collapsed {
                self.toggle_panel();
            } else {
                self.scroll = 0;
            }
            return;
        }
        self.history.visit(v);
        self.open_view();
    }
    pub fn history(&mut self, forward: bool) {
        if let Some(scroll) = self.add_song.take().and_then(|p| p.previous_scroll)
            && !forward
        {
            self.scroll = scroll;
            return;
        }
        if self.history.go(forward) {
            self.open_view()
        }
    }
    fn open_view(&mut self) {
        self.panel_collapsed = false;
        self.request += 1;
        self.scroll = 0;
        self.carousel.clear();
        self.page = Page::default();
        self.error = None;
        self.loading = false;
        let v = &self.history.current;
        if v.remote() {
            if matches!(v, View::Library(_)) && !self.has_session() {
                return;
            }
            if let Some((_, _, p)) = self
                .cached
                .iter()
                .find(|(t, k, _)| k == v && t.elapsed().as_secs() < 180)
            {
                self.page = p.clone();
            } else {
                self.load(false)
            }
        } else if matches!(v, View::Playing) {
            self.scroll = self.deck.queue.cursor.saturating_sub(1) as i32 * 55;
        }
        self.want_lyrics();
    }
    pub fn load(&mut self, more: bool) {
        if self.loading {
            return;
        }
        self.request += 1;
        let n = self.request;
        let view = self.history.current.clone();
        if !view.remote() {
            return;
        }
        let token = if more {
            self.page.continuation.clone()
        } else {
            self.page = Page::default();
            self.scroll = 0;
            self.carousel.clear();
            None
        };
        self.loading = true;
        self.error = None;
        let api = self.api.clone();
        work(self.send.clone(), move || {
            Event::Page(n, more, api.browse(&view, token.as_deref()))
        });
    }
    pub fn row(&self, index: usize) -> Option<&Item> {
        self.page.items().nth(index)
    }
    pub fn click(&mut self, index: usize) -> Result<()> {
        let Some(item) = self.row(index).cloned() else {
            return Ok(());
        };
        if let Some(picker) = &self.add_song {
            if item.kind == Kind::Playlist {
                self.edit(&item.id, &picker.song, None);
                self.history(false);
            }
        } else if item.song() {
            let at = self.page.items().take(index).filter(|i| i.song()).count();
            let tracks = self.page.items().filter(|i| i.song()).cloned().collect();
            self.start(tracks, at)?;
        } else {
            self.visit(View::Detail(item))
        }
        Ok(())
    }
    fn edit(&self, playlist: &str, song: &Item, set_id: Option<String>) {
        let (api, epoch, pl, id) = (
            self.api.clone(),
            self.epoch,
            playlist.to_owned(),
            song.id.clone(),
        );
        work(self.send.clone(), move || {
            Event::Edited(
                epoch,
                set_id.is_some(),
                api.edit(&pl, &id, set_id.as_deref()),
            )
        });
    }
    pub fn song_action(&mut self, song: Item, action: SongAction) -> Result<()> {
        use SongAction::*;
        match action {
            Next | Append => {
                if self.deck.queue.current().is_none() {
                    self.start(vec![song], 0)?
                } else {
                    self.deck.queue.add(song, action == Next);
                    self.prefetch();
                    self.notify("Added to queue")
                }
            }
            Radio => {
                self.start(vec![song], 0)?;
                self.request_radio(true);
            }
            _ if !self.has_session() => {
                self.visit(View::Settings);
                self.notify("Import cookies to use your account.")
            }
            Add => {
                // Opening the picker from Playlists reuses the page, so Cancel
                // should dismiss it in place without consuming a history entry.
                let playlists = View::Library(Kind::Playlist);
                let previous_scroll = if let Some(picker) = &self.add_song {
                    picker.previous_scroll
                } else if self.history.current == playlists {
                    Some(self.scroll)
                } else {
                    self.visit(playlists);
                    None
                };
                self.scroll = 0;
                self.add_song = Some(PlaylistPick {
                    song,
                    previous_scroll,
                });
            }
            Remove => {
                let View::Detail(pl) = &self.history.current else {
                    return Ok(());
                };
                let pl = pl.id.clone();
                let set = song
                    .set_id
                    .clone()
                    .context("No playlist entry ID for this track.")?;
                self.edit(&pl, &song, Some(set));
            }
        }
        Ok(())
    }
    pub fn words(&self) -> Option<&Option<Lyrics>> {
        let id = &self.deck.queue.current()?.id;
        self.lyrics
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, v)| v)
    }
    pub fn toggle_panel(&mut self) {
        self.panel_collapsed = !self.panel_collapsed;
        self.want_lyrics();
    }
    pub fn lyrics_visible(&self) -> bool {
        self.history.current == View::Lyrics && !self.panel_collapsed
    }
    pub fn want_lyrics(&mut self) {
        if !self.lyrics_visible() || self.words().is_some() {
            return;
        }
        let Some(mut song) = self.deck.queue.current().cloned() else {
            return;
        };
        if self.fetching.as_ref() == Some(&song.id) {
            return;
        }
        if song.seconds == 0 {
            song.seconds = (self.deck.duration() / 1000) as u32
        }
        self.fetching = Some(song.id.clone());
        let (api, epoch) = (self.api.clone(), self.epoch);
        work(self.send.clone(), move || {
            let l = api.lyrics(&song);
            Event::Words(epoch, song.id, l)
        })
    }
    pub fn update(&mut self) {
        if self.updating
            || matches!(
                self.pear_update,
                PearUpdate::Downloading | PearUpdate::Restarting
            )
        {
            return;
        }
        self.updating = true;
        let dir = self.dir.clone();
        work(self.send.clone(), move || {
            Event::Updated(resolver::update(&dir))
        })
    }
    pub fn update_player(&mut self) {
        match std::mem::take(&mut self.pear_update) {
            PearUpdate::Idle => {
                self.pear_update = PearUpdate::Checking;
                work(self.send.clone(), || Event::PearChecked(release::check()));
            }
            available @ PearUpdate::Available(_) if self.updating || self.importing => {
                self.pear_update = available;
                self.notify("Finish the current update or import first.");
            }
            PearUpdate::Available(release) => {
                self.pear_update = PearUpdate::Downloading;
                work(self.send.clone(), move || {
                    Event::PearStaged(update::stage(*release))
                });
            }
            busy => self.pear_update = busy,
        }
    }
    pub fn repeat(&mut self) {
        self.cfg.repeat = match self.cfg.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
        self.save();
        self.prefetch()
    }
    pub fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Art(loaded) => self.art.received(loaded),
            Event::Session {
                epoch,
                started,
                status,
                manual,
            } if epoch == self.epoch => {
                self.observe(started, status, manual)?;
            }
            Event::Player(p) => self.player_event(p)?,
            Event::Page(n, more, result) if n == self.request => {
                self.loading = false;
                match result {
                    Err(e) => self.error = Some(e.to_string()),
                    Ok(mut page) => {
                        if !more {
                            self.page = page
                        } else {
                            if self.page.continuation == page.continuation {
                                page.continuation = None
                            }
                            self.page.continuation = page.continuation;
                            self.page.shelves.append(&mut page.shelves);
                        }
                        let key = self.history.current.clone();
                        self.cached.retain(|(_, v, _)| *v != key);
                        if self.page.items().count() < 500 {
                            self.cached
                                .push_front((Instant::now(), key, self.page.clone()));
                            self.cached.truncate(6)
                        }
                    }
                }
            }
            Event::Words(epoch, id, res) if epoch == self.epoch => {
                if self.fetching.as_ref() == Some(&id) {
                    self.fetching = None
                }
                self.lyrics.retain(|(k, _)| *k != id);
                self.lyrics.push_front((id, res.ok()));
                self.lyrics.truncate(40);
            }
            Event::Edited(epoch, removed, res) if epoch == self.epoch => {
                res?;
                self.cached.clear();
                self.notify(if removed {
                    "Removed from playlist"
                } else {
                    "Added to playlist"
                });
                if matches!(self.history.current, View::Detail(_) | View::Library(_)) {
                    self.load(false)
                }
            }
            Event::Import(epoch, theme, result) => {
                self.importing = false;
                if epoch == self.epoch
                    && let Some(data) = result?
                {
                    if theme {
                        self.cfg.import(&data)?;
                        self.save();
                    } else {
                        let header =
                            std::str::from_utf8(&data).context("Use a UTF-8 cookies.txt file.")?;
                        self.sign_in(Some(header))?;
                    }
                }
            }
            Event::PearChecked(result) => {
                self.pear_update = PearUpdate::Idle;
                if let Some(release) = result? {
                    self.pear_update = PearUpdate::Available(Box::new(release));
                    self.notify("A PearLite update is available in Settings.");
                } else {
                    self.notify("PearLite is up to date.");
                }
            }
            Event::PearStaged(result) => {
                self.pear_update = PearUpdate::Idle;
                result?.launch()?;
                self.pear_update = PearUpdate::Restarting;
            }
            Event::Updated(res) => {
                self.updating = false;
                res.context("Update failed. Check your connection or install yt-dlp on PATH.")?;
                self.resolver_path = resolver::locate(&self.dir);
                self.notify("yt-dlp updated and verified")
            }
            _ => (),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Homepage;

    fn library_app() -> App {
        let dir = std::env::temp_dir().join(format!("pear-library-{}", fastrand::u64(..)));
        let cfg = Settings {
            homepage: Homepage::Library,
            ..Settings::default()
        };
        App::new(dir, cfg, Arc::new(|_| {}))
    }

    #[test]
    fn update_checks_and_failed_downloads_do_not_restart_or_touch_the_resolver() {
        let mut app = library_app();
        assert!(matches!(app.pear_update, PearUpdate::Idle));
        app.pear_update = PearUpdate::Checking;
        app.update_player();
        assert!(matches!(app.pear_update, PearUpdate::Checking));
        app.event(Event::PearChecked(Ok(None))).unwrap();
        assert!(matches!(app.pear_update, PearUpdate::Idle));
        assert!(app.notice.as_ref().unwrap().1.contains("up to date"));
        app.pear_update = PearUpdate::Downloading;
        app.update();
        app.update_player();
        assert!(!app.updating);
        assert!(matches!(app.pear_update, PearUpdate::Downloading));
        assert!(
            app.event(Event::PearStaged(Err(anyhow::anyhow!("offline"))))
                .is_err()
        );
        assert!(matches!(app.pear_update, PearUpdate::Idle));
    }

    #[test]
    fn checks_persist_and_late_results_cannot_revive_an_old_session() {
        let mut app = library_app();
        std::fs::create_dir_all(&app.dir).unwrap();
        app.attach_session(Session::parse("SAPISID=fixture").unwrap());
        let check = |status| Event::Session {
            epoch: 0,
            started: Instant::now(),
            status,
            manual: true,
        };
        app.event(check(Status::Verified)).unwrap();
        let verified = Session::load(&app.dir).unwrap().unwrap().info.verified;
        assert!(verified.is_some());
        let stale = check(Status::Verified);
        app.event(check(Status::Unverified)).unwrap();
        assert!(app.has_session() && !app.expired());
        app.event(check(Status::Expired)).unwrap();
        app.event(stale).unwrap();
        app.event(check(Status::Unverified)).unwrap();
        assert!(app.expired());
        let saved = Session::load(&app.dir).unwrap().unwrap();
        assert_eq!(saved.info.verified, verified);
        assert_eq!(saved.info.status, Status::Expired);
        app.sign_in(None).unwrap();
        app.event(check(Status::Verified)).unwrap();
        assert!(!app.has_session());
        assert!(Session::load(&app.dir).unwrap().is_none());
        std::fs::remove_dir(&app.dir).unwrap();
    }
    #[test]
    fn library_homepage_starts_without_request_or_back_entry_when_signed_out() {
        let app = library_app();
        assert_eq!(app.history.current, View::Library(Kind::Playlist));
        assert!(!app.history.can_back());
        assert!(!app.loading);
        assert_eq!(app.request, 1);
    }

    #[test]
    fn collapsing_keeps_the_tab_and_does_not_fetch_hidden_lyrics() {
        let mut app = library_app();
        app.visit(View::Lyrics);
        app.toggle_panel();
        app.deck.queue.start(vec![Item::default()], 0, false);
        app.want_lyrics();
        assert!(!app.lyrics_visible());
        assert!(app.fetching.is_none());
        app.lyrics.push_back((String::new(), None));
        app.toggle_panel();
        assert!(app.lyrics_visible());
        app.visit(View::Playing);
        app.scroll = 110;
        app.toggle_panel();
        app.visit(View::Playing);
        assert!(!app.panel_collapsed);
        assert_eq!(app.scroll, 110);
        app.history(false);
        assert!(app.lyrics_visible());
    }

    #[test]
    fn playlist_picker_uses_sign_in_and_returns_to_its_origin() {
        let mut app = library_app();
        let song = Item {
            id: "track".into(),
            ..Item::default()
        };
        app.song_action(song.clone(), SongAction::Add).unwrap();
        assert_eq!(app.history.current, View::Settings);
        assert!(app.add_song.is_none());
        app.history(false);
        app.api.session = Some(Arc::new(Session::parse("SAPISID=fixture").unwrap()));
        app.scroll = 110;
        app.song_action(song.clone(), SongAction::Add).unwrap();
        assert_eq!(app.add_song.as_ref().unwrap().song.id, song.id);
        app.history(false);
        assert!(app.add_song.is_none());
        assert_eq!(app.scroll, 110);
        assert!(!app.loading);

        app.cached
            .push_back((Instant::now(), app.history.current.clone(), Page::default()));
        app.visit(View::Playing);
        app.song_action(song, SongAction::Add).unwrap();
        assert_eq!(app.history.current, View::Library(Kind::Playlist));
        app.history(false);
        assert_eq!(app.history.current, View::Playing);
        assert!(app.add_song.is_none());
    }
}
