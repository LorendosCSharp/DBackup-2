use serde::{Deserialize, Serialize};
use std::{fs,process::Command};
use crate::core::{ error::ConfigError, settings::{self, Settings}, target::split_archive};
use frankenstein::{
    client_ureq::Bot,
    methods::SendDocumentParams,
    input_file::{FileUpload},
    TelegramApi,
};
use rayon::prelude::*;
pub trait DestinationFunctions{
    fn send(&self,settings:&Settings,files:&Vec<std::path::PathBuf>)-> Result<(),ConfigError>;
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", content = "config", rename_all = "snake_case")]
pub enum Destination {
    Ssh(SSHDestination),
    Telegram(TelegramDestination),
}

#[derive(Debug, Deserialize, Serialize)]
pub struct TelegramDestination {
    chat_id: i64,
    bot_keypath: String,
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

impl Default for TelegramDestination {
    fn default() -> Self {
        Self {
            chat_id: 0,
            bot_keypath: String::new(),
        }
    }
}

// I am writting this shit while being drunk, so later me needs to check the garbage I wrote here!
impl DestinationFunctions for TelegramDestination{
    fn send(&self,settings:&Settings,files:&Vec<std::path::PathBuf>)-> Result<(),ConfigError> {

        let mut telegram_path:std::path::PathBuf=std::path::PathBuf::new();
        telegram_path.push(&settings.temp_archive_path);
        telegram_path.push("telegram");
        let part_size:u64 = 50*1024*1024;
        let splited_file_paths: Vec<std::path::PathBuf> = files.into_par_iter().flat_map_iter(|file|{
            let mut paths = Vec::new();
            match fs::metadata(file){
                Ok(metadata) =>{
                    if metadata.len() <= part_size{
                       paths.push(file.to_path_buf());
                       return paths;
                    }
                }
                Err(err)=>{
                    eprintln!("{:?}",
                        ConfigError::FileRead {
                            path:file.display().to_string(),
                            source:err
                        }
                    );
                    return paths;
                }
            }
            match split_archive(settings,&file, &telegram_path,part_size){
                Ok(returned_split_paths) => paths.extend(returned_split_paths),
                Err(err)=>eprintln!("{err:?}")
            }
            paths
        }).collect();
        // for file in files{
        //     if fs::metadata(file).map_err(|source| ConfigError::FileRead {path: file.display().to_string(),source,})?.len() <= part_size{
        //         splited_file_paths.push(file.to_path_buf());
        //         continue;
        //     }
        //     let _returned_split_paths=split_archive(settings,&file, &telegram_path,part_size)?;
        //     splited_file_paths.extend(_returned_split_paths);
        // }
        // for splited_file in splited_file_paths{
            //     let keypath=&self.bot_keypath;
            //     let token = fs::read_to_string(keypath).map_err(|source| ConfigError::FileRead {path: keypath.to_string(),source,})?;
            
            //     let bot = Bot::new(token.trim());
            
            //     let params = SendDocumentParams::builder().chat_id(self.chat_id).document(FileUpload::from(splited_file.clone())).build();
            //     bot.send_document(&params).map_err(|source| ConfigError::FileSend { to: "Telegram".to_string(), path: splited_file.display().to_string(), message: source.to_string() })?;
            // }

        let keypath=&self.bot_keypath;
        let token = fs::read_to_string(keypath).map_err(|source| ConfigError::FileRead {path: keypath.to_string(),source,})?;

        splited_file_paths.into_par_iter().for_each(|splited_file|{
            // Creating a bot per upload, to be sure that the telegram api is not the limiting factor.
            // Maybe I am the limiting factor
            let bot = Bot::new(token.trim());
            let params = SendDocumentParams::builder().chat_id(self.chat_id).document(FileUpload::from(splited_file.clone())).build();
            match bot.send_document(&params){
                Ok(_)=>{}
                Err(err)=>{
                    eprintln!("{:?}",
                        ConfigError::FileSend{
                            to:"Telegram".to_string(), 
                            path: splited_file.display().to_string(), 
                            message:err.to_string()
                        }
                    )
                }
            }
        });


        Ok(())
    }
}

impl DestinationFunctions for SSHDestination{
    fn send(&self,settings:&Settings,files:&Vec<std::path::PathBuf>)-> Result<(),ConfigError> {
        let destination_link = format!("{}@{}:{}", self.user, self.ip, self.remote_directory);
        let port = format!("ssh -p {}",self.port);

        let status=Command::new("rsync")
        .args(["-avz","-e",&port,])
        .args(files)
        .arg(&destination_link)
        .status().map_err(|source| ConfigError::FileSend { to: destination_link.clone(), path: format!("{:?}",files), message: source.to_string() })?;

        if !status.success() {
            return Err(ConfigError::FileSend {
                to: destination_link,
                path: format!("{:?}", files),
                message: format!("rsync exited with status: {}", status),
            });
        }
        Ok(())
    }
}

pub fn send_archieves(destinatnion:Destination,settings:&Settings,files:&Vec<std::path::PathBuf>)-> Result<(),ConfigError>{

    match destinatnion{
        Destination::Ssh(ssh)=>ssh.send(settings,files),
        Destination::Telegram(telegram)=>telegram.send(settings,files),
    }
}