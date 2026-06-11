use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct RegisterRequest {
    pub name: String,
    pub hostname: String,
    pub agent_version: String,
    pub os: String,
    pub arch: String,
}

#[derive(Debug, Deserialize)]
pub struct RegisterResponse {
    pub node_id: String,
    pub agent_token: String,
    pub runtime_config: RuntimeConfigMetadata,
}

#[derive(Debug, Deserialize)]
pub struct HeartbeatResponse {
    pub config_version: Option<i64>,
    pub config_updated_at: Option<i64>,
    pub config_hash: Option<String>,
    #[serde(default)]
    pub collector_registry: Vec<crate::collector::registry::RegistryEntry>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct RuntimeConfigMetadata {
    pub config_version: i64,
    pub config_updated_at: Option<i64>,
    pub config_hash: String,
}

#[derive(Debug, Deserialize)]
pub struct AgentRuntimeConfigFetchResponse {
    pub config_version: i64,
    pub config_updated_at: Option<i64>,
    pub config_hash: String,
    pub desired_runtime_config: AgentRuntimeConfigPatch,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RuntimeLoggingConfigPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_size_mb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_files: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RuntimeGpuCollectorsConfigPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, BTreeMap<String, String>>>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AgentRuntimeConfigPatch {
    pub config_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heartbeat_interval_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_poll_interval_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_refresh_interval_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics_sample_interval_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment_check_timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_model_dirs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collector_timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collector_max_output_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logging: Option<RuntimeLoggingConfigPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_collectors: Option<RuntimeGpuCollectorsConfigPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_config_updated_at: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuntimeLoggingConfig {
    pub level: String,
    pub max_size_mb: u64,
    pub retention_days: u64,
    pub max_files: usize,
}

impl Default for RuntimeLoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".to_string(),
            max_size_mb: 100,
            retention_days: 14,
            max_files: 20,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RuntimeGpuCollectorsConfig {
    pub mode: String,
    #[serde(default)]
    pub enabled: Vec<String>,
    #[serde(default)]
    pub disabled: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for RuntimeGpuCollectorsConfig {
    fn default() -> Self {
        Self {
            mode: "explicit".to_string(),
            enabled: Vec::new(),
            disabled: Vec::new(),
            env: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AgentRuntimeConfig {
    pub config_version: i64,
    pub heartbeat_interval_secs: u64,
    pub metrics_sample_interval_secs: u64,
    #[serde(default)]
    pub task_poll_interval_secs: u64,
    #[serde(default)]
    pub config_refresh_interval_secs: u64,
    pub command_timeout_secs: u64,
    pub environment_check_timeout_secs: u64,
    #[serde(default)]
    pub allowed_model_dirs: Vec<String>,
    #[serde(default = "default_collector_timeout_secs")]
    pub collector_timeout_secs: u64,
    #[serde(default = "default_collector_max_output_bytes")]
    pub collector_max_output_bytes: usize,
    pub logging: RuntimeLoggingConfig,
    pub gpu_collectors: RuntimeGpuCollectorsConfig,
    pub last_config_updated_at: Option<i64>,
}

impl Default for AgentRuntimeConfig {
    fn default() -> Self {
        Self {
            config_version: 0,
            heartbeat_interval_secs: 5,
            metrics_sample_interval_secs: 10,
            task_poll_interval_secs: 2,
            config_refresh_interval_secs: 10,
            command_timeout_secs: 5,
            environment_check_timeout_secs: 5,
            allowed_model_dirs: Vec::new(),
            collector_timeout_secs: default_collector_timeout_secs(),
            collector_max_output_bytes: default_collector_max_output_bytes(),
            logging: RuntimeLoggingConfig::default(),
            gpu_collectors: RuntimeGpuCollectorsConfig::default(),
            last_config_updated_at: None,
        }
    }
}

impl AgentRuntimeConfig {
    pub fn validate(&self) -> anyhow::Result<()> {
        for (name, value, min) in [
            ("heartbeat_interval_secs", self.heartbeat_interval_secs, 2),
            ("task_poll_interval_secs", self.task_poll_interval_secs, 1),
            (
                "config_refresh_interval_secs",
                self.config_refresh_interval_secs,
                5,
            ),
            (
                "metrics_sample_interval_secs",
                self.metrics_sample_interval_secs,
                1,
            ),
        ] {
            if !(min..=3600).contains(&value) {
                anyhow::bail!("{name} must be between {min} and 3600");
            }
        }
        if !(1..=86_400).contains(&self.command_timeout_secs) {
            anyhow::bail!("command_timeout_secs must be between 1 and 86400");
        }
        if !(3..=120).contains(&self.environment_check_timeout_secs) {
            anyhow::bail!("environment_check_timeout_secs must be between 3 and 120");
        }
        if !(1..=86_400).contains(&self.collector_timeout_secs) {
            anyhow::bail!("collector_timeout_secs must be between 1 and 86400");
        }
        if self.collector_max_output_bytes == 0
            || self.collector_max_output_bytes > 16 * 1024 * 1024
        {
            anyhow::bail!("collector_max_output_bytes must be between 1 and 16777216");
        }
        if !matches!(
            self.logging.level.as_str(),
            "error" | "warn" | "info" | "debug"
        ) {
            anyhow::bail!("logging.level must be error, warn, info, or debug");
        }
        if !(10..=2048).contains(&self.logging.max_size_mb) {
            anyhow::bail!("logging.max_size_mb must be between 10 and 2048");
        }
        if !(1..=365).contains(&self.logging.retention_days) {
            anyhow::bail!("logging.retention_days must be between 1 and 365");
        }
        if !(1..=200).contains(&self.logging.max_files) {
            anyhow::bail!("logging.max_files must be between 1 and 200");
        }
        if !matches!(self.gpu_collectors.mode.as_str(), "explicit" | "auto") {
            anyhow::bail!("gpu_collectors.mode must be explicit or auto");
        }
        if self
            .gpu_collectors
            .enabled
            .iter()
            .any(|id| self.gpu_collectors.disabled.contains(id))
        {
            anyhow::bail!("gpu_collectors enabled and disabled lists must not overlap");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EffectiveLoggingConfig {
    pub level: String,
    pub max_size_mb: u64,
    pub retention_days: u64,
    pub max_files: usize,
    pub dir: String,
    pub file: String,
    pub append: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EffectiveGpuCollectorsConfig {
    pub root: Option<String>,
    pub mode: String,
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
    pub env_keys: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EffectiveRuntimeConfig {
    pub config_version: i64,
    pub source: String,
    pub applied_status: String,
    pub requires_restart_fields: Vec<String>,
    pub last_apply_error: Option<String>,
    pub heartbeat_interval_secs: u64,
    pub task_poll_interval_secs: u64,
    pub config_refresh_interval_secs: u64,
    pub metrics_sample_interval_secs: u64,
    pub command_timeout_secs: u64,
    pub environment_check_timeout_secs: u64,
    pub allowed_model_dirs: Vec<String>,
    pub collector_timeout_secs: u64,
    pub collector_max_output_bytes: usize,
    pub logging: EffectiveLoggingConfig,
    pub gpu_collectors: EffectiveGpuCollectorsConfig,
    pub last_config_updated_at: Option<i64>,
}

fn default_collector_timeout_secs() -> u64 {
    5
}

fn default_collector_max_output_bytes() -> usize {
    1024 * 1024
}

#[derive(Debug, Serialize)]
pub struct HeartbeatRequest {
    pub node_id: String,
    pub sampled_at: i64,
    pub metrics: NodeMetrics,
    pub gpus: Vec<GpuMetrics>,
    pub collector_errors: Vec<String>,
    pub collector_diagnostics: Vec<String>,
    /// Aggregated GPU collector status for the current heartbeat cycle.
    /// One of: "no_collector_configured", "collector_configured_but_failed",
    /// "collector_ok_no_devices", "collector_ok_devices_found".
    pub collector_status: String,
    pub effective_runtime_config: EffectiveRuntimeConfig,
    pub managed_instances: Vec<ManagedInstanceReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedInstanceReport {
    pub instance_id: String,
    pub status: String,
    pub message: String,
    pub process_id: Option<i64>,
    pub process_ref: Option<String>,
    pub base_url: Option<String>,
    pub endpoint_url: Option<String>,
    pub command: Option<String>,
    pub log_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NodeMetrics {
    pub cpu_usage_percent: Option<f64>,
    pub memory_total_bytes: Option<i64>,
    pub memory_used_bytes: Option<i64>,
    pub disk_total_bytes: Option<i64>,
    pub disk_used_bytes: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GpuMetrics {
    pub gpu_key: String,
    pub gpu_index: Option<i64>,
    pub vendor: String,
    pub name: String,
    pub uuid: Option<String>,
    pub driver_version: Option<String>,
    pub memory_total_bytes: Option<i64>,
    pub memory_used_bytes: Option<i64>,
    pub utilization_percent: Option<f64>,
    pub temperature_celsius: Option<f64>,
    pub power_watts: Option<f64>,
    pub collector: String,
    pub raw_json: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AgentTaskPollRequest {
    pub node_id: String,
    pub current_config_version: i64,
}

#[derive(Debug, Deserialize)]
pub struct AgentTaskPollResponse {
    pub task: Option<AgentTask>,
}

#[derive(Debug, Deserialize)]
pub struct AgentTask {
    pub id: String,
    pub kind: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct AgentTaskResultRequest {
    pub node_id: String,
    pub status: String,
    pub result: serde_json::Value,
}
