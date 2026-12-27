use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn data_dir() -> Result<PathBuf> {
    // Deliberately separate from the older app and any browser profiles.
    let path =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Local app data unavailable")?)
            .join("PearLiteNative");
    fs::create_dir_all(&path)?;
    Ok(path)
}

pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension("new");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)?;
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Theme {
    pub name: String,
    pub background: String,
    pub surface: String,
    pub text: String,
    pub accent: String,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            name: "Graphite".into(),
            background: "#111214".into(),
            surface: "#191b1e".into(),
            text: "#f2f3f5".into(),
            accent: "#c1e893".into(),
        }
    }
}

impl Theme {
    pub fn colors(&self) -> Result<[u32; 4]> {
        let mut out = [0; 4];
        for (dest, color) in
            out.iter_mut()
                .zip([&self.background, &self.surface, &self.text, &self.accent])
        {
            let hex = color.strip_prefix('#').context("Expected #RRGGBB")?;
            ensure!(
                hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                "Expected #RRGGBB"
            );
            *dest = u32::from_str_radix(hex, 16)?;
        }
        Ok(out)
    }
    fn valid(&self) -> bool {
        !self.name.trim().is_empty() && self.name.len() <= 80 && self.colors().is_ok()
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Homepage {
    Library,
    #[default]
    #[serde(other)]
    Home,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Window {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub homepage: Homepage,
    pub volume: u8,
    pub volume_step: u8,
    pub autoplay: bool,
    pub repeat: Repeat,
    pub shuffle: bool,
    pub window: Option<Window>,
    pub themes: Vec<Theme>,
    pub theme: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            homepage: Homepage::Home,
            volume: 65,
            volume_step: 1,
            autoplay: true,
            repeat: Repeat::Off,
            shuffle: false,
            window: None,
            themes: vec![],
            theme: None,
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("settings.json");
        if !path.exists() {
            return Ok(Self::default());
        }
        let mut cfg: Self = serde_json::from_slice(&fs::read(&path)?)?;
        cfg.volume = cfg.volume.min(100);
        cfg.volume_step = cfg.volume_step.clamp(1, 10);
        cfg.themes.retain(Theme::valid);
        if cfg.active().is_none() {
            cfg.theme = None
        }
        cfg.window = cfg.window.filter(|w| {
            (400..=16384).contains(&w.width)
                && (300..=16384).contains(&w.height)
                && w.x.unsigned_abs() < 100_000
                && w.y.unsigned_abs() < 100_000
        });
        Ok(cfg)
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        replace(
            &dir.join("settings.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }
    pub fn import(&mut self, data: &[u8]) -> Result<()> {
        let theme: Theme = serde_json::from_slice(data).context("Invalid theme JSON")?;
        ensure!(theme.valid(), "Use a name and four #RRGGBB colors");
        self.themes.retain(|t| t.name != theme.name);
        self.theme = Some(theme.name.clone());
        self.themes.push(theme);
        Ok(())
    }
    pub fn active(&self) -> Option<&Theme> {
        self.themes
            .iter()
            .find(|t| Some(&t.name) == self.theme.as_ref())
    }
    pub fn remove(&mut self, name: &str) {
        self.themes.retain(|t| t.name != name);
        if self.theme.as_deref() == Some(name) {
            self.theme = None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn homepage_is_optional_and_round_trips() {
        let mut cfg: Settings = serde_json::from_str(r#"{"volume":42}"#).unwrap();
        assert_eq!(cfg.homepage, Homepage::Home);
        cfg.homepage = Homepage::Library;
        let saved = serde_json::to_vec(&cfg).unwrap();
        let restored: Settings = serde_json::from_slice(&saved).unwrap();
        assert_eq!(restored.homepage, Homepage::Library);
        assert_eq!(restored.volume, 42);
    }

    #[test]
    fn theme_validation_and_persistence() {
        let dir = std::env::temp_dir().join(format!("pear-conf-{}", fastrand::u64(..)));
        fs::create_dir(&dir).unwrap();
        let mut s = Settings::load(&dir).unwrap();
        assert_eq!(s.volume_step, 1);
        s.import(include_bytes!("../examples/mist.json")).unwrap();
        assert_eq!(s.active().unwrap().colors().unwrap()[3], 0x91c8fc);
        assert!(s.import(b"{}").is_err());
        s.volume_step = 0;
        s.save(&dir).unwrap();
        let mut s = Settings::load(&dir).unwrap();
        assert_eq!(s.volume_step, 1);
        assert_eq!(s.active().unwrap().name, "Mist");
        s.remove("Mist");
        assert!(s.active().is_none());
        s.save(&dir).unwrap();
        fs::write(dir.join("settings.json"), "{broken").unwrap();
        assert!(Settings::load(&dir).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn bad_hex_is_rejected() {
        assert!(
            Theme {
                background: "#123x56".into(),
                ..Theme::default()
            }
            .colors()
            .is_err()
        );
    }
}
