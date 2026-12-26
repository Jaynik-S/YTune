//! Keep renderer knowledge here. A bad renderer never invalidates the surrounding page.
use crate::model::{Item, Kind, Page, Shelf};
use serde_json::Value as V;

pub(super) fn find<'a>(v: &'a V, key: &str) -> Option<&'a V> {
    match v {
        V::Object(m) => m.get(key).or_else(|| m.values().find_map(|v| find(v, key))),
        V::Array(a) => a.iter().find_map(|v| find(v, key)),
        _ => None,
    }
}
fn array(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn string(v: &V) -> &str {
    v.as_str().unwrap_or("").trim()
}
pub(super) fn text(v: &V) -> String {
    match v.get("runs").and_then(V::as_array) {
        Some(runs) => runs
            .iter()
            .filter_map(|r| r["text"].as_str())
            .collect::<String>()
            .trim()
            .into(),
        None => v
            .as_str()
            .or_else(|| v["simpleText"].as_str())
            .or_else(|| v["content"].as_str())
            .unwrap_or("")
            .trim()
            .into(),
    }
}
fn duration(s: &str) -> Option<u32> {
    if !(1..=2).contains(&s.matches(':').count()) {
        return None;
    }
    s.split(':').try_fold(0u32, |total, x| {
        total.checked_mul(60)?.checked_add(x.parse().ok()?)
    })
}
fn cover(row: &V) -> String {
    let Some(thumbnails) = find(row, "thumbnails") else {
        return String::new();
    };
    let url = array(thumbnails)
        .iter()
        .filter_map(|t| {
            let url = t["url"].as_str()?;
            let width = t["width"].as_u64().unwrap_or(240);
            Some((width.abs_diff(320), url))
        })
        .min_by_key(|(distance, _)| *distance)
        .map_or("", |(_, u)| u);
    let url = if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.into()
    };
    if valid_art(&url) { url } else { String::new() }
}
pub fn valid_art(url: &str) -> bool {
    let Some((host, _)) = url.strip_prefix("https://").and_then(|s| s.split_once('/')) else {
        return false;
    };
    !host.contains(['@', ':', '\\'])
        && [".googleusercontent.com", ".ytimg.com", ".ggpht.com"]
            .iter()
            .any(|s| host.ends_with(s))
}

fn column(row: &V, index: usize) -> &V {
    &row["flexColumns"][index]["musicResponsiveListItemFlexColumnRenderer"]["text"]
}
fn browse_kind(ep: &V, id: &str) -> Option<Kind> {
    let kind = find(ep, "pageType").and_then(V::as_str).unwrap_or("");
    if kind.contains("PODCAST") || kind.contains("AUDIOBOOK") {
        return None;
    }
    if kind.ends_with("ALBUM") || id.starts_with("MPRE") {
        Some(Kind::Album)
    } else if kind.ends_with("ARTIST") || id.starts_with("UC") {
        Some(Kind::Artist)
    } else if kind.ends_with("PLAYLIST") || id.starts_with("VL") {
        Some(Kind::Playlist)
    } else if id.starts_with("FE") || id.starts_with("MPAD") {
        Some(Kind::Collection)
    } else {
        None
    }
}
fn parse_item(row: &V) -> Option<Item> {
    let title = [&row["title"], column(row, 0), &row["buttonText"]]
        .into_iter()
        .map(text)
        .find(|s| !s.is_empty())?;
    if matches!(
        title.as_str(),
        "New playlist" | "New music videos" | "Podcasts" | "Episodes for later"
    ) {
        return None;
    }
    let key = [
        &row["navigationEndpoint"],
        &row["clickCommand"],
        &row["onTap"],
        &row["title"]["runs"][0]["navigationEndpoint"],
        &column(row, 0)["runs"][0]["navigationEndpoint"],
    ];
    let ep = key.iter().find_map(|e| e.get("browseEndpoint"));
    let mut item = Item {
        title,
        art: cover(row),
        ..Item::default()
    };
    if let Some(ep) = ep {
        let id = ep["browseId"].as_str()?;
        item.kind = browse_kind(ep, id)?;
        item.id = id.into();
        item.params = string(&ep["params"]).into();
        item.subtitle = [&row["subtitle"], column(row, 1), &row["secondTitle"]]
            .into_iter()
            .map(text)
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        return Some(item);
    }
    let watch = key
        .iter()
        .find_map(|e| e.get("watchEndpoint"))
        .or_else(|| find(&row["overlay"], "watchEndpoint"));
    let video_type = watch
        .and_then(|w| find(w, "musicVideoType"))
        .or_else(|| find(row, "musicVideoType"))
        .and_then(V::as_str);
    if !matches!(
        video_type,
        None | Some(
            "MUSIC_VIDEO_TYPE_ATV"
                | "MUSIC_VIDEO_TYPE_AUDIO"
                | "MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK"
        )
    ) {
        return None;
    }
    let id = row["playlistItemData"]["videoId"]
        .as_str()
        .or_else(|| row["videoId"].as_str())
        .or_else(|| watch?["videoId"].as_str())?;
    if !super::valid_id(id) || string(&row["musicItemRendererDisplayPolicy"]).contains("GREY_OUT") {
        return None;
    }
    item.id = id.into();
    item.set_id = row["playlistItemData"]["playlistSetVideoId"]
        .as_str()
        .or_else(|| row["playlistSetVideoId"].as_str())
        .map(Into::into);
    item.rating = match find(row, "likeStatus").and_then(V::as_str) {
        Some("LIKE") => 1,
        Some("DISLIKE") => -1,
        _ => 0,
    };
    let byline = [&row["shortBylineText"], column(row, 1), &row["subtitle"]]
        .into_iter()
        .map(text)
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let mut parts = byline.split(['•', '·']).map(str::trim).filter(|s| {
        !s.is_empty()
            && !matches!(*s, "Song" | "Single" | "Explicit")
            && !s.ends_with(" plays")
            && !s.ends_with(" views")
            && duration(s).is_none()
    });
    item.subtitle = parts.next().unwrap_or("").into();
    item.album = parts.next().unwrap_or("").into();
    item.seconds = [
        &row["lengthText"],
        &row["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"]["text"],
        column(row, 3),
    ]
    .into_iter()
    .find_map(|v| duration(&text(v)))
    .or_else(|| byline.split(['•', '·']).find_map(|s| duration(s.trim())))
    .unwrap_or(0);
    for group in [
        column(row, 1),
        column(row, 2),
        &row["longBylineText"],
        &row["subtitle"],
    ] {
        for r in array(&group["runs"]) {
            if find(r, "pageType").and_then(V::as_str) == Some("MUSIC_PAGE_TYPE_ALBUM") {
                item.album = string(&r["text"]).into()
            }
        }
    }
    Some(item)
}

fn shelf(page: &mut Page, title: &str, rows: &[V]) {
    let lower = title.to_ascii_lowercase();
    if ["podcast", "episode", "videos", "shorts"]
        .iter()
        .any(|s| lower.contains(s))
    {
        return;
    }
    let mut items = Vec::new();
    for entry in rows {
        let row = [
            "musicTwoRowItemRenderer",
            "musicResponsiveListItemRenderer",
            "playlistPanelVideoRenderer",
            "musicNavigationButtonRenderer",
            "musicCardShelfRenderer",
        ]
        .iter()
        .find_map(|k| entry.get(k));
        if let Some(item) = row.and_then(parse_item) {
            items.push(item)
        }
    }
    if !items.is_empty() {
        if title.is_empty()
            && let Some(last) = page.shelves.last_mut().filter(|s| s.title.is_empty())
        {
            last.items.extend(items);
        } else {
            page.shelves.push(Shelf {
                title: title.into(),
                items,
            })
        }
    }
}

// Descend into layout containers only. Menus and secondary actions also contain
// watch/browse endpoints and must never appear as additional songs.
fn sections(v: &V, page: &mut Page) {
    if let Some(rows) = v.as_array() {
        for entry in rows {
            sections(entry, page)
        }
        return;
    }
    let Some(m) = v.as_object() else { return };
    for (key, child) in m {
        match key.as_str() {
            "musicShelfRenderer"
            | "musicPlaylistShelfRenderer"
            | "musicCarouselShelfRenderer"
            | "gridRenderer"
            | "itemSectionRenderer"
            | "musicShelfContinuation"
            | "gridContinuation"
            | "musicPlaylistShelfContinuation"
            | "playlistPanelRenderer"
            | "appendContinuationItemsAction" => {
                let title = if child.get("title").is_some() {
                    text(&child["title"])
                } else {
                    find(&child["header"], "title")
                        .map(text)
                        .unwrap_or_default()
                };
                for k in ["contents", "items", "continuationItems"] {
                    if let Some(rows) = child.get(k) {
                        shelf(page, &title, array(rows));
                        if k == "continuationItems" {
                            sections(rows, page)
                        }
                    }
                }
            }
            "musicCardShelfRenderer" => {
                if let Some(item) = parse_item(child) {
                    page.shelves.push(Shelf {
                        title: "Top result".into(),
                        items: vec![item],
                    })
                }
                shelf(page, "", array(&child["contents"]));
            }
            "contents"
            | "content"
            | "tabs"
            | "tabRenderer"
            | "secondaryContents"
            | "continuationContents"
            | "onResponseReceivedActions"
            | "onResponseReceivedEndpoints"
            | "sectionListRenderer"
            | "sectionListContinuation"
            | "twoColumnBrowseResultsRenderer"
            | "singleColumnBrowseResultsRenderer"
            | "tabbedSearchResultsRenderer"
            | "singleColumnMusicWatchNextResultsRenderer"
            | "tabbedRenderer"
            | "watchNextTabbedResultsRenderer"
            | "musicQueueRenderer"
            | "musicPlaylistShelfRendererWrapper" => sections(child, page),
            _ => (),
        }
    }
}

pub fn page(data: &V, detail: Option<&Item>) -> Page {
    let mut page = Page::default();
    sections(data, &mut page);
    page.continuation = find(data, "continuationCommand")
        .and_then(|v| v["token"].as_str())
        .or_else(|| find(data, "nextContinuationData")?["continuation"].as_str())
        .map(Into::into);
    if let Some(parent) = detail {
        let artist = find(data, "musicResponsiveHeaderRenderer")
            .map(|r| text(&r["straplineTextOne"]))
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| {
                parent
                    .subtitle
                    .split('•')
                    .map(str::trim)
                    .find(|s| !matches!(*s, "Single" | "Album" | "EP"))
                    .unwrap_or("")
                    .into()
            });
        for track in page
            .shelves
            .iter_mut()
            .flat_map(|s| s.items.iter_mut())
            .filter(|t| t.song())
        {
            if track.art.is_empty() {
                track.art.clone_from(&parent.art)
            }
            if parent.kind == Kind::Album {
                if track.subtitle.is_empty() {
                    track.subtitle.clone_from(&artist)
                }
                track.album.clone_from(&parent.title);
            }
        }
    }
    page
}

pub fn lyrics_tab(next: &V) -> Option<&str> {
    let tabs = find(next, "watchNextTabbedResultsRenderer")?
        .get("tabs")?
        .as_array()?;
    tabs.iter()
        .filter_map(|t| t["tabRenderer"]["endpoint"]["browseEndpoint"]["browseId"].as_str())
        .find(|s| s.starts_with("MPLY"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn skips_malformed_neighbors_and_non_music() {
        let song = json!({"musicResponsiveListItemRenderer":{"playlistItemData":{"videoId":"abcdefghijk","playlistSetVideoId":"set"},"flexColumns":[{"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"First"}]}}},{"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Singer • Record • 3:45"}]}}}] }});
        let mut video = song.clone();
        video["musicResponsiveListItemRenderer"]["musicVideoType"] = json!("MUSIC_VIDEO_TYPE_OMV");
        let data = json!({"contents":{"sectionListRenderer":{"contents":[null,{"musicShelfRenderer":{"contents":"bad"}},{"musicShelfRenderer":{"contents":[{},song,video,{"musicTwoRowItemRenderer":{"title":{"simpleText":"Band"},"navigationEndpoint":{"browseEndpoint":{"browseId":"UC0123456789"}}}}]}}]}}});
        let page = page(&data, None);
        let items = page.items().collect::<Vec<_>>();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].seconds, 225);
        assert_eq!(items[0].album, "Record");
        assert_eq!(items[0].set_id.as_deref(), Some("set"));
        assert_eq!(items[1].kind, Kind::Artist);
    }
    #[test]
    fn nested_radio_and_continuation() {
        let data = json!({"contents":{"playlistPanelRenderer":{"contents":[{"playlistPanelVideoRenderer":{"title":{"simpleText":"Song"},"videoId":"01234567890","lengthText":{"simpleText":"1:02:03"}}}, {"playlistPanelVideoRenderer":{"videoId":"bad"}}]}},"continuationCommand":{"token":"more"}});
        let page = page(&data, None);
        assert_eq!(page.items().next().unwrap().seconds, 3723);
        assert_eq!(page.continuation.as_deref(), Some("more"));
        assert!(!valid_art("https://example.org/fake.jpg"));
    }
}
