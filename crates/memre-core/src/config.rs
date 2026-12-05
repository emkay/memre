use crate::similarity::Params;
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
    /// Graph tuning (`[similarity]`); unset fields keep their defaults.
    pub similarity: Params,
}

impl Default for Config {
    fn default() -> Self {
        Self { notes_dir: PathBuf::from("~/notes"), port: 7878, similarity: Params::default() }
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
                let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
                Config::from_toml(&text).with_context(|| format!("in {}", p.display()))?
            }
            _ => Config::default(),
        };
        if let Ok(dir) = std::env::var("MEMRE_DIR") {
            cfg.notes_dir = PathBuf::from(dir);
        }
        cfg.notes_dir = expand_tilde(&cfg.notes_dir);
        Ok(cfg)
    }

    pub fn from_toml(text: &str) -> Result<Self> {
        let cfg: Config = toml::from_str(text)?;
        cfg.similarity.validate()?;
        Ok(cfg)
    }
}

pub fn expand_tilde(p: &Path) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| p.to_path_buf()),
        Err(_) => p.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_section_is_optional_and_partial() {
        assert_eq!(Config::from_toml("").unwrap().similarity, Params::default());
        let cfg = Config::from_toml("[similarity]\nmin_score = 0.05\n").unwrap();
        assert_eq!(cfg.similarity.min_score, 0.05);
        assert_eq!(cfg.similarity.max_neighbors, Params::default().max_neighbors);
    }

    #[test]
    fn bad_similarity_settings_are_errors() {
        let err = |t: &str| format!("{:#}", Config::from_toml(t).unwrap_err());
        assert!(err("[similarity]\nmin_score = 1.5\n").contains("min_score must be between 0 and 1"));
        assert!(err("[similarity]\ntag_weight = -0.1\n").contains("tag_weight"));
        // A typo isn't silently ignored.
        assert!(err("[similarity]\nmin_scroe = 0.1\n").contains("min_scroe"));
    }
}
