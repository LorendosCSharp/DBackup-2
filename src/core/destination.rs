use serde::{Deserialize, Serialize};
use std::{fs,process::Command};
use crate::core::{destination, error::ConfigError, settings::{self, Settings}, target::split_archive};
use frankenstein::{
    client_ureq::Bot,
    methods::SendDocumentParams,
    input_file::{FileUpload, InputFile},
    TelegramApi,
};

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


impl DestinationFunctions for TelegramDestination{
    fn send(&self,settings:&Settings,files:&Vec<std::path::PathBuf>)-> Result<(),ConfigError> {
        let splited_file_path=split_archive(settings, &settings.temp_archive_path)?;
        let keypath=&self.bot_keypath;
        let token = fs::read_to_string(keypath).map_err(|source| ConfigError::FileRead {path: keypath.to_string(),source,})?;


        let bot = Bot::new(&token);

        let splited_files=fs::read_dir(splited_file_path).map_err(|source| ConfigError::FileRead {path: keypath.to_string(),source,})?.filter_map(Result::ok).map(|entry| entry.path()).collect::<Vec<_>>();

        //sends each file at a time
        for file in  splited_files{
            let params = SendDocumentParams::builder().chat_id(self.chat_id).document(FileUpload::from(file.clone())).build();
            bot.send_document(&params).map_err(|source| ConfigError::FileSend { to: "Telegram".to_string(), path: file.display().to_string(), message: source.to_string() })?;
        }

        Ok(())
    }
}

impl DestinationFunctions for SSHDestination{
    fn send(&self,settings:&Settings,files:&Vec<std::path::PathBuf>)-> Result<(),ConfigError> {
        let path = &settings.temp_archive_path;
        let destination_link = format!("{}@{}:{}", self.user, self.ip, self.remote_directory);
        let port = format!("ssh -p {}",self.port);

        Command::new("rsync")
        .args([
            "-avz",
            "-e",
            &port,
            "",
            &destination_link,
        ]).status().map_err(|source| ConfigError::FileSend { to: destination_link, path: path.display().to_string(), message: source.to_string() })?;

        Ok(())
    }
}

pub fn send_archieves(destinatnion:Destination,settings:&Settings,files:&Vec<std::path::PathBuf>)-> Result<(),ConfigError>{

    match destinatnion{
        Destination::Ssh(ssh)=>ssh.send(settings,files),
        Destination::Telegram(telegram)=>telegram.send(settings,files),
    }
}