use super::destination::{Destination, SSHDestination, TelegramDestination};
use super::target::{FileSource, FileTarget, PostgresTarget, Target};
use crate::core::destination::send_archieves;
use crate::core::error::ConfigError;
use crate::core::settings::Settings;
use crate::core::target::generate_archive_target;
use chrono::{DateTime, Local};
use croner::{
    Cron,
    parser::{CronParser, Seconds},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct BackupService {
    pub name: String,
    pub destinations: Vec<Destination>,
    pub targets: Vec<Target>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    pub include: bool,
}

impl BackupService {
    pub fn new(
        name: String,
        destinations: Vec<Destination>,
        targets: Vec<Target>,
        cron: Option<String>,
        include: bool,
    ) -> Self {
        Self {
            name,
            destinations,
            targets,
            cron,
            include,
        }
    }

    pub fn test() -> BackupService {
        let service = BackupService::new(
            "daily_backup".into(),
            vec![
                Destination::Ssh(SSHDestination::default()),
                Destination::Telegram(TelegramDestination::default()),
            ],
            vec![
                Target::File(FileTarget::new(FileSource::HostPath {
                    path: "path/to/backup".into(),
                })),
                Target::Postgres(PostgresTarget::default()),
            ],
            Some("0 0 * * *".into()),
            true,
        );
        return service;
    }
}

impl Default for BackupService {
    fn default() -> Self {
        Self::new("".into(), vec![], vec![], None, true)
    }
}

pub fn serialize_all(path: PathBuf) -> Result<Vec<BackupService>, ConfigError> {
    let mut data: Vec<BackupService> = Vec::new();

    let files = fs::read_dir(&path).map_err(ConfigError::DirectoryRead)?;

    for entry in files {
        // Handle errors while enumerating directory entries.
        let entry = entry.map_err(ConfigError::DirectoryRead)?;
        let file_path = entry.path();

        // Only process YAML files.
        let is_yaml = file_path
            .extension()
            .is_some_and(|ext| ext == "yaml" || ext == "yml");

        if !file_path.is_file() || !is_yaml {
            continue;
        }

        let data_raw = fs::read_to_string(&file_path).map_err(|source| ConfigError::FileRead {
            path: file_path.display().to_string(),
            source,
        })?;

        let mut yaml: Vec<BackupService> =
            serde_saphyr::from_str(&data_raw).map_err(|e| ConfigError::YamlParse {
                path: file_path.display().to_string(),
                message: e.to_string(),
            })?;

        data.append(&mut yaml);
    }
    Ok(data)
}

pub fn trigger_backups(
    settings: &Settings,
    backup_services: &[BackupService],
) -> Result<(), ConfigError> {
    trigger_backups_with_report(settings, backup_services, Path::new("backup_report.log"))
}

struct ScheduledService {
    service: BackupService,
    expression: String,
    schedule: Cron,
    next_run: Option<DateTime<Local>>,
}

pub fn run_scheduled_backups(
    settings: &Settings,
    backup_services: Vec<BackupService>,
) -> Result<(), ConfigError> {
    let mut scheduled = prepare_schedules(settings, backup_services)?;
    if scheduled.is_empty() {
        println!("No included backup services to schedule");
        return Ok(());
    }

    for service in &scheduled {
        if let Some(next_run) = &service.next_run {
            println!(
                "Scheduled service '{}' for {}",
                service.service.name,
                next_run.format("%Y-%m-%d %H:%M:%S %:z")
            );
        }
    }

    loop {
        let now = Local::now();
        let next_run = scheduled
            .iter()
            .filter_map(|service| service.next_run.as_ref())
            .min()
            .cloned();
        let Some(next_run) = next_run else {
            return Ok(());
        };
        let wait = next_run
            .signed_duration_since(now)
            .to_std()
            .unwrap_or(Duration::ZERO)
            .min(Duration::from_secs(60));
        if !wait.is_zero() {
            thread::sleep(wait);
            continue;
        }

        let now = Local::now();
        for service in &mut scheduled {
            if !service
                .next_run
                .as_ref()
                .is_some_and(|next_run| next_run <= &now)
            {
                continue;
            }

            println!(
                "Running scheduled backup service '{}'",
                service.service.name
            );
            if let Err(error) = trigger_backups(settings, std::slice::from_ref(&service.service)) {
                eprintln!(
                    "Scheduled backup service '{}' failed: {error}",
                    service.service.name
                );
            }

            let after_run = Local::now();
            service.next_run = match service.schedule.find_next_occurrence(&after_run, false) {
                Ok(next_run) => Some(next_run),
                Err(error) => {
                    report_scheduler_message(&format!(
                        "No further run can be scheduled for service '{}' using '{}': {error}",
                        service.service.name, service.expression
                    ));
                    None
                }
            };
        }
    }
}

fn prepare_schedules(
    settings: &Settings,
    backup_services: Vec<BackupService>,
) -> Result<Vec<ScheduledService>, ConfigError> {
    let mut scheduled = Vec::new();
    let now = Local::now();

    for service in backup_services
        .into_iter()
        .filter(|service| service.include)
    {
        let expression = effective_cron(&service, &settings.cron).to_owned();
        let schedule =
            parse_cron_expression(&expression).map_err(|message| ConfigError::CronSchedule {
                service: service.name.clone(),
                expression: expression.clone(),
                message,
            })?;
        let next_run = schedule
            .find_next_occurrence(&now, false)
            .map_err(|error| ConfigError::CronSchedule {
                service: service.name.clone(),
                expression: expression.clone(),
                message: error.to_string(),
            })?;

        scheduled.push(ScheduledService {
            service,
            expression,
            schedule,
            next_run: Some(next_run),
        });
    }
    Ok(scheduled)
}

fn effective_cron<'a>(service: &'a BackupService, default_cron: &'a str) -> &'a str {
    service.cron.as_deref().unwrap_or(default_cron)
}

fn parse_cron_expression(expression: &str) -> Result<Cron, String> {
    if expression.split_whitespace().count() != 5 {
        return Err("expected a standard five-field cron expression".into());
    }
    CronParser::builder()
        .seconds(Seconds::Disallowed)
        .build()
        .parse(expression)
        .map_err(|error| error.to_string())
}

pub fn append_report_line(report_path: &Path, message: &str) -> io::Result<()> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut report = OpenOptions::new()
        .create(true)
        .append(true)
        .open(report_path)?;
    writeln!(report, "[{timestamp}] {message}")
}

fn trigger_backups_with_report(
    settings: &Settings,
    backup_services: &[BackupService],
    report_path: &Path,
) -> Result<(), ConfigError> {
    let mut failures = Vec::new();

    for service in backup_services {
        if !service.include {
            continue;
        }
        let service_name = &service.name;
        let mut archive_paths: Vec<(usize, PathBuf)> = Vec::new();

        for (target_index, target) in service.targets.iter().enumerate() {
            match generate_archive_target(settings, target) {
                Ok(path) => archive_paths.push((target_index, path)),
                Err(error) => record_failure(
                    report_path,
                    &mut failures,
                    format!(
                        "service '{service_name}', target {} failed: {error}",
                        target_index + 1
                    ),
                ),
            }
        }

        for (destination_index, destination) in service.destinations.iter().enumerate() {
            for (target_index, archive_path) in &archive_paths {
                let files = vec![archive_path.clone()];
                if let Err(error) = send_archieves(destination, settings, &files) {
                    let remote_rollback_note =
                        if matches!(destination, Destination::Ssh(_) | Destination::Telegram(_)) {
                            " Remote delivery may be partial; no remote deletion was attempted."
                        } else {
                            ""
                        };
                    record_failure(
                        report_path,
                        &mut failures,
                        format!(
                            "service '{service_name}', destination {}, target {} failed: {error}.{remote_rollback_note}",
                            destination_index + 1,
                            target_index + 1
                        ),
                    );
                }
            }
        }

        for (target_index, archive_path) in archive_paths {
            if let Err(error) = fs::remove_file(&archive_path) {
                if error.kind() != io::ErrorKind::NotFound {
                    record_failure(
                        report_path,
                        &mut failures,
                        format!(
                            "service '{service_name}', cleanup for target {} ('{}') failed: {error}",
                            target_index + 1,
                            archive_path.display()
                        ),
                    );
                }
            }
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(ConfigError::BackupFailures(failures.join("\n")))
    }
}

fn record_failure(report_path: &Path, failures: &mut Vec<String>, message: String) {
    eprintln!("{message}");
    if let Err(report_error) = append_report_line(report_path, &message) {
        let report_failure = format!(
            "Could not write failure report '{}': {report_error}",
            report_path.display()
        );
        eprintln!("{report_failure}");
        failures.push(report_failure);
    }
    failures.push(message);
}

fn report_scheduler_message(message: &str) {
    eprintln!("{message}");
    if let Err(error) = append_report_line(Path::new("backup_report.log"), message) {
        eprintln!("Could not write scheduler report: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialize_all_loads_yaml_services_from_directory() {
        let dir = std::env::temp_dir().join(format!("dbackup-services-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ignored.txt"), "not yaml").unwrap();
        fs::write(
            dir.join("services.yaml"),
            b"- name: test\n  destinations: []\n  targets: []\n  include: false\n",
        )
        .unwrap();

        let services = serialize_all(dir.clone()).unwrap();

        assert_eq!(services.len(), 1);
        assert_eq!(services[0].name, "test");
        assert!(!services[0].include);
        assert_eq!(services[0].cron, None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn serialize_all_skips_non_yaml_and_returns_yaml_errors() {
        let dir =
            std::env::temp_dir().join(format!("dbackup-services-invalid-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("bad.yaml"), b"- name: [").unwrap();

        let error = serialize_all(dir.clone()).unwrap_err();

        assert!(matches!(error, ConfigError::YamlParse { .. }));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scheduler_uses_the_settings_cron_when_service_cron_is_missing() {
        let settings = Settings {
            config_path: PathBuf::new(),
            temp_archive_path: PathBuf::new(),
            local_backups_path: PathBuf::new(),
            compression_magnitude: 1,
            cron: "*/5 * * * *".into(),
        };
        let services = vec![
            BackupService::new("defaulted".into(), vec![], vec![], None, true),
            BackupService::new(
                "overridden".into(),
                vec![],
                vec![],
                Some("15 * * * *".into()),
                true,
            ),
        ];

        let scheduled = prepare_schedules(&settings, services).unwrap();

        assert_eq!(scheduled[0].expression, "*/5 * * * *");
        assert_eq!(scheduled[1].expression, "15 * * * *");
        assert!(scheduled.iter().all(|service| {
            service
                .next_run
                .as_ref()
                .is_some_and(|run| run > &Local::now())
        }));
    }

    #[test]
    fn scheduler_rejects_non_five_field_cron_expressions() {
        assert!(parse_cron_expression("0 0 * * *").is_ok());
        assert!(parse_cron_expression("0 0 0 * * *").is_err());
        assert!(parse_cron_expression("invalid").is_err());
    }

    #[test]
    fn trigger_backups_skips_services_when_include_is_false() {
        let settings = Settings {
            config_path: std::env::temp_dir().join("unused-config"),
            temp_archive_path: std::env::temp_dir()
                .join(format!("dbackup-{}", uuid::Uuid::new_v4())),
            local_backups_path: std::env::temp_dir().join("unused-local"),
            compression_magnitude: 1,
            cron: "0 0 * * *".into(),
        };
        let service = BackupService::new("excluded".into(), vec![], vec![], None, false);

        trigger_backups(&settings, std::slice::from_ref(&service)).unwrap();
    }

    #[test]
    fn trigger_backups_reports_failures_continues_destinations_and_cleans_archives() {
        use crate::core::destination::Destination;
        use crate::core::target::{FileSource, FileTarget};

        let root = std::env::temp_dir().join(format!("dbackup-run-{}", uuid::Uuid::new_v4()));
        let source = root.join("source.txt");
        let temp_archive_path = root.join("archives");
        let report_path = root.join("backup_report.log");
        fs::create_dir_all(&root).unwrap();
        fs::write(&source, b"backup data").unwrap();

        let missing_token = || {
            Destination::Telegram(TelegramDestination::new(
                1,
                root.join(format!("missing-token-{}", uuid::Uuid::new_v4()))
                    .display()
                    .to_string(),
            ))
        };
        let service = BackupService::new(
            "continuation-test".into(),
            vec![missing_token(), missing_token()],
            vec![
                Target::File(FileTarget::new(FileSource::HostPath {
                    path: root.join("missing"),
                })),
                Target::File(FileTarget::new(FileSource::HostPath { path: source })),
            ],
            None,
            true,
        );
        let settings = Settings {
            config_path: root.clone(),
            temp_archive_path: temp_archive_path.clone(),
            local_backups_path: root.join("local"),
            compression_magnitude: 1,
            cron: "0 0 * * *".into(),
        };

        let result = trigger_backups_with_report(
            &settings,
            std::slice::from_ref(&service),
            &report_path,
        );
        let report = fs::read_to_string(&report_path).unwrap();

        assert!(matches!(result, Err(ConfigError::BackupFailures(_))));
        assert!(report.contains("target 1 failed"));
        assert!(report.contains("destination 1, target 2 failed"));
        assert!(report.contains("destination 2, target 2 failed"));
        assert_eq!(
            fs::read_dir(&temp_archive_path).unwrap().count(),
            0,
            "generated archives should be removed after all destinations were attempted"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
