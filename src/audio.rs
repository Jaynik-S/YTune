//! The OS owns buffering, decoding and audio output. Events cross into the UI
//! through a channel; no WinRT callback touches the window's state directly.
use crate::model::Item;
use windows::{
    Foundation::{TimeSpan, TypedEventHandler, Uri},
    Media::{
        Core::MediaSource,
        MediaPlaybackStatus, MediaPlaybackType,
        Playback::{IMediaPlaybackSource, MediaPlaybackSession, MediaPlaybackState, MediaPlayer},
        SystemMediaTransportControls as Controls, SystemMediaTransportControlsButton as Button,
        SystemMediaTransportControlsButtonPressedEventArgs as ButtonArgs,
    },
    Storage::Streams::RandomAccessStreamReference,
    core::{HSTRING, Result},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Opened,
    Ended,
    Failed,
    State,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

pub struct Player {
    inner: MediaPlayer,
    session: MediaPlaybackSession,
    controls: Option<Controls>,
    token: Option<i64>,
}

fn smtc(
    player: &MediaPlayer,
    song: &Item,
    send: impl Fn(Event) + Send + 'static,
) -> Result<(Controls, i64)> {
    let controls = player.SystemMediaTransportControls()?;
    player.CommandManager()?.SetIsEnabled(false)?;
    controls.SetIsPlayEnabled(true)?;
    controls.SetIsPauseEnabled(true)?;
    controls.SetIsStopEnabled(true)?;
    controls.SetIsPreviousEnabled(true)?;
    controls.SetIsNextEnabled(true)?;
    let display = controls.DisplayUpdater()?;
    display.SetType(MediaPlaybackType::Music)?;
    let props = display.MusicProperties()?;
    props.SetTitle(&HSTRING::from(&song.title))?;
    props.SetArtist(&HSTRING::from(&song.subtitle))?;
    props.SetAlbumTitle(&HSTRING::from(&song.album))?;
    if !song.art.is_empty()
        && let Ok(art) = Uri::CreateUri(&HSTRING::from(&song.art))
            .and_then(|u| RandomAccessStreamReference::CreateFromUri(&u))
    {
        let _ = display.SetThumbnail(&art);
    }
    display.Update()?;
    let token = controls.ButtonPressed(&TypedEventHandler::<Controls, ButtonArgs>::new(
        move |_, args| {
            if let Some(args) = args.as_ref() {
                let event = match args.Button()? {
                    Button::Play => Event::Play,
                    Button::Pause => Event::Pause,
                    Button::Next => Event::Next,
                    Button::Previous => Event::Previous,
                    Button::Stop => Event::Stop,
                    _ => return Ok(()),
                };
                send(event)
            }
            Ok(())
        },
    ))?;
    controls.SetIsEnabled(true)?;
    controls.SetPlaybackStatus(MediaPlaybackStatus::Changing)?;
    Ok((controls, token))
}

impl Player {
    pub fn open(
        url: &str,
        song: &Item,
        volume: u8,
        send: impl Fn(Event) + Clone + Send + 'static,
    ) -> Result<Self> {
        let inner = MediaPlayer::new()?;
        let session = inner.PlaybackSession()?;
        inner.SetVolume(volume as f64 / 100.)?;
        let opened = send.clone();
        inner.MediaOpened(&TypedEventHandler::new(move |_, _| {
            opened(Event::Opened);
            Ok(())
        }))?;
        let end = send.clone();
        inner.MediaEnded(&TypedEventHandler::new(move |_, _| {
            end(Event::Ended);
            Ok(())
        }))?;
        let fail = send.clone();
        inner.MediaFailed(&TypedEventHandler::new(move |_, _| {
            fail(Event::Failed);
            Ok(())
        }))?;
        let change = send.clone();
        session.PlaybackStateChanged(&TypedEventHandler::new(move |_, _| {
            change(Event::State);
            Ok(())
        }))?;
        let (controls, token) = smtc(&inner, song, send).ok().unzip();
        let this = Self {
            inner,
            session,
            controls,
            token,
        };
        let uri = Uri::CreateUri(&HSTRING::from(url))?;
        let source = MediaSource::CreateFromUri(&uri)?;
        this.inner.SetSource(&source)?;
        this.inner.Play()?;
        Ok(this)
    }
    pub fn has_smtc(&self) -> bool {
        self.controls.is_some()
    }
    pub fn update_status(&self) {
        if let Some(c) = &self.controls {
            let status = match self.session.PlaybackState() {
                Ok(MediaPlaybackState::Playing) => MediaPlaybackStatus::Playing,
                Ok(MediaPlaybackState::Paused) => MediaPlaybackStatus::Paused,
                Ok(MediaPlaybackState::Opening | MediaPlaybackState::Buffering) => {
                    MediaPlaybackStatus::Changing
                }
                _ => MediaPlaybackStatus::Stopped,
            };
            let _ = c.SetPlaybackStatus(status);
        }
    }
    pub fn play(&self) -> Result<()> {
        self.inner.Play()
    }
    pub fn pause(&self) -> Result<()> {
        self.inner.Pause()
    }
    pub fn volume(&self, n: u8) -> Result<()> {
        self.inner.SetVolume(n as f64 / 100.)
    }
    pub fn position(&self) -> u64 {
        self.session
            .Position()
            .map_or(0, |s| s.Duration.max(0) as u64 / 10000)
    }
    pub fn duration(&self) -> u64 {
        self.session
            .NaturalDuration()
            .map_or(0, |s| s.Duration.max(0) as u64 / 10000)
    }
    pub fn seek(&self, ms: u64) -> Result<()> {
        self.session.SetPosition(TimeSpan {
            Duration: ms.min(self.duration()) as i64 * 10000,
        })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(c) = &self.controls {
            if let Some(t) = self.token {
                let _ = c.RemoveButtonPressed(t);
            }
            let _ = c.SetPlaybackStatus(MediaPlaybackStatus::Stopped);
            let _ = c.SetIsEnabled(false);
        }
        let _ = self.inner.Pause();
        let _ = self.inner.SetSource(None::<&IMediaPlaybackSource>);
        let _ = self.inner.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
    #[test]
    #[ignore = "set PEARLITE_TEST_AUDIO to a generated 12-second test tone URI"]
    fn native_audio() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
        let (tx, rx) = mpsc::channel();
        let song = Item {
            title: "PearLite audio check".into(),
            subtitle: "Synthesized tone".into(),
            ..Item::default()
        };
        let player = Player::open(
            &std::env::var("PEARLITE_TEST_AUDIO").unwrap(),
            &song,
            0,
            move |e| {
                let _ = tx.send(e);
            },
        )
        .unwrap();
        loop {
            let event = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            println!("{event:?}");
            assert_ne!(event, Event::Failed);
            player.update_status();
            if event == Event::Opened {
                break;
            }
        }
        thread::sleep(Duration::from_millis(700));
        println!(
            "SMTC={} time={} duration={}",
            player.has_smtc(),
            player.position(),
            player.duration()
        );
        assert!(player.has_smtc());
        assert!((11500..12500).contains(&player.duration()));
        assert!(player.position() > 100);
        player.pause().unwrap();
        player.update_status();
        player.seek(10800).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(player.position().abs_diff(10800) < 400);
        player.play().unwrap();
        loop {
            match rx.recv_timeout(Duration::from_secs(4)).unwrap() {
                Event::Ended => break,
                Event::Failed => panic!("Failed after seek"),
                _ => player.update_status(),
            }
        }
        drop(player);
        unsafe { RoUninitialize() };
    }
}
