//! Short-lived yt-dlp jobs. URLs and sign-in headers never enter logs or settings.
use crate::{
    api,
    auth::{Session, now},
    net,
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    env, fs,
    io::{Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::null,
    thread,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{JobObjects::*, Threading::*},
};

const BEST: &str = "ba[protocol=https][abr>=200]/ba[protocol=https][ext=m4a]/ba[protocol=https]";
const AAC: &str = "ba[protocol=https][ext=m4a]";
const CACHE_LIMIT: usize = 32;
const MAX_AGE: u64 = 30 * 60;

pub fn locate(dir: &Path) -> Option<PathBuf> {
    let exe = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned));
    let path = env::var_os("PATH").unwrap_or_default();
    std::iter::once(dir.to_owned())
        .chain(exe)
        .chain(env::split_paths(&path))
        .filter(|d| d.is_absolute())
        .flat_map(|d| [d.join("yt-dlp.exe"), d.join("yt-dlp_arm64.exe")])
        .find(|p| p.is_file())
}

pub fn update(dir: &Path) -> Result<()> {
    let asset = if cfg!(target_arch = "aarch64") {
        "yt-dlp_arm64.exe"
    } else if cfg!(target_arch = "x86") {
        "yt-dlp_x86.exe"
    } else {
        "yt-dlp.exe"
    };
    let http = net::agent(100, 6);
    let base = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
    let sums = http
        .get(format!("{base}/SHA2-256SUMS"))
        .call()?
        .into_body()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()?;
    let expected = sums
        .lines()
        .find_map(|l| {
            let mut parts = l.split_whitespace();
            let hash = parts.next()?;
            (parts.next()?.trim_start_matches('*') == asset).then_some(hash)
        })
        .context("Missing release checksum")?;
    let temp = dir.join("yt-dlp.part");
    let download = || -> Result<()> {
        let mut stream = http
            .get(format!("{base}/{asset}"))
            .call()?
            .into_body()
            .into_reader()
            .take(80 * 1024 * 1024);
        let mut hash = Sha256::new();
        let mut buf = [0u8; 32768];
        let mut f = fs::File::create(&temp)?;
        loop {
            let n = stream.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            f.write_all(&buf[..n])?;
        }
        drop(f);
        ensure!(
            format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected),
            "Download checksum mismatch"
        );
        fs::rename(&temp, dir.join("yt-dlp.exe"))?;
        Ok(())
    };
    let result = download();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[derive(Clone)]
pub struct Stream {
    pub url: String,
    pub quality: String,
    expires: u64,
}

fn quality(codec: &str, rate: &str) -> String {
    let name = match codec.split('.').next() {
        Some("mp4a" | "aac") => "AAC",
        Some("opus") => "Opus",
        Some("vorbis") => "Vorbis",
        _ => "Audio",
    };
    match rate.parse::<f64>() {
        Ok(n) if (1.0..=10000.0).contains(&n) => format!("{name} · {n:.0} kbps"),
        _ if name == "Audio" => "Quality unavailable".into(),
        _ => format!("{name} · Bitrate unavailable"),
    }
}

impl Stream {
    #[cfg(test)]
    pub(crate) fn fixture(url: String) -> Self {
        Self {
            url,
            quality: "AAC · Test signal".into(),
            expires: now() + 60,
        }
    }
    fn parse(output: &str, time: u64) -> Result<Self> {
        ensure!(!output.contains(['\n', '\r']), "Unexpected resolver output");
        let mut fields = output.split('\t');
        let url = fields.next().unwrap_or_default();
        let codec = fields.next().unwrap_or_default();
        let rate = fields.next().unwrap_or_default();
        ensure!(fields.next().is_none(), "Unexpected resolver output");
        let (host, _) = url
            .strip_prefix("https://")
            .and_then(|s| s.split_once('/'))
            .context("No direct audio stream")?;
        ensure!(
            host.ends_with(".googlevideo.com")
                && host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
            "Unexpected stream address"
        );
        let expires = url
            .split(['?', '&'])
            .find_map(|p| p.strip_prefix("expire=")?.parse::<u64>().ok())
            .map(|t| t.saturating_sub(90))
            .unwrap_or(time + 180)
            .min(time + MAX_AGE);
        ensure!(expires > time, "Stream expired. Try again.");
        Ok(Self {
            url: url.into(),
            quality: quality(codec, rate),
            expires,
        })
    }
}
#[derive(Default)]
pub struct Cache(VecDeque<(String, Stream)>);
impl Cache {
    pub fn get(&mut self, id: &str) -> Option<Stream> {
        let now = now();
        self.0.retain(|(_, s)| s.expires > now);
        self.0.iter().find(|(k, _)| k == id).map(|(_, s)| s.clone())
    }
    pub fn forget(&mut self, id: &str) {
        self.0.retain(|(k, _)| k != id)
    }
    pub fn insert(&mut self, id: String, stream: Stream) {
        self.forget(&id);
        self.0.push_front((id, stream));
        self.0.truncate(CACHE_LIMIT);
    }
}

fn handle(raw: HANDLE) -> Result<OwnedHandle> {
    if raw.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}
pub struct Cancel(OwnedHandle);
impl Cancel {
    pub fn new() -> Result<Self> {
        Ok(Self(handle(unsafe { CreateEventW(null(), 1, 0, null()) })?))
    }
    pub fn signal(&self) {
        unsafe {
            SetEvent(self.0.as_raw_handle());
        }
    }
}

// Closing the job kills the resolver and any helper it launched, even on app exit.
fn job() -> Result<OwnedHandle> {
    let h = handle(unsafe { CreateJobObjectW(null(), null()) })?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            h.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(h)
}

fn config_input(session: &Session) -> String {
    // yt-dlp parses config stdin using shlex. The URL uses youtube.com so the
    // resolver scopes this cookie jar to YouTube and its subdomains.
    format!(
        "--add-headers 'Cookie:{}'\n",
        session.header().replace('\'', "'\\''")
    )
}

// Never surface raw stderr: extractor diagnostics can contain signed URLs,
// file paths and authentication data. Keep actionable failure classes only.
fn diagnostic(bytes: &[u8]) -> &'static str {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if text.contains("sign in") || text.contains("cookies are no longer valid") {
        "YouTube needs sign-in. Import fresh cookies in Settings."
    } else if text.contains("javascript runtime") || text.contains("challenge solving") {
        "Check Deno on PATH and update yt-dlp in Settings."
    } else if text.contains("not available in your country") {
        "This song is unavailable in your region."
    } else if text.contains("unavailable") || text.contains("private video") {
        "This song is unavailable. Try another track."
    } else {
        "No audio stream. Update yt-dlp, check Deno or refresh your cookies."
    }
}

pub fn resolve(
    dir: &Path,
    id: &str,
    session: Option<&Session>,
    aac: bool,
    cancel: &Cancel,
) -> Result<Stream> {
    ensure!(api::valid_id(id), "Invalid track identifier");
    let bin = locate(dir).context("Install yt-dlp in Settings to play music.")?;
    let mut cmd = Command::new(bin);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .args([
            "--ignore-config",
            "--no-plugin-dirs",
            "--no-cache-dir",
            "--no-playlist",
            "--simulate",
            "--no-warnings",
            "--socket-timeout",
            "10",
            "--retries",
            "1",
            "--extractor-retries",
            "1",
            "-f",
            if aac { AAC } else { BEST },
            "--print",
            // Every selected format is audio-only, so total bitrate is a
            // useful fallback when the extractor omits the audio bitrate.
            "%(url)s\t%(acodec)s\t%(abr,tbr)s",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if session.is_some() {
        cmd.args(["--config-locations", "-"]).stdin(Stdio::piped());
    }
    cmd.arg(format!("https://youtube.com/watch?v={id}"));
    let job = job()?;
    let mut child = cmd.spawn().context("Could not start yt-dlp")?;
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        let _ = child.kill();
        let _ = child.wait();
        bail!("Windows could not isolate yt-dlp")
    }
    if let (Some(session), Some(mut pipe)) = (session, child.stdin.take()) {
        let data = config_input(session);
        thread::spawn(move || {
            let _ = pipe.write_all(data.as_bytes());
        });
    }
    let output = child.stdout.take().context("Missing yt-dlp output")?;
    let stderr = child.stderr.take().context("Missing yt-dlp status")?;
    let reason = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.take(65536).read_to_end(&mut bytes);
        diagnostic(&bytes)
    });
    let reader = thread::spawn(move || {
        let mut s = String::new();
        output.take(65536).read_to_string(&mut s).map(|_| s)
    });
    let handles = [child.as_raw_handle(), cancel.0.as_raw_handle()];
    let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 45000) };
    drop(job);
    let status = child.wait()?;
    match result {
        WAIT_TIMEOUT => bail!("yt-dlp timed out. Check your connection and try again."),
        WAIT_OBJECT_0 => (),
        _ => bail!("Cancelled"),
    }
    let message = reason.join().unwrap_or("yt-dlp stopped unexpectedly");
    ensure!(status.success(), "{message}");
    let output = reader
        .join()
        .map_err(|_| anyhow::anyhow!("yt-dlp stopped unexpectedly"))??;
    Stream::parse(output.trim(), now())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quality_stays_with_the_cached_stream_and_omits_untrusted_fields() {
        let url = "https://abc.googlevideo.com/videoplayback?x=1";
        let stream = Stream::parse(&format!("{url}\tmp4a.40.2\t255.8"), now()).unwrap();
        assert_eq!(stream.url, url);
        let mut cache = Cache::default();
        cache.insert("a".into(), stream);
        let next = Stream::parse(&format!("{url}\topus\t130"), now()).unwrap();
        cache.insert("b".into(), next);
        assert_eq!(cache.get("a").unwrap().quality, "AAC · 256 kbps");
        assert_eq!(cache.get("b").unwrap().quality, "Opus · 130 kbps");
        assert_eq!(quality("unknown-secret", "NaN"), "Quality unavailable");
        assert_eq!(quality("opus", "NA"), "Opus · Bitrate unavailable");
        assert!(Stream::parse(&format!("{url}\topus\t130\n{url}"), now()).is_err());
    }
    #[test]
    fn bounded_cache_and_expiry_margin() {
        let now = now();
        let url = format!(
            "https://abc.googlevideo.com/videoplayback?x=1&expire={}",
            now + 200
        );
        let s = Stream::parse(&url, now).unwrap();
        assert_eq!(s.expires, now + 110);
        assert!(Stream::parse(&url, now + 150).is_err());
        assert!(Stream::parse("https://example.com/v", now).is_err());
        let mut cache = Cache::default();
        let long = format!("https://abc.googlevideo.com/v?expire={}", now + 7200);
        assert_eq!(Stream::parse(&long, now).unwrap().expires, now + 1800);
        assert_eq!(
            Stream::parse("https://abc.googlevideo.com/v", now)
                .unwrap()
                .expires,
            now + 180
        );
        for i in 0..=CACHE_LIMIT {
            cache.insert(i.to_string(), s.clone())
        }
        assert!(cache.get("0").is_none());
        assert!(cache.get("1").is_some());
        assert!(cache.get(&CACHE_LIMIT.to_string()).is_some());
    }
    #[test]
    fn stdin_escapes_quotes() {
        let s = Session::parse("SAPISID=test'quoted").unwrap();
        assert_eq!(
            config_input(&s),
            "--add-headers 'Cookie:SAPISID=test'\\''quoted'\n"
        );
    }
    #[test]
    fn sign_in_errors_are_actionable_and_redacted() {
        let msg = diagnostic(b"Sign in to confirm you're not a bot. https://host/?secret=123");
        assert!(msg.contains("Settings"));
        assert!(!msg.contains("secret"));
    }
    #[test]
    #[ignore = "downloads the official yt-dlp release to an isolated temporary directory"]
    fn update_install() {
        let dir = env::temp_dir().join(format!("ytune-update-{}", fastrand::u64(..)));
        fs::create_dir(&dir).unwrap();
        update(&dir).unwrap();
        assert_eq!(locate(&dir), Some(dir.join("yt-dlp.exe")));
        assert!(fs::metadata(dir.join("yt-dlp.exe")).unwrap().len() > 1_000_000);
        fs::remove_dir_all(dir).unwrap();
    }
}
