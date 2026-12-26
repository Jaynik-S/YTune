#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lyrics {
    pub source: &'static str,
    pub lines: Vec<(Option<u64>, String)>,
}

impl Lyrics {
    pub fn plain(source: &'static str, text: &str) -> Self {
        Self {
            source,
            lines: text
                .lines()
                .filter(|s| !s.trim().is_empty())
                .map(|s| (None, s.trim().into()))
                .collect(),
        }
    }
    pub fn active(&self, ms: u64) -> Option<usize> {
        self.lines
            .partition_point(|(time, _)| time.is_some_and(|t| t <= ms))
            .checked_sub(1)
    }
    pub fn synced(&self) -> bool {
        self.lines.first().is_some_and(|l| l.0.is_some())
    }
}

fn timestamp(s: &str) -> Option<i64> {
    let (min, rest) = s.split_once(':')?;
    let (sec, frac) = rest.split_once(['.', ':']).unwrap_or((rest, ""));
    if min.is_empty()
        || min.len() > 5
        || sec.len() != 2
        || frac.len() > 3
        || !min
            .bytes()
            .chain(sec.bytes())
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let secs = sec.parse::<i64>().ok()?;
    if secs >= 60 {
        return None;
    }
    let ms = frac.parse::<i64>().unwrap_or(0) * 10_i64.pow(3 - frac.len() as u32);
    Some(min.parse::<i64>().ok()? * 60000 + secs * 1000 + ms)
}

pub fn lrc(text: &str) -> Lyrics {
    let mut offset = 0_i64;
    let mut lines = Vec::new();
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let mut s = raw.trim();
        let mut stamps = vec![];
        while let Some((tag, rest)) = s.strip_prefix('[').and_then(|s| s.split_once(']')) {
            if let Some(t) = timestamp(tag) {
                stamps.push(t);
            } else if let Some(shift) = tag.strip_prefix("offset:") {
                offset = shift.trim().parse().unwrap_or(0)
            } else {
                break;
            }
            s = rest.trim_start();
        }
        if !s.is_empty() {
            lines.extend(stamps.into_iter().map(|t| (t, s.to_owned())));
        }
    }
    lines.sort_by_key(|l| l.0);
    Lyrics {
        source: "LRCLIB",
        lines: lines
            .into_iter()
            .map(|(t, s)| (Some(t.saturating_sub(offset).max(0) as u64), s))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multiple_times_precision_offset_and_lookup() {
        let song = lrc("[ar:Test]\n[01:00.1][00:02.50] repeat\n[00:01.005]first\n[offset:+5]");
        assert_eq!(song.lines[0].0, Some(1000));
        assert_eq!(song.active(999), None);
        assert_eq!(song.active(2495), Some(1));
        assert_eq!(song.lines[2].0, Some(60095));
        assert!(song.synced());
    }
    #[test]
    fn bad_or_plain_lyrics() {
        let song = lrc("[00:70.00]x\n[1:30.xx]bad\n[9999999999999999:99]x\n[00:05]\n[00:02]hi");
        assert_eq!(song.lines.len(), 1);
        assert_eq!(Lyrics::plain("test", "a\nb").active(1000), None);
    }
}
