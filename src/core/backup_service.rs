use serde::{Deserialize, Serialize};
use crate::core::destination::{ send_archieves};
use crate::core::error::{ ConfigError};
use crate::core::settings::Settings;
use crate::core::target::generate_archive_target;
use std::{path::PathBuf,fs};
use super::destination::{
    Destination, SSHDestination, TelegramDestination,
};
use super::target::{
    Target, FileTarget,
    PostgresTarget
};
use rayon::prelude::*;
use std::sync::{Arc, Mutex};

#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct BackupService {
    pub name: String,
    pub destinations: Vec<Destination>,
    pub targets: Vec<Target>,
    pub cron: String,
    pub include: bool,

}

impl BackupService {
    pub fn new(name: String,destinations: Vec<Destination>,targets: Vec<Target>,cron: String,include: bool,) -> Self {
        Self {
            name,
            destinations,
            targets,
            cron,
            include,
        }
    }

    pub fn test()-> BackupService{
        let service = BackupService::new(
        "daily_backup".into(),
        vec![
            Destination::Ssh(SSHDestination::default()),
            Destination::Telegram(TelegramDestination::default()),
        ],
        vec![
            Target::File(FileTarget::default()),
            Target::Postgres(PostgresTarget::default()),
        ],
        "0 0 * * *".into(),
        true,
        );
        return service;
    }


}


impl Default for BackupService{
    fn default() -> Self{
        Self::new(
            "".into(), 
            vec![], 
            vec![],
            "0 0 * * *".into(), 
            true
        )
    }
}

pub fn serialize_all(path: PathBuf,) -> Result<Vec<BackupService>, ConfigError> {
    let mut data: Vec<BackupService> = Vec::new();

    let files = fs::read_dir(&path).map_err(ConfigError::DirectoryRead)?;

    for entry in files {
        // Handle errors while enumerating directory entries.
        let entry = entry.map_err(ConfigError::DirectoryRead)?;
        let file_path = entry.path();

        // Only process YAML files.
        let is_yaml = file_path.extension().is_some_and(|ext| ext == "yaml" || ext == "yml");

        if !file_path.is_file() || !is_yaml {
            continue;
        }

        let data_raw = fs::read_to_string(&file_path).map_err(|source| ConfigError::FileRead {path: file_path.display().to_string(),source,})?;

        let mut yaml: Vec<BackupService> =serde_saphyr::from_str(&data_raw).map_err(|e| ConfigError::YamlParse {path: file_path.display().to_string(),message: e.to_string(),})?;

        data.append(&mut yaml);
    }
    Ok(data)
}

pub fn trigger_backups(settings:&Settings,backup_services:Vec<BackupService>)->Result<(),ConfigError>{

    for backup_service in backup_services{
        let service:BackupService = backup_service;
        if !service.include{
            continue;
        }
        let service_name:String=service.name.clone();
        
        // for target in service.targets{
        //     match generate_archive_target(settings, target){
        //         Ok(path)=>{
        //             let path_o=path.display().to_string();
        //             println!("some good: {path_o}, {service_name}")
        //         }
        //         Err(error)=>{
        //             eprintln!("{error:?}")
        //         }
        //     }
        // }

        //Spliting the proccess onto multiple CPUs is pretty easy. Same shit in python is just unpossible the right way
        //Rust even says if I do some wrong multi core shenanigans, like the archive_paths was just a Vec, and rust has warned me to change it. 
        let archive_paths=Arc::new(Mutex::new(Vec::new()));
        service.targets.into_par_iter().for_each(|target|{
            match generate_archive_target(settings, target){
                Ok(path)=>{
                    let path_o=path.display().to_string();
                    println!("some good: {path_o}, {service_name}");
                    archive_paths.lock().unwrap().push(path);
                }
                Err(error)=>{
                    eprintln!("{error:?}")
                }
            }
        });

        let archive_paths:Vec<PathBuf> = Arc::try_unwrap(archive_paths).expect("Multiple references exist").into_inner().expect("Mutex poisoned");
        for destination_ in service.destinations{
            match send_archieves(destination_, settings, &archive_paths){
                Ok(_)=>{

                }
                Err(error)=>{
                    eprintln!("{error:?}")
                }
            }
        }
        //fs::remove_dir_all(&settings.temp_archive_path).map_err(|source| ConfigError::FileDelete { path: settings.temp_archive_path.display().to_string(), source: source })?;
        //fs::create_dir(&settings.temp_archive_path).map_err(|source| ConfigError::FileCreate { path: settings.temp_archive_path.display().to_string(), source: source })?;

    }
    Ok(())

}