use std::io;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Failed to read config directory: {0}")]
    DirectoryRead(#[source] io::Error),

    #[error("Failed to read file '{path}': {source}")]
    FileRead {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("Failed to delete file '{path}': {source}")]
    FileDelete {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("Failed to create file '{path}': {source}")]
    FileCreate {
        path: String,
        #[source]
        source: io::Error,
    },

    #[error("Failed to parse YAML in '{path}': {message}")]
    YamlParse { path: String, message: String },

    #[error("Failed to get the name in '{path}': {message}")]
    NoName { path: String, message: String },
    #[error("Failed to send '{path}' to {to}: {message}")]
    FileSend {
        to: String,
        path: String,
        message: String,
    },
    #[error("Operation is not supported: {0}")]
    Unsupported(String),
    #[error("Invalid backup target: {0}")]
    InvalidTarget(String),
    #[error("Docker operation failed: {0}")]
    Docker(String),
    #[error("Invalid cron schedule for service '{service}' ('{expression}'): {message}")]
    CronSchedule {
        service: String,
        expression: String,
        message: String,
    },
    #[error("Backup operations failed: {0}")]
    BackupFailures(String),
    #[error("Action failed: {action}; cleanup also failed: {cleanup}")]
    Rollback { action: String, cleanup: String },
}
