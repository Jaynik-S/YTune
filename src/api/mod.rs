//! The only module that knows InnerTube routes and request formats.
pub mod parse;
use crate::{
    auth::Session,
    lyrics::{self, Lyrics},
    model::{Item, Kind, Page, View},
    net,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};
use std::sync::Arc;

const ORIGIN: &str = "https://music.youtube.com";
const CLIENT_VERSION: &str = "1.20261221.01.00";
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/137.0.0.0 Safari/537.36";

pub fn valid_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

#[derive(Clone)]
pub struct Api {
    http: ureq::Agent,
    pub session: Option<Arc<Session>>,
}

impl Api {
    pub fn new(session: Option<Arc<Session>>) -> Self {
        Self {
            http: net::agent(15, 0),
            session,
        }
    }
    fn request(&self, path: &str, mut body: V) -> Result<V> {
        let client = json!({"clientName":"WEB_REMIX","clientVersion":CLIENT_VERSION,"hl":"en","platform":"DESKTOP"});
        body["context"] = json!({"client":client,"user":{}});
        let mut req = self
            .http
            .post(format!("{ORIGIN}/youtubei/v1/{path}?prettyPrint=false"))
            .header("Origin", ORIGIN)
            .header("X-Origin", ORIGIN)
            .header("Referer", "https://music.youtube.com/")
            .header("User-Agent", USER_AGENT)
            .header("X-Youtube-Client-Name", "67")
            .header("X-Youtube-Client-Version", CLIENT_VERSION)
            .header("Content-Type", "application/json");
        if let Some(c) = &self.session {
            req = req
                .header("Cookie", c.header())
                .header("Authorization", c.authorization())
                .header("X-Goog-AuthUser", "0");
        }
        let response = match req.send(body.to_string()) {
            Err(ureq::Error::StatusCode(401 | 403)) => {
                bail!("YouTube denied access. Refresh your cookies in Settings.")
            }
            Err(ureq::Error::StatusCode(code)) => {
                bail!("YouTube Music returned HTTP {code}. Try again.")
            }
            Err(_) => bail!("Could not reach YouTube Music. Check your connection."),
            Ok(r) => r,
        };
        let data: V = serde_json::from_slice(
            &response
                .into_body()
                .with_config()
                .limit(12 * 1024 * 1024)
                .read_to_vec()?,
        )
        .context("Unexpected YouTube response")?;
        if data.get("error").is_some()
            || data["status"]
                .as_str()
                .is_some_and(|s| s.starts_with("STATUS_FAILED"))
        {
            bail!("YouTube Music rejected the request. Check your sign-in.")
        }
        Ok(data)
    }
    pub fn browse(&self, view: &View, more: Option<&str>) -> Result<Page> {
        let mut body = json!({});
        let mut endpoint = "browse";
        let mut parent = None;
        match view {
            View::Search(q, filter) => {
                endpoint = "search";
                body["query"] = json!(q);
                if let Some(kind) = filter {
                    body["params"] = json!(match kind {
                        Kind::Album => "EgWKAQIYAWoMEA4QChADEAQQCRAF",
                        Kind::Artist => "EgWKAQIgAWoMEA4QChADEAQQCRAF",
                        Kind::Playlist => "Eg-KAQwIABAAGAAgACgBMABqChAEEAMQCRAFEAo%3D",
                        _ => "EgWKAQIIAWoMEA4QChADEAQQCRAF",
                    });
                }
            }
            View::Home => body["browseId"] = json!("FEmusic_home"),
            View::Explore => body["browseId"] = json!("FEmusic_explore"),
            View::Library(k) => {
                ensure!(
                    self.session.is_some(),
                    "Import cookies in Settings to open your library."
                );
                body["browseId"] = json!(match k {
                    Kind::Playlist => "FEmusic_liked_playlists",
                    Kind::Album => "FEmusic_liked_albums",
                    Kind::Artist => "FEmusic_library_corpus_artists",
                    Kind::Song => "VLLM",
                    Kind::Collection => "FEmusic_history",
                });
            }
            View::Detail(item) => {
                body["browseId"] = json!(item.id);
                if !item.params.is_empty() {
                    body["params"] = json!(item.params)
                }
                parent = Some(item);
            }
            _ => bail!("This is a local page"),
        }
        if let Some(token) = more {
            body = json!({"continuation":token})
        }
        let data = self.request(endpoint, body)?;
        if matches!(view, View::Library(_))
            && parse::find(&data, "loggedOut") == Some(&V::Bool(true))
        {
            bail!("YouTube signed you out. Import fresh cookies in Settings.");
        }
        Ok(parse::page(&data, parent))
    }

    fn next(&self, id: &str, radio: bool) -> Result<V> {
        let mut body = json!({"videoId":id,"isAudioOnly":true,"enablePersistentPlaylistPanel":true,"tunerSettingValue":"AUTOMIX_SETTING_NORMAL"});
        if radio {
            body["playlistId"] = json!(format!("RDAMVM{id}"))
        }
        self.request("next", body)
    }
    pub fn radio(&self, id: &str) -> Result<Vec<Item>> {
        let data = self.next(id, true)?;
        let songs = parse::page(&data, None)
            .shelves
            .into_iter()
            .flat_map(|s| s.items)
            .filter(|t| t.song() && t.id != id)
            .collect::<Vec<_>>();
        ensure!(!songs.is_empty(), "Radio could not find more songs.");
        Ok(songs)
    }

    pub fn rate(&self, id: &str, value: i8) -> Result<()> {
        ensure!(self.session.is_some(), "Sign in first.");
        let route = match value {
            1 => "like/like",
            -1 => "like/dislike",
            _ => "like/removelike",
        };
        self.request(route, json!({"target":{"videoId":id}}))?;
        Ok(())
    }
    pub fn edit(&self, playlist: &str, video: &str, remove_set_id: Option<&str>) -> Result<()> {
        ensure!(self.session.is_some(), "Sign in first.");
        let action = if let Some(set) = remove_set_id {
            json!({"action":"ACTION_REMOVE_VIDEO","removedVideoId":video,"setVideoId":set})
        } else {
            json!({"action":"ACTION_ADD_VIDEO","addedVideoId":video})
        };
        let res=self.request("browse/edit_playlist",json!({"playlistId":playlist.strip_prefix("VL").unwrap_or(playlist),"actions":[action]}))?;
        ensure!(
            res["status"] == "STATUS_SUCCEEDED" || res["playlistEditResults"].is_array(),
            "YouTube could not edit this playlist. Choose a playlist you own."
        );
        Ok(())
    }

    fn builtin_lyrics(&self, id: &str) -> Result<Lyrics> {
        let next = self.next(id, false)?;
        let tab = parse::lyrics_tab(&next).context("No lyrics tab")?;
        let data = self.request("browse", json!({"browseId":tab}))?;
        if let Some(raw) = parse::find(&data, "timedLyricsData").and_then(V::as_array) {
            let mut lines = Vec::new();
            for l in raw {
                if let Some(s) = l["lyricLine"].as_str() {
                    let ms = &l["cueRange"]["startTimeMilliseconds"];
                    let time = ms.as_u64().or_else(|| ms.as_str()?.parse().ok());
                    lines.push((time, s.to_string()))
                }
            }
            if lines.iter().any(|l| l.0.is_none()) {
                for l in &mut lines {
                    l.0 = None
                }
            }
            if !lines.is_empty() {
                return Ok(Lyrics {
                    source: "YouTube Music",
                    lines,
                });
            }
        }
        let description = parse::find(&data, "musicDescriptionShelfRenderer").context("No text")?;
        Ok(Lyrics::plain(
            "YouTube Music",
            &parse::text(&description["description"]),
        ))
    }
    pub fn lyrics(&self, song: &Item) -> Result<Lyrics> {
        let primary = lrclib(song).ok().filter(|l| !l.lines.is_empty());
        if let Some(l) = primary.as_ref().filter(|l| l.synced()) {
            return Ok(l.clone());
        }
        self.builtin_lyrics(&song.id)
            .ok()
            .filter(|l| !l.lines.is_empty())
            .or(primary)
            .context("No lyrics available for this song.")
    }
}

fn lrclib(item: &Item) -> Result<Lyrics> {
    let agent = net::agent(9, 0);
    let query = format!(
        "track_name={}&artist_name={}",
        net::encoded(&item.title),
        net::encoded(&item.subtitle)
    );
    let exact = !item.album.is_empty() && item.seconds > 0;
    let mut result = None;
    if exact {
        let url = format!(
            "https://lrclib.net/api/get?{query}&album_name={}&duration={}",
            net::encoded(&item.album),
            item.seconds
        );
        if let Ok(resp) = agent.get(url).call() {
            result = serde_json::from_slice::<V>(
                &resp
                    .into_body()
                    .with_config()
                    .limit(1024 * 1024)
                    .read_to_vec()?,
            )
            .ok();
        }
    }
    let song = if let Some(value) = result {
        value
    } else {
        let hits: Vec<V> = serde_json::from_slice(
            &agent
                .get(format!("https://lrclib.net/api/search?{query}"))
                .call()?
                .into_body()
                .with_config()
                .limit(3 * 1024 * 1024)
                .read_to_vec()?,
        )?;
        hits.into_iter()
            .filter(|v| {
                item.seconds == 0
                    || v["duration"]
                        .as_f64()
                        .is_some_and(|d| (d - item.seconds as f64).abs() <= 4.0)
            })
            .min_by_key(|v| {
                (
                    !v["syncedLyrics"].is_string(),
                    (v["duration"].as_f64().unwrap_or(0.) - item.seconds as f64).abs() as u32,
                )
            })
            .context("No match")?
    };
    let synced = lyrics::lrc(song["syncedLyrics"].as_str().unwrap_or_default());
    if synced.synced() {
        Ok(synced)
    } else {
        Ok(Lyrics::plain(
            "LRCLIB",
            song["plainLyrics"].as_str().unwrap_or_default(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "opt-in live metadata only"]
    fn live_browse() {
        let api = Api::new(None);
        for view in [View::Home, View::Explore, View::Search("Bach".into(), None)] {
            let page = api.browse(&view, None).unwrap();
            println!(
                "{view:?}: {} entries in {} groups",
                page.items().count(),
                page.shelves.len()
            );
            assert!(page.items().count() > 0);
            if view == View::Explore {
                for item in page.items().filter(|i| i.kind == Kind::Collection).take(3) {
                    let detail = api.browse(&View::Detail(item.clone()), None).unwrap();
                    println!("{}: {}", item.title, detail.items().count());
                    assert!(detail.items().count() > 0)
                }
            }
        }
        for kind in [Kind::Song, Kind::Artist, Kind::Album, Kind::Playlist] {
            let view = View::Search("Bach".into(), Some(kind));
            let result = api.browse(&view, None).unwrap();
            let item = result
                .items()
                .find(|t| t.kind == kind)
                .expect("missing search results");
            println!("{kind:?}: {} items", result.items().count());
            if kind == Kind::Song {
                let radio = api.radio(&item.id).unwrap();
                assert!(!radio.is_empty());
                println!("Radio: {} songs", radio.len());
                if let Some(token) = result.continuation {
                    let more = api.browse(&view, Some(&token)).unwrap();
                    println!("Song continuation: {}", more.items().count());
                    assert!(more.items().count() > 0);
                }
            } else if kind == Kind::Playlist {
                // The first community search result can consist entirely of videos.
                // Use a curated music playlist for the track assertion.
                let home = api.browse(&View::Home, None).unwrap();
                let curated = home.items().find(|i| i.kind == Kind::Playlist).unwrap();
                let detail = api.browse(&View::Detail(curated.clone()), None).unwrap();
                println!(
                    "Curated playlist: {} songs",
                    detail.items().filter(|i| i.song()).count()
                );
                assert!(detail.items().any(|i| i.song()));
            } else {
                let detail = api.browse(&View::Detail(item.clone()), None).unwrap();
                println!("Detail: {} entries", detail.items().count());
                assert!(detail.items().count() > 0);
            }
        }
    }
}
