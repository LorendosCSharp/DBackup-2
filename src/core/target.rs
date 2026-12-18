use crate::core::{error::ConfigError, settings::Settings, split_writer};
use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{
    fs::{self, File},
    path,
    path::{Path, PathBuf},
};
use tar::Builder;

use crate::core::docker;

pub trait TargetFunction {
    fn archive(&self, settings: &Settings) -> Result<path::PathBuf, ConfigError>;
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "type",
    content = "config",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Target {
    File(FileTarget),
    Postgres(PostgresTarget),
}

// ------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(
    tag = "type",
    content = "config",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum FileSource {
    HostPath {
        path: PathBuf,
    },
    DockerVolume {
        volume: String,
        #[serde(default)]
        subpath: PathBuf,
    },
}

#[derive(Debug, Serialize)]
pub struct FileTarget {
    source: FileSource,
}

impl FileTarget {
    pub fn new(source: FileSource) -> Self {
        Self { source }
    }
}

impl<'de> Deserialize<'de> for FileTarget {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct FileTargetConfig {
            #[serde(default)]
            source: Option<FileSource>,
            #[serde(default)]
            path: Option<PathBuf>,
        }

        let config = FileTargetConfig::deserialize(deserializer)?;
        let source = match (config.source, config.path) {
            (Some(_), Some(_)) => {
                return Err(de::Error::custom(
                    "file target cannot define both 'source' and the legacy 'path'",
                ));
            }
            (Some(source), None) => {
                match &source {
                    FileSource::HostPath { path } if path.as_os_str().is_empty() => {
                        return Err(de::Error::custom("file target host path cannot be empty"));
                    }
                    FileSource::DockerVolume { volume, subpath } => {
                        docker::validate_volume_name(volume).map_err(de::Error::custom)?;
                        docker::validate_subpath(subpath).map_err(de::Error::custom)?;
                    }
                    FileSource::HostPath { .. } => {}
                }
                source
            }
            (None, Some(path)) if !path.as_os_str().is_empty() => FileSource::HostPath { path },
            (None, Some(_)) => {
                return Err(de::Error::custom("file target host path cannot be empty"));
            }
            (None, None) => {
                return Err(de::Error::custom(
                    "file target requires a 'source' or legacy 'path'",
                ));
            }
        };
        Ok(Self { source })
    }
}

impl TargetFunction for FileTarget {
    fn archive(&self, settings: &Settings) -> Result<path::PathBuf, ConfigError> {
        match &self.source {
            FileSource::HostPath { path } => self.archive_path(settings, path),
            FileSource::DockerVolume { volume, subpath } => {
                let exported = docker::export_volume(volume, subpath, &settings.temp_archive_path)?;
                let archive_result = self.archive_path(settings, &exported.path);
                let cleanup_result = fs::remove_dir_all(&exported.workspace);

                match (archive_result, cleanup_result) {
                    (Ok(archive_path), Ok(())) => Ok(archive_path),
                    (Err(action_error), Ok(())) => Err(action_error),
                    (Err(action_error), Err(cleanup_error)) => Err(ConfigError::Rollback {
                        action: action_error.to_string(),
                        cleanup: format!(
                            "could not remove Docker export workspace '{}': {cleanup_error}",
                            exported.workspace.display()
                        ),
                    }),
                    (Ok(archive_path), Err(cleanup_error)) => {
                        let cleanup_error = ConfigError::FileDelete {
                            path: exported.workspace.display().to_string(),
                            source: cleanup_error,
                        };
                        match fs::remove_file(&archive_path) {
                            Ok(()) => Err(cleanup_error),
                            Err(rollback_error) => Err(ConfigError::Rollback {
                                action: cleanup_error.to_string(),
                                cleanup: format!(
                                    "could not remove generated archive '{}': {rollback_error}",
                                    archive_path.display()
                                ),
                            }),
                        }
                    }
                }
            }
        }
    }
}

impl FileTarget {
    fn archive_path(
        &self,
        settings: &Settings,
        source_path: &Path,
    ) -> Result<path::PathBuf, ConfigError> {
        if source_path.as_os_str().is_empty() {
            return Err(ConfigError::InvalidTarget(
                "host path source cannot be empty".into(),
            ));
        }
        if !source_path.exists() {
            return Err(ConfigError::FileRead {
                path: source_path.display().to_string(),
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "backup target does not exist",
                ),
            });
        }
        fs::create_dir_all(&settings.temp_archive_path).map_err(|source| {
            ConfigError::FileCreate {
                path: settings.temp_archive_path.display().to_string(),
                source,
            }
        })?;
        let mut output_path = settings.temp_archive_path.clone();

        let name = source_path.file_name().ok_or_else(|| ConfigError::NoName {
            path: source_path.display().to_string(),
            message: "".into(),
        })?;

        // FIX: UUIDs prevent same-second/concurrent targets with the same basename from overwriting each other.
        output_path.push(format!(
            "{}-{}",
            name.to_string_lossy(),
            uuid::Uuid::new_v4()
        ));
        output_path.set_extension("tar.gz");

        let archive_result: Result<PathBuf, ConfigError> = (|| {
            let output = File::create(&output_path).map_err(|source| ConfigError::FileCreate {
                path: output_path.display().to_string(),
                source,
            })?;

            let encoder = GzEncoder::new(output, Compression::new(settings.compression_magnitude));
            let mut archive = Builder::new(encoder);

            archive.follow_symlinks(false);

            if source_path.is_dir() {
                archive.append_dir_all(".", source_path).map_err(|source| {
                    ConfigError::FileRead {
                        path: output_path.display().to_string(),
                        source,
                    }
                })?;
            } else {
                archive
                    .append_path_with_name(source_path, name)
                    .map_err(|source| ConfigError::FileRead {
                        path: source_path.display().to_string(),
                        source,
                    })?;
            }

            let encoder = archive
                .into_inner()
                .map_err(|source| ConfigError::FileRead {
                    path: output_path.display().to_string(),
                    source,
                })?;

            encoder.finish().map_err(|source| ConfigError::FileRead {
                path: output_path.display().to_string(),
                source,
            })?;

            Ok(output_path.clone())
        })();

        if let Err(action_error) = archive_result {
            if let Err(cleanup_error) = fs::remove_file(&output_path) {
                if cleanup_error.kind() != std::io::ErrorKind::NotFound {
                    return Err(ConfigError::Rollback {
                        action: action_error.to_string(),
                        cleanup: format!(
                            "could not remove partial archive '{}': {cleanup_error}",
                            output_path.display()
                        ),
                    });
                }
            }
            return Err(action_error);
        }

        archive_result
    }
}

// ------------------------------------------------------------------

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PostgresTarget {}

impl PostgresTarget {
    pub fn new() -> Self {
        Self {}
    }
}

impl TargetFunction for PostgresTarget {
    fn archive(&self, _settings: &Settings) -> Result<path::PathBuf, ConfigError> {
        // FIX: PostgreSQL is not implemented; an empty path must not be reported as a successful archive.
        Err(ConfigError::Unsupported(
            "PostgreSQL target backup is not implemented".to_string(),
        ))
    }
}

// ------------------------------------------------------------------

pub fn generate_archive_target(
    settings: &Settings,
    target: &Target,
) -> Result<path::PathBuf, ConfigError> {
    match target {
        Target::File(file_target) => file_target.archive(settings),
        Target::Postgres(postgres_target) => postgres_target.archive(settings),
    }
}

// Returns a path to a directory, not a file.
pub fn split_archive(
    settings: &Settings,
    input_path: &PathBuf,
    output_path: &PathBuf,
    part_size: u64,
) -> Result<Vec<path::PathBuf>, ConfigError> {
    let name = input_path.file_name().ok_or_else(|| ConfigError::NoName {
        path: input_path.display().to_string(),
        message: "".into(),
    })?;
    let correct_path = output_path.join(name);

    match split_archive_inner(settings, input_path, output_path, part_size) {
        Ok(parts) => Ok(parts),
        Err(action_error) => {
            if let Err(cleanup_error) = fs::remove_dir_all(&correct_path) {
                if cleanup_error.kind() != std::io::ErrorKind::NotFound {
                    return Err(ConfigError::Rollback {
                        action: action_error.to_string(),
                        cleanup: format!(
                            "could not remove partial split output '{}': {cleanup_error}",
                            correct_path.display()
                        ),
                    });
                }
            }
            Err(action_error)
        }
    }
}

fn split_archive_inner(
    settings: &Settings,
    input_path: &PathBuf,
    output_path: &PathBuf,
    part_size: u64,
) -> Result<Vec<path::PathBuf>, ConfigError> {
    // Gets the name of the input directory/file.
    let name = input_path.file_name().ok_or_else(|| ConfigError::NoName {
        path: input_path.display().to_string(),
        message: "".into(),
    })?;

    // Creates {output_path}/{filename}/
    let correct_path = output_path.join(name);

    std::fs::create_dir_all(&correct_path).map_err(|source| ConfigError::FileCreate {
        path: correct_path.display().to_string(),
        source,
    })?;

    // Saves files under {output_path}/{filename}/{filename}.part{part}
    let archive_path = correct_path.join(name);

    let split_writer = split_writer::SplitWriter::new(input_path, &archive_path, part_size)
        .map_err(|source| ConfigError::FileCreate {
            path: archive_path.display().to_string(),
            source,
        })?;

    let encoder = GzEncoder::new(
        split_writer,
        Compression::new(settings.compression_magnitude),
    );

    let mut archive = Builder::new(encoder);

    archive.follow_symlinks(false);

    if input_path.is_dir() {
        archive
            .append_dir_all(".", input_path)
            .map_err(|source| ConfigError::FileRead {
                path: input_path.display().to_string(),
                source,
            })?
    } else {
        archive
            .append_path_with_name(input_path, name)
            .map_err(|source| ConfigError::FileRead {
                path: input_path.display().to_string(),
                source,
            })?;
    }

    let encoder = archive
        .into_inner()
        .map_err(|source| ConfigError::FileCreate {
            path: archive_path.display().to_string(),
            source,
        })?;

    // Finish gzip compression.
    let split_writer = encoder.finish().map_err(|source| ConfigError::FileCreate {
        path: archive_path.display().to_string(),
        source,
    })?;

    drop(split_writer);

    let part_prefix = format!("{}.part", name.to_string_lossy());
    // Collect all generated archive parts.
    // My display was too small, so I was needing to use this code style
    let mut archive_parts: Vec<PathBuf> = std::fs::read_dir(&correct_path)
        .map_err(|source| ConfigError::FileRead {
            path: correct_path.display().to_string(),
            source,
        })?
        .map(|entry| {
            entry.map_err(|source| ConfigError::FileRead {
                path: correct_path.display().to_string(),
                source,
            })
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|filename| {
                    filename
                        .to_string_lossy()
                        .strip_prefix(&part_prefix)
                        .map(str::to_owned)
                })
                .is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
        .collect();

    archive_parts.sort();
    Ok(archive_parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_settings() -> Settings {
        Settings {
            config_path: std::env::temp_dir()
                .join(format!("dbackup-config-{}", uuid::Uuid::new_v4())),
            temp_archive_path: std::env::temp_dir()
                .join(format!("dbackup-target-{}", uuid::Uuid::new_v4())),
            local_backups_path: std::env::temp_dir().join("dbackup-local"),
            compression_magnitude: 1,
            cron: "0 0 * * *".into(),
        }
    }

    #[test]
    fn file_target_archives_existing_file_and_creates_temp_directory() {
        let settings = test_settings();
        let source = settings.config_path.join("source.txt");
        fs::create_dir_all(&settings.config_path).unwrap();
        fs::write(&source, b"backup payload").unwrap();
        let target = FileTarget::new(FileSource::HostPath { path: source });

        let archive = target.archive(&settings).unwrap();

        assert!(archive.is_file());
        assert_eq!(archive.extension().and_then(|e| e.to_str()), Some("gz"));
        fs::remove_dir_all(&settings.config_path).unwrap();
        fs::remove_dir_all(&settings.temp_archive_path).unwrap();
    }

    #[test]
    fn file_target_rejects_missing_source() {
        let settings = test_settings();
        let target = FileTarget::new(FileSource::HostPath {
            path: settings.temp_archive_path.join("missing"),
        });

        let error = target.archive(&settings).unwrap_err();

        assert!(matches!(error, ConfigError::FileRead { .. }));
    }

    #[test]
    fn file_target_deserializes_docker_volume_and_legacy_path_sources() {
        let docker_target: Target = serde_saphyr::from_str(
            "type: file\nconfig:\n  source:\n    type: docker_volume\n    config:\n      volume: database-data\n      subpath: pgdata\n",
        )
        .unwrap();
        let legacy_target: Target =
            serde_saphyr::from_str("type: file\nconfig:\n  path: /srv/files\n").unwrap();

        assert!(matches!(
            docker_target,
            Target::File(FileTarget {
                source: FileSource::DockerVolume { .. },
            })
        ));
        assert!(matches!(
            legacy_target,
            Target::File(FileTarget {
                source: FileSource::HostPath { .. },
            })
        ));
    }

    #[test]
    fn file_target_rejects_unknown_container_flags() {
        let parsed: Result<Target, _> = serde_saphyr::from_str(
            "type: file\nconfig:\n  path: /srv/files\n  is_container: true\n",
        );

        assert!(parsed.is_err());
    }

    #[test]
    fn file_target_rejects_ambiguous_and_empty_sources() {
        let both_sources: Result<Target, _> = serde_saphyr::from_str(
            "type: file\nconfig:\n  path: /srv/files\n  source:\n    type: host_path\n    config:\n      path: /other\n",
        );
        let empty_source: Result<Target, _> =
            serde_saphyr::from_str("type: file\nconfig:\n  path: ''\n");

        assert!(both_sources.is_err());
        assert!(empty_source.is_err());
    }

    #[test]
    fn postgres_target_returns_explicit_unsupported_error() {
        let settings = test_settings();
        let target = PostgresTarget::default();

        let error = target.archive(&settings).unwrap_err();

        assert!(matches!(error, ConfigError::Unsupported(_)));
    }

    #[test]
    fn split_archive_splits_output_at_requested_boundary() {
        let settings = test_settings();
        fs::create_dir_all(&settings.temp_archive_path).unwrap();
        let input = settings.temp_archive_path.join("payload.bin");
        fs::write(&input, vec![b'x'; 1024]).unwrap();
        let output_dir = settings.temp_archive_path.join("telegram");

        let parts = split_archive(&settings, &input, &output_dir, 64).unwrap();

        assert!(parts.len() > 1);
        assert!(parts.iter().all(|part| part.is_file()));
        assert!(
            parts
                .windows(2)
                .all(|pair| pair[0].file_name().unwrap() < pair[1].file_name().unwrap())
        );
        fs::remove_dir_all(&settings.temp_archive_path).unwrap();
    }

    #[test]
    fn split_writer_rejects_zero_size() {
        let settings = test_settings();
        let output = settings.temp_archive_path.join("archive");
        let error = match split_writer::SplitWriter::new(&settings.temp_archive_path, &output, 0) {
            Ok(_) => panic!("zero part size should fail"),
            Err(error) => error,
        };

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}
