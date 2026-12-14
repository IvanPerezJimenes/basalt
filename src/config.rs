use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::db::DEFAULT_MAX_ROWS;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionCfg {
    pub name: String,
    pub url: String,
    /// Name of the environment variable that holds the password, e.g. `PGPASSWORD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_env: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub connections: Vec<ConnectionCfg>,
    #[serde(default = "default_max_rows")]
    pub max_rows: usize,
    #[serde(default = "default_safe_mode")]
    pub safe_mode: bool,
    #[serde(default)]
    pub last_connection: Option<String>,
}

fn default_max_rows() -> usize {
    DEFAULT_MAX_ROWS
}

fn default_safe_mode() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            connections: Vec::new(),
            max_rows: DEFAULT_MAX_ROWS,
            safe_mode: true,
            last_connection: None,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::path();
        if path.exists() {
            restrict_permissions(&path);
        }
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|err| {
                eprintln!("basalt: configuración inválida en {}: {err}", path.display());
                Config::default()
            }),
            Err(_) => Config::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .with_context(|| format!("no se pudo crear {}", dir.display()))?;
        }
        let text = toml::to_string_pretty(self).context("no se pudo serializar la configuración")?;
        fs::write(&path, text).with_context(|| format!("no se pudo escribir {}", path.display()))?;
        restrict_permissions(&path);
        Ok(())
    }

    pub fn find(&self, name: &str) -> Option<&ConnectionCfg> {
        self.connections.iter().find(|c| c.name == name)
    }

    pub fn upsert(&mut self, cfg: ConnectionCfg) {
        if let Some(existing) = self.connections.iter_mut().find(|c| c.name == cfg.name) {
            *existing = cfg;
        } else {
            self.connections.push(cfg);
            self.connections.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.connections.retain(|c| c.name != name);
        if self.last_connection.as_deref() == Some(name) {
            self.last_connection = None;
        }
    }
}

fn restrict_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
        .join("basalt")
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local").join("share"))
        .join("basalt")
}

/// Resolve the final URL for a saved connection, injecting a password read from
/// the environment when `password_env` is set and the URL has none yet.
pub fn resolve_url(cfg: &ConnectionCfg) -> String {
    let env_name = match &cfg.password_env {
        Some(name) if !name.trim().is_empty() => name.trim(),
        _ => return cfg.url.clone(),
    };
    let password = match std::env::var(env_name) {
        Ok(p) => p,
        Err(_) => return cfg.url.clone(),
    };
    inject_password(&cfg.url, &password)
}

pub fn inject_password(url: &str, password: &str) -> String {
    let mut parsed = match url::Url::parse(url) {
        Ok(u) => u,
        Err(_) => return url.to_string(),
    };
    if !matches!(parsed.scheme(), "postgres" | "postgresql" | "mysql" | "mariadb") {
        return url.to_string();
    }
    if parsed.password().is_some() {
        return url.to_string();
    }
    if parsed.username().is_empty() {
        parsed.set_username("postgres").ok();
    }
    if parsed.set_password(Some(password)).is_ok() {
        parsed.to_string()
    } else {
        url.to_string()
    }
}

/// Hide credentials before showing a URL in the UI.
pub fn redact_url(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            if u.password().is_some() {
                u.set_password(Some("***")).ok();
            }
            let mut s = u.to_string();
            if s.ends_with('/') && !url.ends_with('/') {
                s.pop();
            }
            s
        }
        Err(_) => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_credentials() {
        assert_eq!(
            redact_url("postgres://user:secret@127.0.0.1:5432/db"),
            "postgres://user:***@127.0.0.1:5432/db"
        );
        assert_eq!(redact_url("sqlite:///tmp/a.db"), "sqlite:///tmp/a.db");
    }

    #[test]
    fn injects_password_into_url() {
        let url = inject_password("postgres://user@127.0.0.1:5432/db", "p@ss word");
        assert!(url.contains("p%40ss"), "{url}");
        assert!(url.contains("user:"), "{url}");
        // Existing passwords are never overwritten.
        let original = "postgres://user:keep@127.0.0.1/db";
        assert_eq!(inject_password(original, "new"), original);
    }

    #[test]
    fn serializes_and_parses_config() {
        let mut cfg = Config::default();
        cfg.upsert(ConnectionCfg {
            name: "local".into(),
            url: "sqlite:///tmp/x.db".into(),
            password_env: Some("PGPASSWORD".into()),
        });
        let text = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&text).unwrap();
        assert_eq!(parsed.connections[0].name, "local");
        assert_eq!(parsed.max_rows, DEFAULT_MAX_ROWS);
        assert!(parsed.safe_mode);
    }
}
