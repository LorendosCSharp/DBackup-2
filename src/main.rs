mod core;

use crate::core::{
    backup_service::{BackupService, run_scheduled_backups, serialize_all},
    settings::Settings,
};
use std::path::Path;

fn report_startup_failure(message: &str) {
    if let Err(error) =
        crate::core::backup_service::append_report_line(Path::new("backup_report.log"), message)
    {
        eprintln!("Could not write backup report: {error}");
    }
}

fn main() {
    let settings: Settings;

    match Settings::read() {
        Ok(_settings) => {
            settings = _settings;
        }
        Err(error) => {
            eprintln!("Error while loading settings: {error}");
            report_startup_failure(&format!("Loading settings failed: {error}"));
            std::process::exit(1);
        }
    }

    // I need this to create a test backup.yaml I could use later
    // let test_backup_service:BackupService = BackupService::test();
    // let yaml = serde_saphyr::to_string(&test_backup_service).unwrap();
    // fs::write("backup.yaml",yaml);
    let backup_services: Vec<BackupService>;

    match serialize_all(settings.config_path.clone()) {
        Ok(services) => {
            println!("Loaded all services");
            backup_services = services;
        }
        Err(error) => {
            eprintln!("Error while loading all services: {error}");
            report_startup_failure(&format!("Loading backup services failed: {error}"));
            std::process::exit(1);
        }
    }
    if let Err(error) = run_scheduled_backups(&settings, backup_services) {
        eprintln!("Backup scheduler failed: {error}");
        report_startup_failure(&format!("Backup scheduler failed: {error}"));
        std::process::exit(1);
    }
}
