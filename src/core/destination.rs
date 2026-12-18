use crate::core::{error::ConfigError, settings::Settings, target::split_archive};
use frankenstein::{
    TelegramApi, client_ureq::Bot, input_file::FileUpload, methods::SendDocumentParams,
};
use serde::{Deserialize, Serialize};
use std::{fs, process::Command};
pub trait DestinationFunctions {
    fn send(&self, settings: &Settings, files: &Vec<std::path::PathBuf>)
    -> Result<(), ConfigError>;
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", content = "config", rename_all = "snake_case")]
pub enum Destination {
    Ssh(SSHDestination),
    Local(LocalDestination),
    Telegram(TelegramDestination),
}

#[derive(Debug, Deserialize, Serialize)]
pub struct TelegramDestination {
    chat_id: i64,
    bot_keypath: String,
}

impl TelegramDestination {
    pub fn new(chat_id: i64, bot_keypath: String) -> Self {
        Self {
            chat_id,
            bot_keypath,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LocalDestination {
    destination_path: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SSHDestination {
    user: String,
    ip: String,
    port: i32,
    remote_directory: String,
}

impl Default for SSHDestination {
    fn default() -> Self {
        Self {
            user: String::new(),
            ip: String::new(),
            port: 22,
            remote_directory: String::new(),
        }
    }
}

impl Default for LocalDestination {
    fn default() -> Self {
        Self {
            destination_path: String::new(), // FIX: An empty path should not be returned as a valid default.
                                             // destination_path: std::env::temp_dir().display().to_string(),
        }
    }
}

impl Default for TelegramDestination {
    fn default() -> Self {
        Self {
            chat_id: 0,
            bot_keypath: String::new(),
        }
    }
}

// I am writting this shit while being drunk, so later me needs to check the garbage I wrote here!

// 18.12.2026 Nah I am not checking this, but the comments are funny
impl DestinationFunctions for TelegramDestination {
    fn send(
        &self,
        settings: &Settings,
        files: &Vec<std::path::PathBuf>,
    ) -> Result<(), ConfigError> {
        let mut telegram_path: std::path::PathBuf = std::path::PathBuf::new();
        telegram_path.push(&settings.temp_archive_path);
        telegram_path.push("telegram");
        let part_size: u64 = 50 * 1024 * 1024; //50 mb, max upload size for Telegram (not self hosted)
        let mut splited_file_paths: Vec<std::path::PathBuf> = Vec::new();
        let mut split_directories = Vec::new();
        let mut failures = Vec::new();
        for file in files {
            let metadata = match fs::metadata(file) {
                Ok(metadata) => metadata,
                Err(source) => {
                    failures.push(
                        ConfigError::FileRead {
                            path: file.display().to_string(),
                            source,
                        }
                        .to_string(),
                    );
                    continue;
                }
            };
            if metadata.len() <= part_size {
                splited_file_paths.push(file.to_path_buf());
                continue;
            }
            match split_archive(settings, file, &telegram_path, part_size) {
                Ok(returned_split_paths) => {
                    if let Some(file_name) = file.file_name() {
                        split_directories.push(telegram_path.join(file_name));
                    }
                    splited_file_paths.extend(returned_split_paths);
                }
                Err(error) => failures.push(error.to_string()),
            }
        }

        let keypath = &self.bot_keypath;
        match fs::read_to_string(keypath) {
            Ok(token) => {
                for splited_file in splited_file_paths {
                    let bot = Bot::new(token.trim());
                    let params = SendDocumentParams::builder()
                        .chat_id(self.chat_id)
                        .document(FileUpload::from(splited_file.clone()))
                        .build();
                    if let Err(source) = bot.send_document(&params) {
                        failures.push(
                            ConfigError::FileSend {
                                to: "Telegram".to_string(),
                                path: splited_file.display().to_string(),
                                message: source.to_string(),
                            }
                            .to_string(),
                        );
                    }
                }
            }
            Err(source) => failures.push(
                ConfigError::FileRead {
                    path: keypath.to_string(),
                    source,
                }
                .to_string(),
            ),
        }

        for directory in split_directories {
            if let Err(source) = fs::remove_dir_all(&directory) {
                if source.kind() != std::io::ErrorKind::NotFound {
                    failures.push(format!(
                        "Could not remove temporary Telegram parts '{}': {source}",
                        directory.display()
                    ));
                }
            }
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(ConfigError::BackupFailures(failures.join("; ")))
        }
    }
}

impl DestinationFunctions for SSHDestination {
    fn send(
        &self,
        _settings: &Settings,
        files: &Vec<std::path::PathBuf>,
    ) -> Result<(), ConfigError> {
        let destination_link = format!("{}@{}:{}", self.user, self.ip, self.remote_directory);

        //some checks to save compute power, maybe
        if self.remote_directory.trim().is_empty() {
            return Err(ConfigError::FileSend {
                to: destination_link,
                path: format!("{:?}", files),
                message: "Remote destination path is empty".to_string(),
            });
        }
        if files.is_empty() {
            return Err(ConfigError::FileSend {
                to: destination_link,
                path: format!("{:?}", files),
                message: "No archive files were provided".to_string(),
            });
        }

        let port = format!("ssh -p {}", self.port);

        let status = Command::new("rsync")
            .args(["-avz", "-e", &port])
            .arg("--")
            .args(files)
            .arg(&destination_link)
            .status()
            .map_err(|source| ConfigError::FileSend {
                to: destination_link.clone(),
                path: format!("{:?}", files),
                message: source.to_string(),
            })?;

        if !status.success() {
            return Err(ConfigError::FileSend {
                to: destination_link,
                path: format!("{:?}", files),
                message: format!("rsync exited while ssh copy with status: {}", status),
            });
        }
        Ok(())
    }
}

impl DestinationFunctions for LocalDestination {
    fn send(
        &self,
        _settings: &Settings,
        files: &Vec<std::path::PathBuf>,
    ) -> Result<(), ConfigError> {
        //some checks to save compute power, maybe
        if self.destination_path.trim().is_empty() {
            return Err(ConfigError::FileSend {
                to: self.destination_path.clone(),
                path: format!("{:?}", files),
                message: "Local destination path is empty".to_string(),
            });
        }
        if files.is_empty() {
            return Err(ConfigError::FileSend {
                to: self.destination_path.clone(),
                path: format!("{:?}", files),
                message: "No archive files were provided".to_string(),
            });
        }
        if let Err(source) = fs::create_dir_all(&self.destination_path) {
            return Err(ConfigError::FileCreate {
                path: self.destination_path.clone(),
                source,
            });
        }
        for file in files {
            let copied_file = std::path::Path::new(&self.destination_path)
                .join(file.file_name().unwrap_or_default());
            if copied_file.exists() {
                return Err(ConfigError::FileSend {
                    to: self.destination_path.clone(),
                    path: file.display().to_string(),
                    message: format!(
                        "refusing to overwrite existing local backup '{}'",
                        copied_file.display()
                    ),
                });
            }

            let status = Command::new("rsync")
                .args(["-avhW", "--no-compress"])
                .arg("--")
                .arg(file)
                .arg(&self.destination_path)
                .status()
                .map_err(|source| ConfigError::FileSend {
                    to: self.destination_path.clone(),
                    path: file.display().to_string(),
                    message: source.to_string(),
                })?;

            if !status.success() {
                let action_error = ConfigError::FileSend {
                    to: self.destination_path.clone(),
                    path: file.display().to_string(),
                    message: format!("rsync exited while local copy with status: {}", status),
                };
                if let Err(cleanup_error) = fs::remove_file(&copied_file) {
                    if cleanup_error.kind() != std::io::ErrorKind::NotFound {
                        return Err(ConfigError::Rollback {
                            action: action_error.to_string(),
                            cleanup: format!(
                                "could not remove partial local copy '{}': {cleanup_error}",
                                copied_file.display()
                            ),
                        });
                    }
                }
                return Err(action_error);
            }
        }
        Ok(())
    }
}

pub fn send_archieves(
    destinatnion: &Destination,
    settings: &Settings,
    files: &Vec<std::path::PathBuf>,
) -> Result<(), ConfigError> {
    match destinatnion {
        Destination::Ssh(ssh) => ssh.send(settings, files),
        Destination::Local(local) => local.send(settings, files),
        Destination::Telegram(telegram) => telegram.send(settings, files),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_settings() -> Settings {
        Settings {
            config_path: std::env::temp_dir().join("dbackup-test-config"),
            temp_archive_path: std::env::temp_dir().join("dbackup-test-archives"),
            local_backups_path: std::env::temp_dir().join("dbackup-test-local"),
            compression_magnitude: 1,
            cron: "0 0 * * *".into(),
        }
    }

    #[test]
    fn local_destination_rejects_empty_destination_path() {
        let destination = LocalDestination::default();
        let error = destination
            .send(
                &test_settings(),
                &vec![std::env::temp_dir().join("archive.tar.gz")],
            )
            .unwrap_err();

        assert!(
            matches!(error, ConfigError::FileSend { message, .. } if message.contains("empty"))
        );
    }

    #[test]
    fn local_destination_rejects_empty_file_list() {
        let destination = LocalDestination {
            destination_path: std::env::temp_dir()
                .join("dbackup-output")
                .display()
                .to_string(),
        };
        let error = destination.send(&test_settings(), &Vec::new()).unwrap_err();

        assert!(
            matches!(error, ConfigError::FileSend { message, .. } if message.contains("No archive"))
        );
    }

    #[test]
    fn telegram_destination_reports_missing_token_file() {
        let archive =
            std::env::temp_dir().join(format!("dbackup-test-{}.tar.gz", uuid::Uuid::new_v4()));
        fs::write(&archive, b"test").unwrap();
        let destination = TelegramDestination {
            chat_id: 123,
            bot_keypath: std::env::temp_dir()
                .join(format!("missing-token-{}", uuid::Uuid::new_v4()))
                .display()
                .to_string(),
        };
        let settings = test_settings();
        let error = destination.send(&settings, &vec![archive.clone()]);

        assert!(
            matches!(error, Err(ConfigError::BackupFailures(message)) if message.contains("Failed to read file"))
        );
        fs::remove_file(archive).unwrap();
    }
}
