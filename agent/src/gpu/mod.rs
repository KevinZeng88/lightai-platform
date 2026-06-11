use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::collector::{self, execute, registry::RegistryEntry};
use crate::models::GpuMetrics;

/// Configuration for the GPU collector pipeline.
///
/// GPU collection only uses directory-based collectors that are registered on
/// the Server and verified by script hash before execution.
#[derive(Debug, Clone)]
pub struct CollectorConfig {
    /// Root directory for script-based collectors.
    pub collector_root: Option<PathBuf>,
    pub collector_mode: String,
    pub collector_enabled: Vec<String>,
    pub collector_disabled: Vec<String>,
    pub collector_env: BTreeMap<String, BTreeMap<String, String>>,
    /// Server registry entries (pulled from heartbeat/config).
    pub collector_registry: Vec<RegistryEntry>,
    pub collector_timeout_secs: u64,
    pub collector_max_output_bytes: usize,
}

impl CollectorConfig {
    /// Build the directory-based collector config for the new framework.
    fn to_dir_config(&self) -> Option<collector::CollectorConfig> {
        self.collector_root
            .as_ref()
            .map(|root| collector::CollectorConfig {
                root: root.clone(),
                mode: if self.collector_mode == "auto" {
                    collector::CollectorMode::Auto
                } else {
                    collector::CollectorMode::Explicit
                },
                enabled: self.collector_enabled.clone(),
                disabled: self.collector_disabled.clone(),
                env: self.collector_env.clone(),
                timeout_secs: self.collector_timeout_secs,
                max_output_bytes: self.collector_max_output_bytes,
            })
    }
}

/// Aggregated GPU collector status for reporting to Server / Web.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectorStatus {
    /// No collector root configured — Agent will not execute any collector.
    NoCollectorConfigured,
    /// Collector(s) configured but all failed (every enabled collector had errors).
    CollectorConfiguredButFailed,
    /// Collector(s) ran successfully but discovered zero GPU devices.
    CollectorOkNoDevices,
    /// Collector(s) ran successfully and discovered GPU devices.
    CollectorOkDevicesFound,
}

#[derive(Debug)]
pub struct CollectionReport {
    pub gpus: Vec<GpuMetrics>,
    pub errors: Vec<String>,
    pub diagnostics: Vec<String>,
    pub status: CollectorStatus,
    pub summary: CollectionSummary,
}

#[derive(Debug, Clone, Default)]
pub struct CollectionSummary {
    pub collector_total: usize,
    pub collector_allowed: usize,
    pub collector_executed: usize,
    pub collector_skipped: usize,
    pub collector_not_available: usize,
    pub collector_failed: usize,
    pub devices_discovered: usize,
    pub metrics_collected: usize,
    pub warnings_count: usize,
    pub errors_count: usize,
    pub result: String,
    pub zero_device_reasons: Vec<String>,
}

impl CollectorStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NoCollectorConfigured => "no_collector_configured",
            Self::CollectorConfiguredButFailed => "collector_configured_but_failed",
            Self::CollectorOkNoDevices => "collector_ok_no_devices",
            Self::CollectorOkDevicesFound => "collector_ok_devices_found",
        }
    }
}

/// Determine collector status from config, errors, and discovered GPUs.
pub fn compute_collector_status(
    collector_root: Option<&str>,
    collector_errors: &[String],
    gpus: &[GpuMetrics],
) -> CollectorStatus {
    if collector_root.is_none() {
        return CollectorStatus::NoCollectorConfigured;
    }
    if !gpus.is_empty() {
        return CollectorStatus::CollectorOkDevicesFound;
    }
    if collector_errors.is_empty() {
        CollectorStatus::CollectorOkNoDevices
    } else {
        CollectorStatus::CollectorConfiguredButFailed
    }
}

/// Run all enabled script collectors and aggregate results.
///
/// - If no collector root is configured, no GPU script executes.
/// - A single failing collector never blocks the heartbeat.
pub async fn collect_gpus(config: &CollectorConfig) -> (Vec<GpuMetrics>, Vec<String>) {
    let report = collect_gpus_report(config).await;
    let mut messages = report.errors;
    messages.extend(report.diagnostics);
    (report.gpus, messages)
}

pub async fn collect_gpus_report(config: &CollectorConfig) -> CollectionReport {
    if let Some(dir_config) = config.to_dir_config() {
        return collect_via_dirs(&dir_config, &config.collector_registry).await;
    }

    CollectionReport {
        gpus: Vec::new(),
        errors: vec![
            "gpu collector root is not configured; no GPU collectors executed".to_string(),
        ],
        diagnostics: Vec::new(),
        status: CollectorStatus::NoCollectorConfigured,
        summary: CollectionSummary {
            errors_count: 1,
            result: "failed".to_string(),
            zero_device_reasons: vec!["collector_root_not_configured".to_string()],
            ..CollectionSummary::default()
        },
    }
}

/// Run directory-based collectors: scan, filter, execute discover+metrics, parse TSV, merge.
async fn collect_via_dirs(
    config: &collector::CollectorConfig,
    registry: &[RegistryEntry],
) -> CollectionReport {
    let mut gpus = Vec::new();
    let mut errors = Vec::new();
    let mut diagnostics = Vec::new();
    let mut successful_collectors = 0usize;
    let mut unavailable_collectors = 0usize;
    let dirs = collector::scan_collector_dirs(&config.root);
    let mut summary = CollectionSummary {
        collector_total: dirs.len(),
        ..CollectionSummary::default()
    };
    tracing::debug!(
        collector_root = %config.root.display(),
        mode = ?config.mode,
        scanned_dir_count = dirs.len(),
        found_collector_count = dirs.len(),
        "gpu_collector_scan"
    );

    let has_locally_selected_collector = dirs.iter().any(|dir| {
        !config.disabled.iter().any(|id| id == &dir.manifest.id)
            && (config.mode == collector::CollectorMode::Auto
                || config.enabled.iter().any(|id| id == &dir.manifest.id))
    });

    // Registry is required only when local config selects at least one collector.
    if registry.is_empty() && has_locally_selected_collector {
        errors.push(
            "collector registry is empty — no collectors will execute. \
             Register collector hashes via the Web collector registry page."
                .to_string(),
        );
    }

    for dir in dirs {
        let status = dir.check_enabled(config, registry);
        let enabled_matched = config.enabled.iter().any(|id| id == &dir.manifest.id);
        let disabled_matched = config.disabled.iter().any(|id| id == &dir.manifest.id);
        match status {
            collector::EnableStatus::Allowed => {
                summary.collector_allowed += 1;
                tracing::debug!(
                    collector_id = %dir.manifest.id,
                    mode = ?config.mode,
                    enabled_matched,
                    disabled_matched,
                    decision = "run",
                    "gpu_collector_decision"
                );
            }
            collector::EnableStatus::Disabled => {
                summary.collector_skipped += 1;
                tracing::debug!(
                    collector_id = %dir.manifest.id,
                    mode = ?config.mode,
                    enabled_matched,
                    disabled_matched,
                    decision = "skip",
                    skip_reason = "disabled",
                    "collector disabled in Agent config"
                );
                continue;
            }
            collector::EnableStatus::NotListed => {
                summary.collector_skipped += 1;
                tracing::debug!(
                    collector_id = %dir.manifest.id,
                    mode = ?config.mode,
                    enabled_matched,
                    disabled_matched,
                    decision = "skip",
                    skip_reason = "not_listed",
                    "collector not in explicit enabled list"
                );
                continue;
            }
            collector::EnableStatus::NotRegistered => {
                summary.collector_skipped += 1;
                summary.collector_failed += 1;
                tracing::warn!(
                    collector_id = %dir.manifest.id,
                    decision = "skip",
                    skip_reason = "registry_missing",
                    "gpu_collector_decision"
                );
                errors.push(format!(
                    "{} (id={}, version={}): collector not registered in Server registry — \
                     run 'lightai-agent collector inspect' and register via Web",
                    dir.manifest.id, dir.manifest.id, dir.manifest.version
                ));
                continue;
            }
            collector::EnableStatus::RegistryDisabled => {
                summary.collector_skipped += 1;
                summary.collector_failed += 1;
                errors.push(format!(
                    "{} (id={}, version={}): collector disabled in Server registry",
                    dir.manifest.id, dir.manifest.id, dir.manifest.version
                ));
                continue;
            }
            collector::EnableStatus::DiscoverHashMismatch => {
                summary.collector_skipped += 1;
                summary.collector_failed += 1;
                tracing::warn!(
                    collector_id = %dir.manifest.id,
                    decision = "skip",
                    skip_reason = "discover_hash_mismatch",
                    "gpu_collector_decision"
                );
                errors.push(format!(
                    "{}: discover.sh hash mismatch — script has changed since last registration. \
                     Re-run inspect and re-register.",
                    dir.manifest.id
                ));
                continue;
            }
            collector::EnableStatus::MetricsHashMismatch => {
                summary.collector_skipped += 1;
                summary.collector_failed += 1;
                tracing::warn!(
                    collector_id = %dir.manifest.id,
                    decision = "skip",
                    skip_reason = "metrics_hash_mismatch",
                    "gpu_collector_decision"
                );
                errors.push(format!(
                    "{}: metrics.sh hash mismatch — script has changed since last registration. \
                     Re-run inspect and re-register.",
                    dir.manifest.id
                ));
                continue;
            }
        }

        let collector_name = dir.manifest.id.clone();
        let collector_env = config.env.get(&collector_name);

        // Read scripts into memory.
        let discover_path = dir.dir_path.join(&dir.manifest.discover);
        let metrics_path = dir.dir_path.join(&dir.manifest.metrics);

        let discover_bytes = match std::fs::read(&discover_path) {
            Ok(b) => b,
            Err(e) => {
                errors.push(format!(
                    "{collector_name}: failed to read discover script: {e}"
                ));
                continue;
            }
        };
        let metrics_bytes = match std::fs::read(&metrics_path) {
            Ok(b) => b,
            Err(e) => {
                errors.push(format!(
                    "{collector_name}: failed to read metrics script: {e}"
                ));
                continue;
            }
        };

        // Validate hash again (TOCTOU defense — we already checked in is_enabled).
        let discover_hash = execute::sha256_hex(&discover_bytes);
        let metrics_hash = execute::sha256_hex(&metrics_bytes);

        let reg_entry = match registry
            .iter()
            .find(|r| r.id == dir.manifest.id && r.version == dir.manifest.version && r.enabled)
        {
            Some(e) => e,
            None => {
                errors.push(format!(
                    "{collector_name}: registry entry (id={}, version={}) missing or disabled",
                    dir.manifest.id, dir.manifest.version
                ));
                continue;
            }
        };
        if reg_entry.discover_sha256 != discover_hash {
            errors.push(format!(
                "{collector_name}: discover.sh hash mismatch (registry={}, local={})",
                reg_entry.discover_sha256, discover_hash
            ));
            continue;
        }
        if reg_entry.metrics_sha256 != metrics_hash {
            errors.push(format!(
                "{collector_name}: metrics.sh hash mismatch (registry={}, local={})",
                reg_entry.metrics_sha256, metrics_hash
            ));
            continue;
        }

        // Execute from memory (stdin).
        let discover_output = execute::execute_script_with_env(
            &discover_bytes,
            config.timeout_secs,
            config.max_output_bytes,
            64 * 1024,
            collector_env,
        )
        .await;
        summary.collector_executed += 1;
        tracing::debug!(
            collector_id = %collector_name,
            phase = "discover",
            timeout_secs = config.timeout_secs,
            env_keys = ?collector_env.map(|env| env.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            exit_status = ?discover_output.exit_code,
            stdout_bytes = discover_output.stdout.len(),
            stderr_bytes = discover_output.stderr.len(),
            duration_ms = discover_output.duration_ms,
            "gpu_collector_execution"
        );
        if discover_output.timed_out {
            errors.push(format!("{collector_name}: discover.sh timed out"));
            continue;
        }
        if discover_output.exit_code != Some(0) {
            errors.push(format!(
                "{collector_name}: discover.sh exited with {:?}: {}",
                discover_output.exit_code,
                discover_output.stderr.trim()
            ));
            continue;
        }

        let discovery = match collector::tsv::parse_discovery(&discover_output.stdout) {
            Ok(d) => d,
            Err(e) => {
                errors.push(format!("{collector_name}: discover parse error: {e}"));
                continue;
            }
        };
        tracing::debug!(
            collector_id = %collector_name,
            phase = "discover",
            status_count = discovery.diagnostics.status_count,
            device_count = discovery.diagnostics.device_count,
            parse_warning_count = discovery.diagnostics.warning_count,
            malformed_rows = discovery.diagnostics.malformed_rows,
            first_warning = ?discovery.diagnostics.first_warning,
            status = ?discovery.status,
            "gpu_collector_parse"
        );

        // If discovery reports not_available, skip metrics.
        if matches!(
            discovery.status,
            collector::tsv::CollectorStatus::NotAvailable
        ) {
            unavailable_collectors += 1;
            summary.collector_not_available += 1;
            summary
                .zero_device_reasons
                .push(format!("{collector_name}:status_not_available"));
            if let Some(ref msg) = discovery.status_message {
                diagnostics.push(format!("{collector_name}: {msg}"));
            }
            continue;
        }
        if matches!(discovery.status, collector::tsv::CollectorStatus::Error) {
            errors.push(format!(
                "{collector_name}: discovery reported error: {}",
                discovery
                    .status_message
                    .as_deref()
                    .unwrap_or("unknown error")
            ));
            continue;
        }

        let metrics_output = execute::execute_script_with_env(
            &metrics_bytes,
            config.timeout_secs,
            config.max_output_bytes,
            64 * 1024,
            collector_env,
        )
        .await;
        tracing::debug!(
            collector_id = %collector_name,
            phase = "metrics",
            timeout_secs = config.timeout_secs,
            env_keys = ?collector_env.map(|env| env.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            exit_status = ?metrics_output.exit_code,
            stdout_bytes = metrics_output.stdout.len(),
            stderr_bytes = metrics_output.stderr.len(),
            duration_ms = metrics_output.duration_ms,
            "gpu_collector_execution"
        );
        if metrics_output.timed_out {
            errors.push(format!("{collector_name}: metrics.sh timed out"));
            continue;
        }
        if metrics_output.exit_code != Some(0) {
            errors.push(format!(
                "{collector_name}: metrics.sh exited with {:?}: {}",
                metrics_output.exit_code,
                metrics_output.stderr.trim()
            ));
            continue;
        }

        let metrics = match collector::tsv::parse_metrics(&metrics_output.stdout) {
            Ok(m) => m,
            Err(e) => {
                errors.push(format!("{collector_name}: metrics parse error: {e}"));
                continue;
            }
        };
        tracing::debug!(
            collector_id = %collector_name,
            phase = "metrics",
            status_count = metrics.diagnostics.status_count,
            metric_count = metrics.diagnostics.metric_count,
            parse_warning_count = metrics.diagnostics.warning_count,
            malformed_rows = metrics.diagnostics.malformed_rows,
            first_warning = ?metrics.diagnostics.first_warning,
            status = ?metrics.status,
            "gpu_collector_parse"
        );
        summary.metrics_collected += metrics.samples.len();
        summary.warnings_count +=
            discovery.diagnostics.warning_count + metrics.diagnostics.warning_count;
        if matches!(
            metrics.status,
            collector::tsv::CollectorStatus::NotAvailable
        ) {
            unavailable_collectors += 1;
            summary.collector_not_available += 1;
            if let Some(ref msg) = metrics.status_message {
                diagnostics.push(format!("{collector_name}: {msg}"));
            }
            continue;
        }
        if matches!(metrics.status, collector::tsv::CollectorStatus::Error) {
            errors.push(format!(
                "{collector_name}: metrics reported error: {}",
                metrics.status_message.as_deref().unwrap_or("unknown error")
            ));
            continue;
        }

        // Merge discovery + metrics into GpuMetrics.
        let mut device_gpus = collector::tsv::merge_into_gpu_metrics(
            &discovery,
            &metrics,
            &collector_name,
            &mut errors,
        );
        gpus.append(&mut device_gpus);
        if discovery.devices.is_empty() {
            let reason = if discover_output.stdout.trim().is_empty() {
                "discover_stdout_empty"
            } else if discovery.diagnostics.malformed_rows > 0 {
                "malformed_device_rows"
            } else if !metrics.samples.is_empty() {
                "metrics_without_devices"
            } else {
                "no_device_rows"
            };
            summary
                .zero_device_reasons
                .push(format!("{collector_name}:{reason}"));
            tracing::warn!(
                collector_id = %collector_name,
                zero_device_reason = reason,
                "gpu_collector_zero_devices"
            );
        }
        successful_collectors += 1;
    }

    let status = if !gpus.is_empty() {
        CollectorStatus::CollectorOkDevicesFound
    } else if successful_collectors > 0 || unavailable_collectors > 0 || errors.is_empty() {
        CollectorStatus::CollectorOkNoDevices
    } else {
        CollectorStatus::CollectorConfiguredButFailed
    };
    summary.devices_discovered = gpus.len();
    summary.errors_count = errors.len();
    summary.result = match status {
        CollectorStatus::CollectorOkDevicesFound
            if summary.collector_failed > 0 || summary.collector_not_available > 0 =>
        {
            "partial"
        }
        CollectorStatus::CollectorOkDevicesFound => "success",
        CollectorStatus::CollectorOkNoDevices => "no_devices",
        _ => "failed",
    }
    .to_string();
    tracing::debug!(
        collector_total = summary.collector_total,
        collector_allowed = summary.collector_allowed,
        collector_executed = summary.collector_executed,
        collector_skipped = summary.collector_skipped,
        collector_not_available = summary.collector_not_available,
        collector_failed = summary.collector_failed,
        devices_discovered = summary.devices_discovered,
        metrics_collected = summary.metrics_collected,
        warnings_count = summary.warnings_count,
        errors_count = summary.errors_count,
        result = %summary.result,
        zero_device_reasons = ?summary.zero_device_reasons,
        "gpu_probe_summary"
    );

    CollectionReport {
        gpus,
        errors,
        diagnostics,
        status,
        summary,
    }
}
