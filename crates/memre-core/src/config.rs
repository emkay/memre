use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// `~/.config/memre/config.toml`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The single directory that holds every note.
    pub notes_dir: PathBuf,
    /// Port for `memre serve`.
    pub port: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self { notes_dir: PathBuf::from("~/notes"), port: 7878 }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("memre").join("config.toml"))
    }

    /// Load the config file if there is one, then apply `MEMRE_DIR`.
    pub fn load() -> Result<Self> {
        let mut cfg = match Self::path() {
            Some(p) if p.exists() => {
                let text = std::fs::read_to_string(&p)
                    .with_context(|| format!("reading {}", p.display()))?;
                toml::from_str(&text).with_context(|| format!("parsing {}", p.display()))?
            }
            _ => Config::default(),
        };
        if let Ok(dir) = std::env::var("MEMRE_DIR") {
            cfg.notes_dir = PathBuf::from(dir);
        }
        cfg.notes_dir = expand_tilde(&cfg.notes_dir);
        Ok(cfg)
    }
}

pub fn expand_tilde(p: &Path) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| p.to_path_buf()),
        Err(_) => p.to_path_buf(),
    }
}
