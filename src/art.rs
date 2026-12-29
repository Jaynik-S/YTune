use crate::{api::parse::valid_art, net};
use anyhow::Result;
use image::{ImageReader, Limits};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender},
    },
    thread,
    time::Instant,
};

const DISK_LIMIT: u64 = 64 * 1024 * 1024;
const MEMORY_LIMIT: usize = 8 * 1024 * 1024;
const MAX_INPUT: u64 = 2 * 1024 * 1024;

pub struct Bitmap {
    pub width: i32,
    pub pixels: Vec<u8>,
}

fn decode(bytes: &[u8], size: u32) -> Result<Bitmap> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(20 * 1024 * 1024);
    reader.limits(limits);
    let im = reader.decode()?;
    let side = im.width().min(im.height());
    anyhow::ensure!(side > 0, "Empty image");
    let target = size.min(side);
    let square = im.crop_imm(
        (im.width() - side) / 2,
        (im.height() - side) / 2,
        side,
        side,
    );
    let mut pixels = square
        .thumbnail_exact(target, target)
        .into_rgba8()
        .into_raw();
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        p[3] = 0; // GDI BGRX, including unscaled artwork on translucent windows.
    }
    Ok(Bitmap {
        width: target as i32,
        pixels,
    })
}

fn trim(dir: &Path, limit: u64) -> Result<u64> {
    let mut files = Vec::new();
    let mut total = 0;
    for file in fs::read_dir(dir)?.flatten() {
        let p = file.path();
        if p.extension().is_none_or(|e| e != "art") {
            continue;
        }
        if let Ok(meta) = file.metadata() {
            total += meta.len();
            files.push((meta.modified().ok(), p, meta.len()));
        }
    }
    files.sort_unstable();
    for (_, p, size) in files {
        if total <= limit {
            break;
        }
        if fs::remove_file(p).is_ok() {
            total -= size
        }
    }
    Ok(total)
}

type Key = (String, u32);
pub struct Loaded(Key, Option<Bitmap>);

fn fetch(agent: &ureq::Agent, dir: &Path, used: &Mutex<Option<u64>>, key: &Key) -> Result<Bitmap> {
    let (url, size) = key;
    let path = dir.join(format!("{:x}.art", Sha256::digest(url)));
    if path.metadata().is_ok_and(|m| m.len() <= MAX_INPUT)
        && let Ok(bytes) = fs::read(&path)
        && let Ok(b) = decode(&bytes, *size)
    {
        return Ok(b);
    }
    let bytes = agent
        .get(url)
        .call()?
        .into_body()
        .with_config()
        .limit(MAX_INPUT)
        .read_to_vec()?;
    let b = decode(&bytes, *size)?;
    if let Ok(mut state) = used.lock() {
        let total = state.get_or_insert_with(|| {
            let _ = fs::create_dir_all(dir);
            trim(dir, DISK_LIMIT).unwrap_or(0)
        });
        if *total + bytes.len() as u64 > DISK_LIMIT {
            *total = trim(dir, DISK_LIMIT * 3 / 4).unwrap_or(DISK_LIMIT);
        }
        if *total + bytes.len() as u64 <= DISK_LIMIT && fs::write(path, &bytes).is_ok() {
            *total += bytes.len() as u64
        }
    }
    Ok(b)
}

pub struct Art {
    tx: SyncSender<Key>,
    pending: HashSet<Key>,
    cache: VecDeque<(Key, Bitmap)>,
    failed: VecDeque<(Key, Instant)>,
    bytes: usize,
}
impl Art {
    pub fn new(root: PathBuf, send: impl Fn(Loaded) + Send + Clone + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Key>(24);
        let dir = root.join("artwork");
        let rx = Arc::new(Mutex::new(rx));
        let used = Arc::new(Mutex::new(None));
        let agent = net::agent(10, 2);
        for _ in 0..3 {
            let (rx, dir, used, agent, send) = (
                rx.clone(),
                dir.clone(),
                used.clone(),
                agent.clone(),
                send.clone(),
            );
            thread::spawn(move || {
                loop {
                    let job = rx.lock().unwrap().recv();
                    let Ok(key) = job else { break };
                    let image = fetch(&agent, &dir, &used, &key).ok();
                    send(Loaded(key, image))
                }
            });
        }
        Self {
            tx,
            pending: HashSet::new(),
            cache: VecDeque::new(),
            failed: VecDeque::new(),
            bytes: 0,
        }
    }
    pub fn get(&mut self, url: &str, size: u32) -> Option<&Bitmap> {
        if !valid_art(url) {
            return None;
        }
        if let Some(i) = self
            .cache
            .iter()
            .position(|((u, s), _)| u == url && *s >= size)
        {
            let entry = self.cache.remove(i)?;
            self.cache.push_front(entry);
            return self.cache.front().map(|(_, b)| b);
        }
        let key = (url.into(), size);
        if self.pending.len() < 24
            && !self.pending.contains(&key)
            && !self
                .failed
                .iter()
                .any(|(k, t)| *k == key && t.elapsed().as_secs() < 90)
            && self.tx.try_send(key.clone()).is_ok()
        {
            self.pending.insert(key);
        }
        None
    }
    pub fn received(&mut self, Loaded(k, b): Loaded) {
        self.pending.remove(&k);
        if let Some(b) = b {
            self.bytes += b.pixels.len();
            self.cache.push_front((k, b));
            while self.bytes > MEMORY_LIMIT || self.cache.len() > 144 {
                if let Some((_, old)) = self.cache.pop_back() {
                    self.bytes -= old.pixels.len()
                }
            }
        } else {
            self.failed.push_front((k, Instant::now()));
            self.failed.truncate(80)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eviction_only_removes_cached_art() {
        let dir = std::env::temp_dir().join(format!("ytune-art-{}", fastrand::u64(..)));
        fs::create_dir(&dir).unwrap();
        for name in ["a.art", "b.art", "other.json"] {
            fs::write(dir.join(name), [0; 12]).unwrap()
        }
        assert_eq!(trim(&dir, 13).unwrap(), 12);
        assert!(dir.join("other.json").is_file());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn pixel_budget() {
        let mut cache = Art::new(
            std::env::temp_dir().join(format!("ytune-mem-{}", fastrand::u64(..))),
            |_| {},
        );
        for i in 0..100 {
            cache.received(Loaded(
                (i.to_string(), 160),
                Some(Bitmap {
                    width: 160,
                    pixels: vec![0; 160 * 160 * 4],
                }),
            ));
        }
        assert!(cache.bytes <= MEMORY_LIMIT);
        assert_eq!(cache.cache.front().unwrap().0.0, "99");
    }
}
