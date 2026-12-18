use crate::core::error::ConfigError;
use std::{
    fs::{self, File},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

const HELPER_IMAGE: &str =
    "busybox:1.37.0@sha256:5b0da975d434fb4475a57a353c505122dffbe8b066b7414a3a4391e20bc41028";

pub(crate) struct ExportedFiles {
    pub(crate) path: PathBuf,
    pub(crate) workspace: PathBuf,
}

pub(crate) fn export_volume(
    volume: &str,
    subpath: &Path,
    workspace_parent: &Path,
) -> Result<ExportedFiles, ConfigError> {
    validate_volume_name(volume)?;
    validate_subpath(subpath)?;
    inspect_volume(volume)?;

    fs::create_dir_all(workspace_parent).map_err(|source| ConfigError::FileCreate {
        path: workspace_parent.display().to_string(),
        source,
    })?;
    let workspace = create_workspace(workspace_parent)?;
    let result = export_volume_inner(volume, subpath, &workspace);

    match result {
        Ok(path) => Ok(ExportedFiles { path, workspace }),
        Err(action_error) => Err(cleanup_failed_export(&workspace, action_error)),
    }
}

fn inspect_volume(volume: &str) -> Result<(), ConfigError> {
    let output = Command::new("docker")
        .args(["volume", "inspect", "--format", "{{.Name}}"])
        .arg(volume)
        .output()
        .map_err(|error| {
            ConfigError::Docker(format!(
                "could not start Docker CLI while inspecting volume '{volume}': {error}"
            ))
        })?;
    if !output.status.success() {
        return Err(ConfigError::Docker(format!(
            "could not inspect Docker volume '{volume}': {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let inspected_name = String::from_utf8_lossy(&output.stdout);
    if inspected_name.trim() != volume {
        return Err(ConfigError::Docker(format!(
            "Docker returned an unexpected name while inspecting volume '{volume}'"
        )));
    }
    Ok(())
}

fn export_volume_inner(
    volume: &str,
    subpath: &Path,
    workspace: &Path,
) -> Result<PathBuf, ConfigError> {
    let tar_path = workspace.join("volume.tar");
    let output = File::create(&tar_path).map_err(|source| ConfigError::FileCreate {
        path: tar_path.display().to_string(),
        source,
    })?;

    let tar_argument = if subpath.as_os_str().is_empty() || subpath == Path::new(".") {
        ".".to_owned()
    } else {
        format!("./{}", subpath.display())
    };
    let mount = format!("type=volume,source={volume},target=/source,readonly");
    let status = Command::new("docker")
        .args([
            "run",
            "--rm",
            "--network=none",
            "--read-only",
            "--cap-drop=ALL",
            "--cap-add=DAC_READ_SEARCH",
            "--security-opt=no-new-privileges",
            "--mount",
        ])
        .arg(mount)
        .args([
            "--pull=missing",
            HELPER_IMAGE,
            "tar",
            "-C",
            "/source",
            "-cf",
            "-",
        ])
        .arg(tar_argument)
        .stdout(Stdio::from(output))
        .status()
        .map_err(|error| {
            ConfigError::Docker(format!(
                "could not start Docker CLI while exporting volume '{volume}': {error}"
            ))
        })?;

    if !status.success() {
        return Err(ConfigError::Docker(format!(
            "export helper for volume '{volume}' exited with {status}"
        )));
    }

    let extracted_path = workspace.join("files");
    fs::create_dir(&extracted_path).map_err(|source| ConfigError::FileCreate {
        path: extracted_path.display().to_string(),
        source,
    })?;
    let tar_file = File::open(&tar_path).map_err(|source| ConfigError::FileRead {
        path: tar_path.display().to_string(),
        source,
    })?;
    tar::Archive::new(tar_file)
        .unpack(&extracted_path)
        .map_err(|source| ConfigError::FileRead {
            path: tar_path.display().to_string(),
            source,
        })?;

    let exported_path = if subpath.as_os_str().is_empty() || subpath == Path::new(".") {
        extracted_path.clone()
    } else {
        extracted_path.join(subpath)
    };
    let metadata =
        fs::symlink_metadata(&exported_path).map_err(|source| ConfigError::FileRead {
            path: exported_path.display().to_string(),
            source,
        })?;
    if metadata.file_type().is_symlink() {
        return Err(ConfigError::InvalidTarget(format!(
            "Docker volume subpath '{}' resolves to a symbolic link",
            subpath.display()
        )));
    }
    let extracted_root = extracted_path
        .canonicalize()
        .map_err(|source| ConfigError::FileRead {
            path: extracted_path.display().to_string(),
            source,
        })?;
    let canonical_exported =
        exported_path
            .canonicalize()
            .map_err(|source| ConfigError::FileRead {
                path: exported_path.display().to_string(),
                source,
            })?;
    if !canonical_exported.starts_with(&extracted_root) {
        return Err(ConfigError::InvalidTarget(format!(
            "Docker volume subpath '{}' resolves outside the export workspace",
            subpath.display()
        )));
    }
    Ok(canonical_exported)
}

fn create_workspace(parent: &Path) -> Result<PathBuf, ConfigError> {
    for _ in 0..10 {
        let workspace = parent.join(format!("docker-export-{}", uuid::Uuid::new_v4()));
        match fs::create_dir(&workspace) {
            Ok(()) => return Ok(workspace),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(ConfigError::FileCreate {
                    path: workspace.display().to_string(),
                    source,
                });
            }
        }
    }

    Err(ConfigError::Docker(
        "could not allocate a unique Docker export workspace".into(),
    ))
}

fn cleanup_failed_export(workspace: &Path, action_error: ConfigError) -> ConfigError {
    match fs::remove_dir_all(workspace) {
        Ok(()) => action_error,
        Err(cleanup_error) => ConfigError::Rollback {
            action: action_error.to_string(),
            cleanup: format!(
                "could not remove Docker export workspace '{}': {cleanup_error}",
                workspace.display()
            ),
        },
    }
}

pub(crate) fn validate_volume_name(volume: &str) -> Result<(), ConfigError> {
    let mut chars = volume.chars();
    let valid = chars
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && chars.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-')
        });
    if valid == false {
        return Err(ConfigError::InvalidTarget(format!(
            "Docker volume name '{volume}' is invalid; expected a named volume identifier"
        )));
    }
    Ok(())
}

pub(crate) fn validate_subpath(subpath: &Path) -> Result<(), ConfigError> {
    if subpath
        .components()
        .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(ConfigError::InvalidTarget(format!(
            "Docker volume subpath '{}' must be relative and cannot contain parent traversal",
            subpath.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_named_volumes_without_mount_option_injection() {
        assert!(validate_volume_name("db-data_1.2").is_ok());
        assert!(validate_volume_name("data,readonly=false").is_err());
        assert!(validate_volume_name("../data").is_err());
        assert!(validate_volume_name("").is_err());
    }

    #[test]
    fn rejects_absolute_and_parent_subpaths() {
        assert!(validate_subpath(Path::new("database/data")).is_ok());
        assert!(validate_subpath(Path::new("../outside")).is_err());
        assert!(validate_subpath(Path::new("/etc")).is_err());
    }
}
