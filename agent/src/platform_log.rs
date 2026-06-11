use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static GLOBAL_POLICY: OnceLock<Mutex<LogPolicy>> = OnceLock::new();
static LOG_WRITE_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static LOG_FILTER_HANDLE: OnceLock<
    tracing_subscriber::reload::Handle<tracing_subscriber::EnvFilter, tracing_subscriber::Registry>,
> = OnceLock::new();

pub const AGENT_SERVICE_LOG_FILE: &str = "lightai-agent.log";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LogPolicy {
    #[serde(default = "default_log_dir")]
    pub log_dir: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_log_max_file_bytes")]
    pub log_max_file_bytes: u64,
    #[serde(default = "default_log_retention_files")]
    pub log_retention_files: usize,
    #[serde(default = "default_log_retention_days")]
    pub log_retention_days: u64,
    #[serde(default = "default_log_file")]
    pub log_file: String,
}

impl Default for LogPolicy {
    fn default() -> Self {
        Self {
            log_dir: "logs".to_string(),
            log_level: "info".to_string(),
            log_max_file_bytes: 100 * 1024 * 1024,
            log_retention_files: 20,
            log_retention_days: 14,
            log_file: AGENT_SERVICE_LOG_FILE.to_string(),
        }
    }
}

fn default_log_dir() -> String {
    LogPolicy::default().log_dir
}

fn default_log_level() -> String {
    LogPolicy::default().log_level
}

fn default_log_max_file_bytes() -> u64 {
    LogPolicy::default().log_max_file_bytes
}

fn default_log_retention_files() -> usize {
    LogPolicy::default().log_retention_files
}

fn default_log_retention_days() -> u64 {
    LogPolicy::default().log_retention_days
}

fn default_log_file() -> String {
    AGENT_SERVICE_LOG_FILE.to_string()
}

pub fn validate_policy(policy: &LogPolicy) -> anyhow::Result<()> {
    validate_log_dir(&policy.log_dir)?;
    validate_log_file_name(&policy.log_file)?;
    match policy.log_level.as_str() {
        "error" | "warn" | "info" | "debug" | "trace" => {}
        _ => anyhow::bail!("log_level is invalid"),
    }
    if policy.log_max_file_bytes == 0 || policy.log_max_file_bytes > 1024 * 1024 * 1024 {
        anyhow::bail!("log_max_file_bytes must be between 1 and 1073741824");
    }
    if policy.log_retention_files == 0 || policy.log_retention_files > 100 {
        anyhow::bail!("log_retention_files must be between 1 and 100");
    }
    if policy.log_retention_days > 3650 {
        anyhow::bail!("log_retention_days must be between 0 and 3650");
    }
    Ok(())
}

pub fn set_global(policy: LogPolicy) {
    let lock = GLOBAL_POLICY.get_or_init(|| Mutex::new(LogPolicy::default()));
    if let Ok(mut current) = lock.lock() {
        *current = policy;
    }
}

pub fn global() -> LogPolicy {
    GLOBAL_POLICY
        .get_or_init(|| Mutex::new(LogPolicy::default()))
        .lock()
        .map(|policy| policy.clone())
        .unwrap_or_default()
}

pub fn set_filter_handle(
    handle: tracing_subscriber::reload::Handle<
        tracing_subscriber::EnvFilter,
        tracing_subscriber::Registry,
    >,
) {
    let _ = LOG_FILTER_HANDLE.set(handle);
}

pub fn reload_level(level: &str) -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_new(level)?;
    if let Some(handle) = LOG_FILTER_HANDLE.get() {
        handle
            .reload(filter)
            .map_err(|error| anyhow::anyhow!("failed to reload tracing level: {error}"))?;
    }
    Ok(())
}

pub fn validate_log_dir(value: &str) -> anyhow::Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('\0') {
        anyhow::bail!("log_dir is invalid");
    }
    let path = Path::new(trimmed);
    if path.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir | std::path::Component::RootDir
        )
    }) && trimmed == "/"
    {
        anyhow::bail!("log_dir is dangerous");
    }
    Ok(())
}

pub fn validate_log_file_name(value: &str) -> anyhow::Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || matches!(trimmed, "." | "..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || Path::new(trimmed).is_absolute()
    {
        anyhow::bail!("logging.file must be a safe file name without path components");
    }
    Ok(())
}

pub async fn append(
    policy: &LogPolicy,
    file_name: &str,
    level: &str,
    message: &str,
) -> anyhow::Result<()> {
    if !level_enabled(&policy.log_level, level) {
        return Ok(());
    }
    validate_policy(policy)?;
    let _guard = LOG_WRITE_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let dir = prepare_dir(&policy.log_dir).await?;
    let file_path = safe_log_file(&dir, resolve_file_name(policy, file_name))?;
    let line = format_main_log_line(level, "lightai_agent", message);
    rotate_if_needed(&file_path, policy, line.len() as u64).await?;
    tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file_path)
        .await?
        .write_all(line.as_bytes())
        .await?;
    cleanup_retention(&file_path, policy).await?;
    Ok(())
}

fn format_main_log_line(level: &str, target: &str, message: &str) -> String {
    let message = sanitize(message).replace(['\r', '\n', '\t'], " ");
    format!(
        "{} {:>5} {}: {}\n",
        format_timestamp(),
        level.to_ascii_uppercase(),
        target,
        message.trim()
    )
}

pub async fn read_tail(
    policy: &LogPolicy,
    file_name: &str,
    max_bytes: usize,
) -> anyhow::Result<String> {
    validate_policy(policy)?;
    let dir = prepare_dir(&policy.log_dir).await?;
    let file_path = safe_log_file(&dir, resolve_file_name(policy, file_name))?;
    let bytes = match tokio::fs::read(&file_path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    let start = bytes.len().saturating_sub(max_bytes);
    Ok(sanitize(&String::from_utf8_lossy(&bytes[start..])))
}

pub async fn read_tail_existing(
    policy: &LogPolicy,
    file_name: &str,
    max_bytes: usize,
) -> anyhow::Result<String> {
    validate_policy(policy)?;
    let dir = prepare_dir(&policy.log_dir).await?;
    let file_path = safe_log_file(&dir, resolve_file_name(policy, file_name))?;
    let bytes = match tokio::fs::read(&file_path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!("{}", missing_log_message(file_name))
        }
        Err(error) => return Err(error.into()),
    };
    let start = bytes.len().saturating_sub(max_bytes);
    Ok(sanitize(&String::from_utf8_lossy(&bytes[start..])))
}

pub fn sanitize(value: &str) -> String {
    value
        .lines()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            if [
                "token",
                "password",
                "passwd",
                "authorization",
                "bearer",
                "api key",
                "api_key",
                "apikey",
                "secret",
                "private key",
            ]
            .iter()
            .any(|needle| lower.contains(needle))
            {
                "[redacted sensitive log line]".to_string()
            } else {
                line.chars().take(1000).collect()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn sanitize_summary(value: &str, max_chars: usize) -> String {
    let sanitized = sanitize(value).replace(['\r', '\n', '\t'], " ");
    let mut output = sanitized.chars().take(max_chars).collect::<String>();
    if sanitized.chars().count() > max_chars {
        output.push_str(" [truncated]");
    }
    output
}

#[derive(Clone)]
pub struct MainLogWriter {
    policy: LogPolicy,
}

pub struct BufferedLogWriter {
    policy: LogPolicy,
    buffer: Vec<u8>,
}

pub fn main_log_writer(policy: LogPolicy) -> MainLogWriter {
    MainLogWriter { policy }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for MainLogWriter {
    type Writer = BufferedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        BufferedLogWriter {
            policy: policy_with_configured_path(&self.policy),
            buffer: Vec::new(),
        }
    }
}

impl std::io::Write for BufferedLogWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.buffer.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for BufferedLogWriter {
    fn drop(&mut self) {
        if self.buffer.is_empty() {
            return;
        }
        let content = normalize_tracing_event(&self.buffer);
        if !content.is_empty() {
            let _ = append_tracing_event(&self.policy, content.as_bytes());
        }
    }
}

fn normalize_tracing_event(buffer: &[u8]) -> String {
    let content = sanitize(&String::from_utf8_lossy(buffer));
    let content = content.replace(['\r', '\n', '\t'], " ");
    let content = content.trim();
    if content.is_empty() {
        String::new()
    } else {
        format!("{content}\n")
    }
}

fn policy_with_configured_path(configured: &LogPolicy) -> LogPolicy {
    let mut policy = GLOBAL_POLICY
        .get()
        .and_then(|lock| lock.lock().ok().map(|policy| policy.clone()))
        .unwrap_or_else(|| configured.clone());
    policy.log_dir = configured.log_dir.clone();
    policy.log_file = configured.log_file.clone();
    policy
}

fn append_tracing_event(policy: &LogPolicy, content: &[u8]) -> std::io::Result<()> {
    static TRACE_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _guard = TRACE_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| std::io::Error::other("tracing log lock poisoned"))?;
    std::fs::create_dir_all(&policy.log_dir)?;
    let path = Path::new(&policy.log_dir).join(&policy.log_file);
    if std::fs::metadata(&path)
        .map(|metadata| metadata.len() + content.len() as u64 > policy.log_max_file_bytes)
        .unwrap_or(false)
    {
        let rotated = next_sync_rotated_path(&path);
        std::fs::rename(&path, rotated)?;
    }
    use std::io::Write;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(content)?;
    cleanup_sync_retention(policy)
}

fn next_sync_rotated_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("log");
    let stamp = format_archive_timestamp();
    let mut sequence = 0usize;
    loop {
        let suffix = if sequence == 0 {
            stamp.clone()
        } else {
            format!("{stamp}.{sequence}")
        };
        let candidate = path.with_file_name(format!("{file_name}.{suffix}"));
        if !candidate.exists() {
            return candidate;
        }
        sequence += 1;
    }
}

fn cleanup_sync_retention(policy: &LogPolicy) -> std::io::Result<()> {
    let dir = Path::new(&policy.log_dir);
    let prefix = format!("{}.", policy.log_file);
    let cutoff = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(
            policy.log_retention_days * 86_400,
        ))
        .unwrap_or(std::time::UNIX_EPOCH);
    let mut archives = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            if modified < cutoff {
                let _ = std::fs::remove_file(entry.path());
                None
            } else {
                Some((entry.path(), modified))
            }
        })
        .collect::<Vec<_>>();
    archives.sort_by_key(|(_, modified)| *modified);
    let excess = archives.len().saturating_sub(policy.log_retention_files);
    for (archive, _) in archives.into_iter().take(excess) {
        let _ = std::fs::remove_file(archive);
    }
    Ok(())
}

async fn prepare_dir(value: &str) -> anyhow::Result<PathBuf> {
    let path = PathBuf::from(value);
    if let Ok(metadata) = tokio::fs::symlink_metadata(&path).await {
        if metadata.file_type().is_symlink() {
            anyhow::bail!("log directory must not be a symlink");
        }
        if !metadata.is_dir() {
            anyhow::bail!("log path is not a directory");
        }
    }
    tokio::fs::create_dir_all(&path).await?;
    Ok(path)
}

fn safe_log_file(dir: &Path, file_name: &str) -> anyhow::Result<PathBuf> {
    validate_log_file_name(file_name)?;
    Ok(dir.join(file_name))
}

fn resolve_file_name<'a>(policy: &'a LogPolicy, requested: &'a str) -> &'a str {
    if requested == AGENT_SERVICE_LOG_FILE {
        &policy.log_file
    } else {
        requested
    }
}

fn missing_log_message(file_name: &str) -> String {
    if file_name == AGENT_SERVICE_LOG_FILE {
        "Agent log file not found: logs/lightai-agent.log".to_string()
    } else {
        format!("Log file not found: logs/{file_name}")
    }
}

async fn rotate_if_needed(
    path: &Path,
    policy: &LogPolicy,
    incoming_bytes: u64,
) -> anyhow::Result<()> {
    let current_size = tokio::fs::metadata(path)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if current_size + incoming_bytes <= policy.log_max_file_bytes {
        return Ok(());
    }
    if tokio::fs::metadata(path).await.is_ok() {
        tokio::fs::rename(path, timestamped_rotated_path(path).await).await?;
    }
    Ok(())
}

async fn cleanup_retention(path: &Path, policy: &LogPolicy) -> anyhow::Result<()> {
    let mut archives = rotated_archives(path).await?;
    let cutoff = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(
            policy.log_retention_days * 86_400,
        ))
        .unwrap_or(std::time::UNIX_EPOCH);
    for (archive, modified) in &archives {
        if *modified < cutoff {
            let _ = tokio::fs::remove_file(archive).await;
        }
    }
    archives = rotated_archives(path).await?;
    archives.sort_by_key(|(_, modified)| *modified);
    let excess = archives.len().saturating_sub(policy.log_retention_files);
    for (archive, _) in archives.into_iter().take(excess) {
        let _ = tokio::fs::remove_file(archive).await;
    }
    Ok(())
}

async fn timestamped_rotated_path(path: &Path) -> PathBuf {
    let file_name = path.file_name().and_then(|v| v.to_str()).unwrap_or("log");
    let stamp = format_archive_timestamp();
    let mut candidate = path.with_file_name(format!("{file_name}.{stamp}"));
    let mut sequence = 1usize;
    while tokio::fs::metadata(&candidate).await.is_ok() {
        candidate = path.with_file_name(format!("{file_name}.{stamp}.{sequence}"));
        sequence += 1;
    }
    candidate
}

async fn rotated_archives(path: &Path) -> anyhow::Result<Vec<(PathBuf, std::time::SystemTime)>> {
    let Some(dir) = path.parent() else {
        return Ok(Vec::new());
    };
    let prefix = format!(
        "{}.",
        path.file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("log")
    );
    let mut entries = tokio::fs::read_dir(dir).await?;
    let mut archives = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(&prefix) {
            let modified = entry
                .metadata()
                .await?
                .modified()
                .unwrap_or(std::time::UNIX_EPOCH);
            archives.push((entry.path(), modified));
        }
    }
    Ok(archives)
}

fn level_enabled(configured: &str, level: &str) -> bool {
    fn rank(level: &str) -> u8 {
        match level {
            "error" => 1,
            "warn" => 2,
            "info" => 3,
            "debug" => 4,
            "trace" => 5,
            _ => 3,
        }
    }
    rank(level) <= rank(configured)
}

fn format_timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let days_since_epoch = secs / 86400;
    let time_of_day = secs % 86400;
    let hours = time_of_day / 3600;
    let minutes = (time_of_day % 3600) / 60;
    let seconds = time_of_day % 60;
    let micros = now.subsec_micros();
    let (year, month, day) = civil_from_days(days_since_epoch as i64);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z",
        year, month, day, hours, minutes, seconds, micros
    )
}

fn format_archive_timestamp() -> String {
    format_timestamp()
        .replace(['-', ':'], "")
        .replace('T', "-")
        .trim_end_matches('Z')
        .to_string()
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + (era * 400);
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m, d)
}

use tokio::io::AsyncWriteExt;

#[cfg(test)]
mod tracing_writer_tests {
    use super::*;
    use std::io::Write;
    use tracing_subscriber::prelude::*;

    #[test]
    fn tracing_writer_appends_to_official_log_and_redacts_secrets() {
        let temp = tempfile::tempdir().unwrap();
        let policy = LogPolicy {
            log_dir: temp.path().to_string_lossy().into_owned(),
            log_file: "configured-agent.log".to_string(),
            ..LogPolicy::default()
        };
        let make_writer = main_log_writer(policy);
        let mut writer = tracing_subscriber::fmt::MakeWriter::make_writer(&make_writer);

        writer
            .write_all(b"heartbeat failed password=secret\n")
            .unwrap();
        drop(writer);

        let content = std::fs::read_to_string(temp.path().join("configured-agent.log")).unwrap();
        assert!(content.contains("[redacted sensitive log line]"));
        assert!(!content.contains("secret"));
        assert!(!temp.path().join(AGENT_SERVICE_LOG_FILE).exists());
    }

    #[test]
    fn tracing_events_each_occupy_exactly_one_line() {
        let temp = tempfile::tempdir().unwrap();
        let policy = LogPolicy {
            log_dir: temp.path().to_string_lossy().into_owned(),
            log_file: "configured-agent.log".to_string(),
            ..LogPolicy::default()
        };
        let make_writer = main_log_writer(policy);

        let mut first = tracing_subscriber::fmt::MakeWriter::make_writer(&make_writer);
        first
            .write_all(b"WARN first_event detail=first line\ncontinued\n")
            .unwrap();
        drop(first);
        let mut second = tracing_subscriber::fmt::MakeWriter::make_writer(&make_writer);
        second.write_all(b"ERROR second_event\n").unwrap();
        drop(second);

        let content = std::fs::read_to_string(temp.path().join("configured-agent.log")).unwrap();
        let lines = content.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2, "log content:\n{content}");
        assert!(lines[0].contains("first_event"));
        assert!(lines[0].contains("continued"));
        assert!(lines[1].contains("second_event"));
    }

    #[tokio::test]
    async fn compatibility_append_uses_tracing_style_single_line_format() {
        let temp = tempfile::tempdir().unwrap();
        let policy = LogPolicy {
            log_dir: temp.path().to_string_lossy().into_owned(),
            log_file: "configured-agent.log".to_string(),
            ..LogPolicy::default()
        };

        append(
            &policy,
            AGENT_SERVICE_LOG_FILE,
            "info",
            "agent_start field=one\n  gpu_key=metax:0",
        )
        .await
        .unwrap();

        let content = std::fs::read_to_string(temp.path().join("configured-agent.log")).unwrap();
        assert_eq!(content.lines().count(), 1);
        assert!(content.contains(" INFO lightai_agent: agent_start"));
        assert!(!content.contains("[INFO]"));
        assert!(!content.contains("\n  gpu_key="));
    }

    #[tokio::test]
    async fn main_log_mixes_no_formats_or_multiline_events() {
        let temp = tempfile::tempdir().unwrap();
        let policy = LogPolicy {
            log_dir: temp.path().to_string_lossy().into_owned(),
            log_file: "configured-agent.log".to_string(),
            ..LogPolicy::default()
        };
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(main_log_writer(policy.clone())),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("agent_tls_client_config");
        });
        append(
            &policy,
            AGENT_SERVICE_LOG_FILE,
            "info",
            "agent_start service=agent",
        )
        .await
        .unwrap();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(main_log_writer(policy)),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(gpu_keys = %"metax:0\n  metax:1", "gpu_probe_success");
        });

        let content = std::fs::read_to_string(temp.path().join("configured-agent.log")).unwrap();
        let lines = content.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 3, "log content:\n{content}");
        assert!(lines.iter().all(|line| !line.contains("[INFO]")));
        assert!(lines.iter().all(|line| !line.starts_with("  ")));
        assert!(!content.contains("\n  gpu_key="));
        assert!(!content.contains("\n  metax:1"));
    }
}
