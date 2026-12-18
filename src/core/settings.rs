use serde::Deserialize;
use std::{fs, path::PathBuf};

use crate::core::error::ConfigError;

#[derive(Debug, Deserialize)]
pub struct Settings {
    pub config_path: PathBuf,
    pub temp_archive_path: PathBuf,
    pub local_backups_path: PathBuf,
    pub compression_magnitude: u32,
}

impl Settings {
    pub fn read() -> Result<Self, ConfigError> {
        let settings_raw =
            fs::read_to_string("settings.yaml").map_err(|source| ConfigError::FileRead {
                path: "settings.yaml".into(),
                source: source,
            })?;

        let settings: Settings =
            serde_saphyr::from_str(&settings_raw).map_err(|e| ConfigError::YamlParse {
                path: "settings.yaml".into(),
                message: e.to_string(),
            })?;

        fs::create_dir_all(&settings.temp_archive_path)
            .map_err(|source| ConfigError::DirectoryRead(source))?;
        Ok(settings)
    }
}
