use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Serialize};
use tar::Builder;
use crate::core::{error::ConfigError, settings::Settings, split_writer};
use std::{fs::File,path,path::PathBuf,hash::{DefaultHasher, Hash, Hasher}};
use chrono::{DateTime,TimeZone};

pub trait TargetFunction{
    fn archive(&self,settings:&Settings)->Result<path::PathBuf,ConfigError>;
}


#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", content = "config", rename_all = "snake_case")]
pub enum Target {
    File(FileTarget),
    Postgres(PostgresTarget),
}


// ------------------------------------------------------------------


#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct FileTarget {
    path:PathBuf,
    is_container:bool,
    container_name:String,
    stop_on_backup:bool,
}

impl FileTarget{
    pub fn new(path:PathBuf,is_container:bool,container_name:String,stop_on_backup:bool)->Self{
        Self {path, is_container, container_name, stop_on_backup }
    }
}

impl Default for FileTarget{
    fn default()->Self{
        Self{
            path:"".into(),
            is_container:false,
            container_name:"".into(),
            stop_on_backup:true,
        }
    }
}

impl TargetFunction for FileTarget {
    fn archive(&self, settings: &Settings) -> Result<path::PathBuf, ConfigError> {
        let source_path = &self.path;
        let mut output_path = settings.temp_archive_path.clone();

        let name = source_path.file_name().ok_or_else(|| {}).map_err(|_| ConfigError::NoName { path:source_path.display().to_string(), message: "".into() })?;

        output_path.push(format!("{}{}",name.to_string_lossy(), generate_hash()));
        output_path.set_extension("tar.gz");

        let output = File::create(&output_path).map_err(|source| ConfigError::FileCreate {path: output_path.display().to_string(),source,})?;

        let encoder = GzEncoder::new(output, Compression::new(settings.compression_magnitude));
        let mut archive = Builder::new(encoder);

        archive.follow_symlinks(false);

        if source_path.is_dir(){
            archive.append_dir_all(".", source_path).map_err(|source| ConfigError::FileRead {path: output_path.display().to_string(),source,})?
        }
        else{
            archive.append_path_with_name(source_path,name).map_err(|source| ConfigError::FileRead {path: source_path.display().to_string(),source,})?;

        }

        let encoder = archive.into_inner().map_err(|source| ConfigError::FileRead {path: output_path.display().to_string(),source,})?;

        // Finish gzip compression.
        encoder.finish().map_err(|source| ConfigError::FileRead {path: output_path.display().to_string(),source,})?;

        Ok(output_path)
    }
}



// ------------------------------------------------------------------


#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct PostgresTarget {
    is_container:bool,
    container_name:String,
    stop_on_backup:bool,
}

impl PostgresTarget{
    pub fn new(is_container:bool,container_name:String,stop_on_backup:bool)->Self{
        Self { is_container, container_name, stop_on_backup }
    }
}

impl Default for PostgresTarget{
    fn default()->Self{
        Self{
            is_container:false,
            container_name:"".into(),
            stop_on_backup:true,
        }
    }
}

impl TargetFunction for PostgresTarget{
    fn archive(&self,settings:&Settings)->Result<path::PathBuf,ConfigError> {
        let path:PathBuf= PathBuf::new();
        Ok(path)
    }
}


// ------------------------------------------------------------------


pub fn generate_archive_target(settings: &Settings,target: Target,) -> Result<path::PathBuf, ConfigError> {
    match target {
        Target::File(file_target) => file_target.archive(settings),
        Target::Postgres(postgres_target) => postgres_target.archive(settings),
    }
}

// Returns a path to a directory, not a file.
pub fn split_archive(settings: &Settings, input_path: &PathBuf, output_path: &PathBuf, part_size:u64) -> Result<Vec<path::PathBuf>, ConfigError> {

    // Gets the name of the input directory/file.
    let name = input_path.file_name().ok_or_else(|| ConfigError::NoName {path: input_path.display().to_string(),message: "".into(),})?;

    // Creates {output_path}/{filename}/
    let correct_path = output_path.join(name);

    std::fs::create_dir_all(&correct_path).map_err(|source| ConfigError::FileCreate {path: correct_path.display().to_string(),source,})?;

    // Saves files under {output_path}/{filename}/{filename}.part{part}
    let archive_path = correct_path.join(name);

    let split_writer = split_writer::SplitWriter::new(input_path, &archive_path, part_size).map_err(|source| ConfigError::FileCreate {path: archive_path.display().to_string(),source,})?;

    let encoder = GzEncoder::new(split_writer, Compression::new(settings.compression_magnitude));

    let mut archive = Builder::new(encoder);

    archive.follow_symlinks(false);

    if input_path.is_dir() {
        archive.append_dir_all(".", input_path).map_err(|source| ConfigError::FileRead {path: input_path.display().to_string(),source,})?
    }
    else {
        archive.append_path_with_name(input_path, name).map_err(|source| ConfigError::FileRead {path: input_path.display().to_string(),source,})?;
    }

    let encoder = archive.into_inner().map_err(|source| ConfigError::FileCreate {path: archive_path.display().to_string(),source,})?;

    // Finish gzip compression.
    let split_writer = encoder.finish().map_err(|source| ConfigError::FileCreate {path: archive_path.display().to_string(),source,})?;

    drop(split_writer);

    let part_prefix = format!("{}.part", name.to_string_lossy());
    // Collect all generated archive parts.
    // My display was too small, so I was needing to use this code style
    let mut archive_parts: Vec<PathBuf> = std::fs::read_dir(&correct_path)
        .map_err(|source| ConfigError::FileRead {path: correct_path.display().to_string(),source,})?
        .map(|entry| entry.map_err(|source| ConfigError::FileRead {path: correct_path.display().to_string(),source,}))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|filename| filename.to_string_lossy().strip_prefix(&part_prefix).map(str::to_owned))
                .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .collect();

    archive_parts.sort();
    Ok(archive_parts)
}


fn generate_hash() -> String {
    let date = chrono::Local::now();
    let mut hasher = DefaultHasher::new();
    date.timestamp_subsec_nanos().hash(&mut hasher);

    format!("{:05}", hasher.finish() % 100_000)
}

