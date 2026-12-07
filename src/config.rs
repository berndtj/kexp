//! User settings persisted as JSON under $XDG_CONFIG_HOME/kexp/.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::APP_ID;

fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var).filter(|v| !v.is_empty()) {
        Some(base) => PathBuf::from(base),
        None => home().join(fallback),
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn config_home() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config")
}

pub fn config_dir() -> PathBuf {
    config_home().join(APP_ID)
}

pub fn cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", ".cache").join(APP_ID)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Key into player::STREAMS.
    pub quality: String,
    /// 0-100.
    pub volume: i32,
    pub muted: bool,
    /// Start playing when the app launches.
    pub autoplay: bool,
    /// Tray bars move with the music.
    pub animate_icon: bool,
    pub notifications: bool,
    /// Key into player::SOUNDS.
    pub sound: String,
    /// Even out loudness between live and archive.
    pub leveling: bool,
    /// Audio output device key; "" = system default.
    pub output: String,
    #[serde(skip)]
    pub path: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            quality: "high".into(),
            volume: 80,
            muted: false,
            autoplay: false,
            animate_icon: true,
            notifications: true,
            sound: "normal".into(),
            leveling: true,
            output: String::new(),
            path: config_dir().join("config.json"),
        }
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Config {
        let path = path.map(Path::to_path_buf).unwrap_or_else(|| config_dir().join("config.json"));
        let config = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Config>(&text).unwrap_or_else(|err| {
                log::warn!("ignoring unreadable config {}: {err}", path.display());
                Config::default()
            }),
            Err(err) => {
                if err.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("ignoring unreadable config {}: {err}", path.display());
                }
                Config::default()
            }
        };
        Config { path, ..config }
    }

    /// Change fields and save, skipping the write when nothing changed.
    pub fn update(&mut self, change: impl FnOnce(&mut Config)) {
        let before = self.clone();
        change(self);
        if *self != before {
            self.save();
        }
    }

    pub fn save(&self) {
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.path.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_string_pretty(self)? + "\n")?;
            std::fs::rename(&tmp, &self.path)
        })();
        if let Err(err) = result {
            log::warn!("could not save {}: {err}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kexp-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn defaults_when_missing() {
        let cfg = Config::load(Some(&tmp("missing").join("config.json")));
        assert_eq!((cfg.quality.as_str(), cfg.volume, cfg.autoplay), ("high", 80, false));
    }

    #[test]
    fn round_trip() {
        let path = tmp("round").join("sub").join("config.json");
        let mut cfg = Config::load(Some(&path));
        cfg.volume = 25;
        cfg.save();
        assert_eq!(Config::load(Some(&path)).volume, 25);
    }

    #[test]
    fn ignores_unknown_and_corrupt() {
        let dir = tmp("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"volume": 50, "bogus": 1}"#).unwrap();
        assert_eq!(Config::load(Some(&path)).volume, 50);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Config::load(Some(&path)).volume, 80);
    }
}
