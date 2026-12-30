//! Where course-forge keeps its files, and the settings you can edit.
//!
//! Settings live in `config.json` in the user's config folder. It is read every
//! time a program starts, so you can change it after installing without
//! rebuilding anything.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::{fs, io};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not determine a home directory for this user")]
    NoHomeDirectory,
    #[error("could not create {path}: {source}")]
    CreateDir { path: PathBuf, source: io::Error },
    #[error("could not read or write {path}: {source}")]
    File { path: PathBuf, source: io::Error },
    #[error("{path} is not a valid config file: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("{path}: web.port must be between 1 and 65535")]
    ZeroPort { path: PathBuf },
}

/// Everything a user can change. Any setting left out keeps its default.
///
/// Unknown keys are rejected on purpose: a typo such as `"prot"` should be
/// reported, not silently ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub web: WebSettings,
    pub anki: AnkiSettings,
    pub ollama: OllamaSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebSettings {
    /// Port for the web UI. It only ever listens on this computer.
    pub port: u16,
}

impl Default for WebSettings {
    fn default() -> Self {
        Self { port: 3000 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OllamaSettings {
    /// Set to `false` to save attempts without asking a model.
    pub enabled: bool,
    /// Where Ollama is listening. Your attempts are sent to this address.
    pub url: String,
    /// Any model you have pulled with `ollama pull`.
    pub model: String,
}

impl Default for OllamaSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            url: "http://127.0.0.1:11434".into(),
            model: "gemma4:12b".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnkiSettings {
    /// Where the AnkiConnect add-on is listening.
    pub url: String,
}

impl Default for AnkiSettings {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:8765".into(),
        }
    }
}

/// The two folders course-forge writes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    config_dir: PathBuf,
    data_dir: PathBuf,
}

impl AppPaths {
    /// Platform default locations. Does not touch the filesystem.
    ///
    /// Data uses the *local* data directory so that on Windows the SQLite
    /// database is not placed in the roaming profile.
    pub fn discover() -> Result<Self, ConfigError> {
        let dirs = ProjectDirs::from("", "", "course-forge").ok_or(ConfigError::NoHomeDirectory)?;
        Ok(Self::new(dirs.config_dir(), dirs.data_local_dir()))
    }

    /// The locations to actually use: `COURSE_FORGE_HOME` if it is set,
    /// otherwise the platform defaults. The CLI and web UI both call this, so
    /// they always agree on where the data is.
    pub fn from_env() -> Result<Self, ConfigError> {
        match std::env::var_os("COURSE_FORGE_HOME").filter(|v| !v.is_empty()) {
            Some(home) => {
                let home = PathBuf::from(home);
                Ok(Self::new(home.join("config"), home.join("data")))
            }
            None => Self::discover(),
        }
    }

    /// Explicit locations, for tests or a user override.
    pub fn new(config_dir: impl AsRef<Path>, data_dir: impl AsRef<Path>) -> Self {
        Self {
            config_dir: config_dir.as_ref().to_path_buf(),
            data_dir: data_dir.as_ref().to_path_buf(),
        }
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }

    pub fn database_file(&self) -> PathBuf {
        self.data_dir.join("course-forge.db")
    }

    pub fn packs_dir(&self) -> PathBuf {
        self.data_dir.join("packs")
    }

    /// Create the directories. Safe to call repeatedly.
    pub fn ensure_dirs(&self) -> Result<(), ConfigError> {
        for dir in [
            self.config_dir.clone(),
            self.data_dir.clone(),
            self.packs_dir(),
        ] {
            fs::create_dir_all(&dir)
                .map_err(|source| ConfigError::CreateDir { path: dir, source })?;
        }
        Ok(())
    }

    /// Read `config.json`, writing one with the defaults first if there is
    /// none, so there is always a file to open and edit.
    ///
    /// A broken file is an error. Falling back to the defaults would leave you
    /// wondering why your change did nothing.
    pub fn load_settings(&self) -> Result<Settings, ConfigError> {
        self.ensure_dirs()?;
        let path = self.config_file();
        let file_error = |source| ConfigError::File {
            path: path.clone(),
            source,
        };

        // `create_new` never overwrites a file that is already there.
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                let defaults = serde_json::to_string_pretty(&Settings::default())
                    .expect("default settings always serialize");
                writeln!(file, "{defaults}").map_err(file_error)?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(file_error(e)),
        }

        let text = fs::read_to_string(&path).map_err(file_error)?;
        // Some Windows editors add a byte-order mark.
        let settings: Settings = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|source| ConfigError::Parse {
                path: path.clone(),
                source,
            })?;
        if settings.web.port == 0 {
            return Err(ConfigError::ZeroPort { path });
        }
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cf-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn files_live_under_the_right_base() {
        let paths = AppPaths::new("cfg", "data");
        assert_eq!(paths.config_file(), Path::new("cfg").join("config.json"));
        assert_eq!(
            paths.database_file(),
            Path::new("data").join("course-forge.db")
        );
        assert_eq!(paths.packs_dir(), Path::new("data").join("packs"));
    }

    #[test]
    fn discovered_paths_are_absolute_and_app_specific() {
        let paths = AppPaths::discover().expect("test user has a home directory");
        for dir in [paths.config_dir(), paths.data_dir()] {
            assert!(dir.is_absolute(), "{dir:?}");
            assert!(
                dir.components().any(|c| c.as_os_str() == "course-forge"),
                "{dir:?}"
            );
        }
    }

    #[test]
    fn ensure_dirs_is_idempotent() {
        let root = scratch("ensure");
        let paths = AppPaths::new(root.join("cfg"), root.join("data"));
        paths.ensure_dirs().unwrap();
        paths.ensure_dirs().unwrap();
        assert!(paths.config_dir().is_dir());
        assert!(paths.packs_dir().is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ensure_dirs_reports_the_failing_path() {
        let root = scratch("blocked");
        fs::create_dir_all(&root).unwrap();
        let blocker = root.join("cfg");
        fs::write(&blocker, "a file, not a directory").unwrap();
        let err = AppPaths::new(&blocker, root.join("data"))
            .ensure_dirs()
            .unwrap_err();
        assert!(matches!(err, ConfigError::CreateDir { path, .. } if path == blocker));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn settings_are_created_then_respected() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(root.path().join("cfg"), root.path().join("data"));

        assert_eq!(paths.load_settings().unwrap(), Settings::default());
        assert!(paths.config_file().is_file());

        // An edited file wins, and settings left out keep their defaults.
        fs::write(paths.config_file(), r#"{"web":{"port":8080}}"#).unwrap();
        let settings = paths.load_settings().unwrap();
        assert_eq!(settings.web.port, 8080);
        assert_eq!(settings.anki, AnkiSettings::default());
    }

    #[test]
    fn bad_settings_are_reported_and_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(root.path(), root.path().join("data"));
        for bad in [
            "not json",
            r#"{"web":{"prot":1}}"#,
            r#"{"web":{"port":0}}"#,
            r#"{"web":{"port":70000}}"#,
        ] {
            fs::write(paths.config_file(), bad).unwrap();
            assert!(paths.load_settings().is_err(), "{bad}");
            assert_eq!(fs::read_to_string(paths.config_file()).unwrap(), bad);
        }
    }
}
