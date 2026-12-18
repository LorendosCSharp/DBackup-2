use serde::Deserialize;
use std::{fs, path::PathBuf};

use crate::core::error::ConfigError;

#[derive(Debug, Deserialize)]
pub struct Settings {
    pub config_path: PathBuf,
    pub temp_archive_path: PathBuf,
    pub local_backups_path: PathBuf,
    pub compression_magnitude: u32,
    #[serde(default = "default_cron")]
    pub cron: String,
}

fn default_cron() -> String {
    "0 0 * * *".into()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_cron_defaults_to_midnight_when_omitted() {
        let settings: Settings = serde_saphyr::from_str(
            "config_path: configs\ntemp_archive_path: archives\nlocal_backups_path: local\ncompression_magnitude: 1\n",
        )
        .unwrap();

        assert_eq!(settings.cron, "0 0 * * *");
    }
}
