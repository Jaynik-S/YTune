//! Only explicitly imported YouTube cookies are kept. No browser profile access.
use crate::config;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::{
    fs,
    path::Path,
    ptr::{null, null_mut},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    #[default]
    Unverified,
    Verified,
    Expired,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct SessionInfo {
    pub imported: Option<u64>,
    pub verified: Option<u64>,
    pub status: Status,
    // Session cookies and raw headers have no known expiry.
    pub expiries: Vec<(String, u64)>,
}

#[derive(Clone)]
pub struct Session {
    header: String,
    sid_name: &'static str,
    sid: String,
    pub info: SessionInfo,
}

impl Session {
    pub fn parse(raw: &str) -> Result<Self> {
        ensure!(raw.len() <= 4 * 1024 * 1024, "Cookie export is too large");
        let raw = raw.trim_start_matches('\u{feff}').trim();
        let mut pairs = Vec::new();
        let time = now();
        let mut info = SessionInfo {
            imported: Some(time),
            ..Default::default()
        };
        if raw.contains('\t') && raw.lines().any(|l| l.matches('\t').count() >= 6) {
            for line in raw.lines() {
                let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
                let fields: Vec<_> = line.splitn(7, '\t').collect();
                if fields.len() != 7
                    || !matches!(
                        fields[0].trim_start_matches('.'),
                        "youtube.com" | "www.youtube.com" | "music.youtube.com"
                    )
                {
                    continue;
                }
                let expires = fields[4].parse::<u64>().unwrap_or_default();
                if fields[6].is_empty() || (expires != 0 && expires <= time) {
                    continue;
                }
                if expires != 0 {
                    info.expiries.push((fields[5].to_owned(), expires));
                }
                pairs.push((fields[5], fields[6]));
            }
        } else {
            let header = raw
                .split_once(':')
                .filter(|(k, _)| k.trim().eq_ignore_ascii_case("cookie"))
                .map_or(raw, |(_, v)| v.trim());
            ensure!(
                !header.contains(['\n', '\r']),
                "Paste only the Cookie header, on one line"
            );
            for pair in header.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                pairs.push(
                    pair.split_once('=')
                        .context("Expected name=value cookie pairs")?,
                );
            }
        }
        pairs.retain(|(_k, v)| !v.is_empty());
        ensure!(
            pairs.iter().all(|(k, v)| !k.is_empty()
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && v.bytes()
                    .all(|b| b.is_ascii_graphic() && !b";".contains(&b))),
            "Invalid cookie data"
        );
        let (sid_name, sid) = ["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID"]
            .into_iter()
            .find_map(|key| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (key, v.to_string()))
            })
            .context(
                "No YouTube sign-in cookie found. Sign in at music.youtube.com and export again.",
            )?;
        let header = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        ensure!(header.len() <= 65536, "YouTube cookie header too large");
        Ok(Self {
            header,
            sid_name,
            sid,
            info,
        })
    }
    pub fn sign_in_expiry(&self) -> Option<u64> {
        self.info
            .expiries
            .iter()
            .find_map(|(name, time)| (name == self.sid_name).then_some(*time))
    }
    pub(crate) fn header(&self) -> &str {
        &self.header
    }
    pub(crate) fn authorization(&self) -> String {
        let ts = now();
        let digest =
            Sha1::digest(format!("{ts} {} https://music.youtube.com", self.sid).as_bytes());
        format!("SAPISIDHASH {ts}_{digest:x}")
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        config::replace(
            &dir.join("session.dpapi"),
            &protect(&serde_json::to_vec(&(&self.header, &self.info))?, true)?,
        )
    }
    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let p = dir.join("session.dpapi");
        if !p.exists() {
            return Ok(None);
        }
        let bytes = protect(&fs::read(p)?, false)?;
        // Older releases stored just the header. Never invent an import date.
        let (header, info) = if bytes.starts_with(b"[") {
            serde_json::from_slice::<(String, SessionInfo)>(&bytes)?
        } else {
            (String::from_utf8(bytes)?, SessionInfo::default())
        };
        let mut session = Self::parse(&header)?;
        session.info = info;
        Ok(Some(session))
    }
    pub fn clear(dir: &Path) -> Result<()> {
        let p = dir.join("session.dpapi");
        if p.exists() {
            fs::remove_file(p)?
        }
        Ok(())
    }
}

fn protect(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI allocates the output with LocalAlloc. It never owns the input.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_owned();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_youtube_and_current_entries() {
        let s=Session::parse("# Netscape HTTP Cookie File\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tx=y\n.notyoutube.com\tTRUE\t/\tTRUE\t0\tbad\tz\n.music.youtube.com\tTRUE\t/\tTRUE\t100\texpired\tz").unwrap();
        assert_eq!(s.header(), "SAPISID=x=y");
        assert!(Session::parse("SAPISID=x\nX-Bad: 1").is_err());
        assert!(Session::parse("other=none").is_err());
    }
    #[test]
    fn imports_expiry_metadata_and_loads_legacy_headers_without_dates() {
        let dir = std::env::temp_dir().join(format!("ytune-legacy-{}", fastrand::u64(..)));
        fs::create_dir(&dir).unwrap();
        let legacy = protect(b"SAPISID=fixture", true).unwrap();
        fs::write(dir.join("session.dpapi"), legacy).unwrap();
        let old = Session::load(&dir).unwrap().unwrap();
        assert_eq!(old.header(), "SAPISID=fixture");
        assert_eq!(old.info.imported, None);
        assert_eq!(old.info.status, Status::Unverified);
        assert_eq!(old.sign_in_expiry(), None);
        let expiry = now() + 3600;
        let s = Session::parse(&format!(
            ".youtube.com\tTRUE\t/\tTRUE\t{expiry}\tSAPISID\tfixture\n\
             .youtube.com\tTRUE\t/\tTRUE\t0\tSID\tother\n\
             .youtube.com\tTRUE\t/\tTRUE\t{expiry}\tPREF\tvalue"
        ))
        .unwrap();
        s.save(&dir).unwrap();
        let saved = Session::load(&dir).unwrap().unwrap();
        assert_eq!(saved.sign_in_expiry(), Some(expiry));
        assert_eq!(saved.info.expiries.len(), 2);
        assert!(saved.info.imported.is_some());
        assert_eq!(saved.info.imported, s.info.imported);
        Session::clear(&dir).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn windows_account_roundtrip() {
        let s = Session::parse("Cookie: __Secure-3PAPISID=h; SID=not-a-secret").unwrap();
        let dir = std::env::temp_dir().join(format!("ytune-auth-{}", fastrand::u64(..)));
        fs::create_dir(&dir).unwrap();
        s.save(&dir).unwrap();
        assert!(
            !fs::read(dir.join("session.dpapi"))
                .unwrap()
                .windows(12)
                .any(|w| w == b"not-a-secret")
        );
        assert_eq!(s.header(), Session::load(&dir).unwrap().unwrap().header());
        Session::clear(&dir).unwrap();
        assert!(Session::load(&dir).unwrap().is_none());
        fs::remove_dir(dir).unwrap();
    }
}
