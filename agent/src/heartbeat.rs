use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use tokio::sync::RwLock;
use tokio::time::{sleep, Duration};

use crate::client::ServerClient;
use crate::config::Config;
use crate::gpu;
use crate::managed_process;
use crate::metrics::MetricsCollector;
use crate::models::{
    AgentRuntimeConfigPatch, EffectiveGpuCollectorsConfig, EffectiveLoggingConfig,
    EffectiveRuntimeConfig, HeartbeatRequest, RegisterRequest, RuntimeConfigMetadata,
};
use crate::platform_log::{self, LogPolicy, AGENT_SERVICE_LOG_FILE};
use crate::state::{self, AgentState};

/// Guard: "managed store recovery" log fires at most once per process lifetime.
static MANAGED_STORE_RECOVERY_LOGGED: AtomicBool = AtomicBool::new(false);
static LAST_FALLBACK_FETCH_AT: AtomicI64 = AtomicI64::new(0);
const RUNTIME_CONFIG_FALLBACK_FETCH_SECS: i64 = 300;

#[derive(Debug)]
struct FetchedRuntimeConfig {
    patch: AgentRuntimeConfigPatch,
    metadata: RuntimeConfigMetadata,
    fetched_at: i64,
}

pub async fn run(config: Config, runtime_config: Arc<RwLock<RuntimeConfig>>) {
    let mut metrics_collector = MetricsCollector::new();
    let mut gpu_log_state = GpuProbeLogState::default();

    loop {
        let snapshot = runtime_config.read().await.clone();
        let sleep_secs = match run_once(
            &config,
            &snapshot,
            &mut metrics_collector,
            &mut gpu_log_state,
        )
        .await
        {
            Ok((next_config, new_registry, fetched_registry, seen_metadata)) => {
                let mut runtime = runtime_config.write().await;
                if let Some(metadata) = seen_metadata {
                    runtime.last_seen_config_version = Some(metadata.config_version);
                    runtime.last_seen_config_hash = Some(metadata.config_hash);
                }
                if let Some(next_config) = next_config {
                    if let Err(error) = runtime.apply_fetched_server_config(next_config) {
                        tracing::warn!(error = %error, "runtime_config_apply_failed");
                    }
                }
                // Prefer the dedicated fetch result (freshest), fall back to
                // heartbeat response registry.
                let merged_registry =
                    if let Some(fetched) = fetched_registry.filter(|r| !r.is_empty()) {
                        fetched
                    } else if let Some(hr) = new_registry.filter(|r| !r.is_empty()) {
                        hr
                    } else {
                        runtime.collector_registry.clone()
                    };
                runtime.collector_registry = merged_registry;
                runtime.heartbeat_interval_secs
            }
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "heartbeat cycle failed");
                snapshot.heartbeat_interval_secs
            }
        };
        sleep(Duration::from_secs(sleep_secs)).await;
    }
}

async fn run_once(
    config: &Config,
    runtime_config: &RuntimeConfig,
    metrics_collector: &mut MetricsCollector,
    gpu_log_state: &mut GpuProbeLogState,
) -> anyhow::Result<(
    Option<FetchedRuntimeConfig>,
    Option<Vec<crate::collector::registry::RegistryEntry>>,
    Option<Vec<crate::collector::registry::RegistryEntry>>,
    Option<RuntimeConfigMetadata>,
)> {
    let heartbeat_started = std::time::Instant::now();
    let client = ServerClient::new(
        config.server_url.clone(),
        config.ca_cert_path.as_deref(),
        config.insecure_skip_tls_verify,
    )?;
    // Recover only persisted managed process records from the managed store.
    // Do not scan externally started processes or recover non-persisted registrations.
    // Each record validated via /proc/{pid}/stat start_time to prevent PID reuse false positives.
    let mut agent_state = match state::load(&config.state_path).await? {
        Some(state) => {
            // Log managed store recovery at most once per process lifetime.
            if !MANAGED_STORE_RECOVERY_LOGGED.swap(true, Ordering::Relaxed) {
                let store_path = managed_process::store_path_from_state_path(&config.state_path);
                if let Ok(records) = managed_process::load(&store_path).await {
                    if !records.is_empty() {
                        let _ = platform_log::append(
                            &runtime_config.log_policy,
                            AGENT_SERVICE_LOG_FILE,
                            "info",
                            &format!(
                                "Agent recovered {} managed instance record(s) after startup",
                                records.len()
                            ),
                        )
                        .await;
                    }
                }
            }
            state
        }
        None => {
            let registered = register(&client, config).await?;
            registered.state
        }
    };

    // ── Fetch collector registry from Server before GPU collection ──
    // The registry from the heartbeat response arrives too late for the same
    // cycle (chicken-and-egg).  This dedicated fetch guarantees an up-to-date
    // registry before every GPU collection.
    let mut fetched_registry: Vec<crate::collector::registry::RegistryEntry> =
        runtime_config.collector_registry.clone();
    if runtime_config.collector_root.is_some() {
        match client
            .fetch_collector_registry(&agent_state.agent_token)
            .await
        {
            Ok(entries) => {
                log_registry_fetch_details(&runtime_config.log_policy, &entries).await;
                fetched_registry = entries;
            }
            Err(e) => {
                let _ = platform_log::append(
                    &runtime_config.log_policy,
                    AGENT_SERVICE_LOG_FILE,
                    "error",
                    &format!("GPU collector registry fetch failed: {e}"),
                )
                .await;
                // Fall back to cached registry; if empty, GPU collection will
                // report "registry empty".
            }
        }
    }

    // Build collector config with the freshly-fetched registry.
    let mut collector_cfg = runtime_config.to_collector_config();
    collector_cfg.collector_registry = fetched_registry.clone();
    let report = gpu::collect_gpus_report(&collector_cfg).await;
    log_gpu_probe_transition(gpu_log_state, &report);
    let collector_status = report.status;
    let gpus = report.gpus;
    let collector_errors = report.errors;
    let collector_diagnostics = report.diagnostics;

    // Enhance collector_errors with registry match details when relevant.
    let collector_errors = enhance_collector_errors(collector_errors, &fetched_registry);

    let managed_store_path = managed_process::store_path_from_state_path(&config.state_path);
    let managed_instances = managed_process::reports(Some(&managed_store_path)).await;

    let running_count = managed_instances
        .iter()
        .filter(|r| r.status == "running")
        .count();
    let failed_count = managed_instances
        .iter()
        .filter(|r| r.status == "failed")
        .count();
    if running_count > 0 || failed_count > 0 {
        let _ = platform_log::append(
            &runtime_config.log_policy,
            AGENT_SERVICE_LOG_FILE,
            "debug",
            &format!("Agent heartbeat reporting managed instance status: running={running_count}, failed={failed_count}"),
        )
        .await;
        if failed_count > 0 {
            let failed_ids = managed_instances
                .iter()
                .filter(|r| r.status == "failed")
                .map(|r| format!("{}（{}）", r.instance_id, r.message))
                .collect::<Vec<_>>()
                .join("，");
            let _ = platform_log::append(
                &runtime_config.log_policy,
                AGENT_SERVICE_LOG_FILE,
                "warn",
                &format!("Managed instance process exited: {failed_ids}"),
            )
            .await;
        }
    }
    let request = HeartbeatRequest {
        node_id: agent_state.node_id.clone(),
        sampled_at: now_unix_secs(),
        metrics: metrics_collector.collect(),
        gpus,
        collector_errors,
        collector_diagnostics,
        collector_status: collector_status.as_str().to_string(),
        effective_runtime_config: runtime_config.to_effective_runtime_config(),
        managed_instances,
    };

    let mut new_registry: Option<Vec<crate::collector::registry::RegistryEntry>> = None;
    match client.heartbeat(&agent_state.agent_token, &request).await {
        Ok(response) => {
            let metadata = heartbeat_runtime_config_metadata(&response);
            if !response.collector_registry.is_empty() {
                new_registry = Some(response.collector_registry);
            }
            let next_config = fetch_runtime_config_if_needed(
                &client,
                &agent_state,
                runtime_config,
                metadata.as_ref(),
            )
            .await;
            tracing::debug!(
                node_id = %agent_state.node_id,
                local_config_version = runtime_config.last_applied_config_version,
                server_config_version = response.config_version,
                config_fetch_requested = next_config.is_some(),
                gpu_device_count = request.gpus.len(),
                duration_ms = heartbeat_started.elapsed().as_millis(),
                "heartbeat_success"
            );
            Ok((next_config, new_registry, Some(fetched_registry), metadata))
        }
        Err(error) if is_unauthorized(&error) => {
            let _ = platform_log::append(
                &runtime_config.log_policy,
                AGENT_SERVICE_LOG_FILE,
                "warn",
                "Agent token expired, re-registering",
            )
            .await;
            let registered = register(&client, config).await?;
            agent_state = registered.state;
            let request = HeartbeatRequest {
                node_id: agent_state.node_id.clone(),
                ..request
            };
            let response = client.heartbeat(&agent_state.agent_token, &request).await?;
            let metadata = heartbeat_runtime_config_metadata(&response);
            let registry = if response.collector_registry.is_empty() {
                None
            } else {
                Some(response.collector_registry)
            };
            let next_config = fetch_runtime_config_if_needed(
                &client,
                &agent_state,
                runtime_config,
                metadata.as_ref(),
            )
            .await;
            Ok((next_config, registry, Some(fetched_registry), metadata))
        }
        Err(error) => {
            tracing::warn!(
                node_id = %agent_state.node_id,
                duration_ms = heartbeat_started.elapsed().as_millis(),
                error = %platform_log::sanitize_summary(&format!("{error:#}"), 1000),
                "heartbeat_failed"
            );
            let _ = platform_log::append(
                &runtime_config.log_policy,
                AGENT_SERVICE_LOG_FILE,
                "error",
                &format!("Heartbeat failed: {error:#}"),
            )
            .await;
            Err(error)
        }
    }
}

fn heartbeat_runtime_config_metadata(
    response: &crate::models::HeartbeatResponse,
) -> Option<RuntimeConfigMetadata> {
    Some(RuntimeConfigMetadata {
        config_version: response.config_version?,
        config_updated_at: response.config_updated_at,
        config_hash: response.config_hash.clone()?,
    })
}

fn should_fetch_runtime_config(
    runtime_config: &RuntimeConfig,
    metadata: Option<&RuntimeConfigMetadata>,
    now: i64,
) -> bool {
    let Some(metadata) = metadata else {
        let previous = LAST_FALLBACK_FETCH_AT.load(Ordering::Relaxed);
        if now.saturating_sub(previous) < RUNTIME_CONFIG_FALLBACK_FETCH_SECS {
            return false;
        }
        return LAST_FALLBACK_FETCH_AT
            .compare_exchange(previous, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok();
    };

    runtime_config.last_applied_config_version != Some(metadata.config_version)
        || runtime_config.last_applied_config_hash.as_deref() != Some(metadata.config_hash.as_str())
}

async fn fetch_runtime_config_if_needed(
    client: &ServerClient,
    agent_state: &AgentState,
    runtime_config: &RuntimeConfig,
    metadata: Option<&RuntimeConfigMetadata>,
) -> Option<FetchedRuntimeConfig> {
    if !should_fetch_runtime_config(runtime_config, metadata, now_unix_secs()) {
        tracing::debug!(
            config_version = metadata.map(|value| value.config_version),
            "runtime_config_unchanged"
        );
        return None;
    }

    if let Some(metadata) = metadata {
        if runtime_config.last_applied_config_version == Some(metadata.config_version)
            && runtime_config.last_applied_config_hash.as_deref()
                != Some(metadata.config_hash.as_str())
        {
            tracing::warn!(
                config_version = metadata.config_version,
                previous_config_hash = runtime_config.last_applied_config_hash.as_deref(),
                server_config_hash = %metadata.config_hash,
                "runtime_config_version_hash_mismatch"
            );
        }
    }

    match client
        .fetch_runtime_config(&agent_state.agent_token, &agent_state.node_id)
        .await
    {
        Ok(response) => {
            if response.desired_runtime_config.config_version != response.config_version {
                tracing::warn!(
                    metadata_config_version = response.config_version,
                    patch_config_version = response.desired_runtime_config.config_version,
                    "runtime_config_fetch_inconsistent"
                );
                return None;
            }
            match runtime_patch_hash(&response.desired_runtime_config) {
                Ok(actual_hash) if actual_hash == response.config_hash => {}
                Ok(actual_hash) => {
                    tracing::warn!(
                        config_version = response.config_version,
                        declared_config_hash = %response.config_hash,
                        actual_config_hash = %actual_hash,
                        "runtime_config_content_hash_mismatch"
                    );
                    return None;
                }
                Err(error) => {
                    tracing::warn!(
                        config_version = response.config_version,
                        error = %error,
                        "runtime_config_hash_failed"
                    );
                    return None;
                }
            }
            if let Some(advertised) = metadata {
                if advertised.config_version != response.config_version
                    || advertised.config_hash != response.config_hash
                {
                    tracing::warn!(
                        advertised_config_version = advertised.config_version,
                        fetched_config_version = response.config_version,
                        advertised_config_hash = %advertised.config_hash,
                        fetched_config_hash = %response.config_hash,
                        "runtime_config_changed_during_fetch"
                    );
                }
            }
            Some(FetchedRuntimeConfig {
                patch: response.desired_runtime_config,
                metadata: RuntimeConfigMetadata {
                    config_version: response.config_version,
                    config_updated_at: response.config_updated_at,
                    config_hash: response.config_hash,
                },
                fetched_at: now_unix_secs(),
            })
        }
        Err(error) => {
            tracing::warn!(
                node_id = %agent_state.node_id,
                retained_config_version = runtime_config.last_applied_config_version,
                error = %format!("{error:#}"),
                "runtime_config_fetch_failed"
            );
            None
        }
    }
}

pub struct RegisteredAgent {
    pub state: AgentState,
}

pub async fn register(client: &ServerClient, config: &Config) -> anyhow::Result<RegisteredAgent> {
    let started = std::time::Instant::now();
    tracing::info!(
        server_url = %config.server_url,
        node_name = %config.node_name,
        "register_start"
    );
    let response = client
        .register(&RegisterRequest {
            name: config.node_name.clone(),
            hostname: std::env::var("HOSTNAME").unwrap_or_else(|_| config.node_name.clone()),
            agent_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
        })
        .await?;

    let state = AgentState {
        node_id: response.node_id.clone(),
        agent_token: response.agent_token.clone(),
    };
    state::save(&config.state_path, &state).await?;
    tracing::info!(
        node_id = %response.node_id,
        duration_ms = started.elapsed().as_millis(),
        "register_success"
    );
    let _ = platform_log::append(
        &config.log_policy,
        AGENT_SERVICE_LOG_FILE,
        "info",
        &format!("Agent registered successfully node_id={}", response.node_id),
    )
    .await;
    tracing::debug!(
        config_version = response.runtime_config.config_version,
        config_hash = %response.runtime_config.config_hash,
        "register_runtime_config_metadata"
    );
    Ok(RegisteredAgent { state })
}

pub fn next_interval_secs(
    config_interval_secs: u64,
    registration_interval_secs: Option<u64>,
) -> u64 {
    registration_interval_secs.unwrap_or(config_interval_secs)
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub config_version: i64,
    pub heartbeat_interval_secs: u64,
    pub task_poll_interval_secs: u64,
    pub config_refresh_interval_secs: u64,
    pub metrics_sample_interval_secs: u64,
    pub command_timeout_secs: u64,
    pub environment_check_timeout_secs: u64,
    pub allowed_model_dirs: Vec<String>,
    pub collector_timeout_secs: u64,
    pub collector_max_output_bytes: usize,
    pub collector_root: Option<String>,
    pub collector_mode: String,
    pub collector_enabled: Vec<String>,
    pub collector_disabled: Vec<String>,
    pub collector_env: BTreeMap<String, BTreeMap<String, String>>,
    pub collector_registry: Vec<crate::collector::registry::RegistryEntry>,
    pub log_policy: LogPolicy,
    pub log_file: String,
    pub log_append: bool,
    pub source: String,
    pub applied_status: String,
    pub requires_restart_fields: Vec<String>,
    pub last_apply_error: Option<String>,
    pub last_config_updated_at: Option<i64>,
    pub last_seen_config_version: Option<i64>,
    pub last_seen_config_hash: Option<String>,
    pub last_applied_config_version: Option<i64>,
    pub last_applied_config_hash: Option<String>,
    pub last_applied_effective_config_hash: Option<String>,
    pub last_runtime_config_fetch_at: Option<i64>,
}

impl RuntimeConfig {
    pub fn default_effective() -> Self {
        Self {
            config_version: 0,
            heartbeat_interval_secs: 5,
            task_poll_interval_secs: 2,
            config_refresh_interval_secs: 10,
            metrics_sample_interval_secs: 10,
            command_timeout_secs: 5,
            environment_check_timeout_secs: 5,
            allowed_model_dirs: Vec::new(),
            collector_timeout_secs: 5,
            collector_max_output_bytes: 1024 * 1024,
            collector_root: None,
            collector_mode: "explicit".to_string(),
            collector_enabled: Vec::new(),
            collector_disabled: Vec::new(),
            collector_env: BTreeMap::new(),
            collector_registry: Vec::new(),
            log_policy: LogPolicy::default(),
            log_file: crate::platform_log::AGENT_SERVICE_LOG_FILE.to_string(),
            log_append: true,
            source: "local".to_string(),
            applied_status: "local".to_string(),
            requires_restart_fields: Vec::new(),
            last_apply_error: None,
            last_config_updated_at: None,
            last_seen_config_version: None,
            last_seen_config_hash: None,
            last_applied_config_version: None,
            last_applied_config_hash: None,
            last_applied_effective_config_hash: None,
            last_runtime_config_fetch_at: None,
        }
    }

    pub fn from_config(config: &Config) -> Self {
        let mut cfg = Self::default_effective();
        cfg.heartbeat_interval_secs = config.heartbeat_interval_secs;
        cfg.task_poll_interval_secs = config.task_poll_interval_secs;
        cfg.config_refresh_interval_secs = config.config_refresh_interval_secs;
        cfg.metrics_sample_interval_secs = config.metrics_sample_interval_secs;
        cfg.command_timeout_secs = config.command_timeout_secs;
        cfg.environment_check_timeout_secs = config.environment_check_timeout_secs;
        cfg.allowed_model_dirs = config.allowed_model_dirs.clone();
        cfg.collector_timeout_secs = config.collector_timeout_secs;
        cfg.collector_max_output_bytes = config.collector_max_output_bytes;
        cfg.collector_root = config.collector_root.clone();
        cfg.collector_mode = config.collector_mode.clone();
        cfg.collector_enabled = config.collector_enabled.clone();
        cfg.collector_disabled = config.collector_disabled.clone();
        cfg.collector_env = config.collector_env.clone();
        cfg.log_policy = config.log_policy.clone();
        cfg.log_file = config.log_file.clone();
        cfg.log_append = config.log_append;
        cfg
    }

    pub fn apply_server_config(
        &mut self,
        config: Option<AgentRuntimeConfigPatch>,
    ) -> anyhow::Result<()> {
        let Some(config) = config else {
            return Ok(());
        };
        let metadata = RuntimeConfigMetadata {
            config_version: config.config_version,
            config_updated_at: config.last_config_updated_at,
            config_hash: runtime_patch_hash(&config)?,
        };
        self.apply_fetched_server_config(FetchedRuntimeConfig {
            patch: config,
            metadata,
            fetched_at: now_unix_secs(),
        })
    }

    fn apply_fetched_server_config(&mut self, fetched: FetchedRuntimeConfig) -> anyhow::Result<()> {
        let FetchedRuntimeConfig {
            patch: config,
            metadata,
            fetched_at,
        } = fetched;
        self.last_runtime_config_fetch_at = Some(fetched_at);
        self.last_seen_config_version = Some(metadata.config_version);
        self.last_seen_config_hash = Some(metadata.config_hash.clone());
        if self.last_applied_config_version == Some(metadata.config_version)
            && self.last_applied_config_hash.as_deref() == Some(metadata.config_hash.as_str())
        {
            tracing::debug!(
                config_version = metadata.config_version,
                config_hash = %metadata.config_hash,
                "runtime_config_unchanged"
            );
            return Ok(());
        }
        if config.config_version < self.config_version {
            return Ok(());
        }
        let old_version = self.config_version;
        let version_changed = self.last_applied_config_version != Some(metadata.config_version);
        let old_effective_hash = effective_runtime_config_hash(self)?;
        if let Err(error) = validate_runtime_patch(&config) {
            self.applied_status = "failed".to_string();
            self.last_apply_error = Some(crate::platform_log::sanitize_summary(
                &error.to_string(),
                500,
            ));
            return Err(error);
        }
        let heartbeat_changed = config
            .heartbeat_interval_secs
            .is_some_and(|value| self.heartbeat_interval_secs != value);
        let task_poll_changed = config
            .task_poll_interval_secs
            .is_some_and(|value| self.task_poll_interval_secs != value);
        let logging_changed = config.logging.as_ref().is_some_and(|logging| {
            logging
                .level
                .as_ref()
                .is_some_and(|value| self.log_policy.log_level != *value)
                || logging
                    .max_size_mb
                    .is_some_and(|value| self.log_policy.log_max_file_bytes != value * 1024 * 1024)
                || logging
                    .retention_days
                    .is_some_and(|value| self.log_policy.log_retention_days != value)
                || logging
                    .max_files
                    .is_some_and(|value| self.log_policy.log_retention_files != value)
        });
        let collectors_changed = config.gpu_collectors.as_ref().is_some_and(|gpu| {
            gpu.mode
                .as_ref()
                .is_some_and(|value| self.collector_mode != *value)
                || gpu
                    .enabled
                    .as_ref()
                    .is_some_and(|value| self.collector_enabled != *value)
                || gpu
                    .disabled
                    .as_ref()
                    .is_some_and(|value| self.collector_disabled != *value)
                || gpu
                    .env
                    .as_ref()
                    .is_some_and(|value| self.collector_env != *value)
        });
        let heartbeat_remote = config.heartbeat_interval_secs.is_some();
        let task_poll_remote = config.task_poll_interval_secs.is_some();
        let logging_remote = config.logging.is_some();
        let gpu_remote = config.gpu_collectors.is_some();
        let gpu_enabled_remote = config
            .gpu_collectors
            .as_ref()
            .and_then(|gpu| gpu.enabled.as_ref())
            .is_some();
        let gpu_env_remote = config
            .gpu_collectors
            .as_ref()
            .and_then(|gpu| gpu.env.as_ref())
            .is_some();
        self.config_version = config.config_version;
        if let Some(value) = config.heartbeat_interval_secs {
            self.heartbeat_interval_secs = value;
        }
        if let Some(value) = config.task_poll_interval_secs {
            self.task_poll_interval_secs = value;
        }
        if let Some(value) = config.config_refresh_interval_secs {
            self.config_refresh_interval_secs = value;
        }
        if let Some(value) = config.metrics_sample_interval_secs {
            self.metrics_sample_interval_secs = value;
        }
        if let Some(value) = config.command_timeout_secs {
            self.command_timeout_secs = value;
        }
        if let Some(value) = config.environment_check_timeout_secs {
            self.environment_check_timeout_secs = value;
        }
        if let Some(value) = config.allowed_model_dirs {
            self.allowed_model_dirs = value;
        }
        if let Some(value) = config.collector_timeout_secs {
            self.collector_timeout_secs = value;
        }
        if let Some(value) = config.collector_max_output_bytes {
            self.collector_max_output_bytes = value;
        }
        if let Some(logging) = config.logging {
            if let Some(value) = logging.level {
                crate::platform_log::reload_level(&value)?;
                self.log_policy.log_level = value;
            }
            if let Some(value) = logging.max_size_mb {
                self.log_policy.log_max_file_bytes = value * 1024 * 1024;
            }
            if let Some(value) = logging.retention_days {
                self.log_policy.log_retention_days = value;
            }
            if let Some(value) = logging.max_files {
                self.log_policy.log_retention_files = value;
            }
        }
        platform_log::set_global(self.log_policy.clone());
        if let Some(gpu) = config.gpu_collectors {
            if let Some(value) = gpu.mode {
                self.collector_mode = value;
            }
            if let Some(value) = gpu.enabled {
                self.collector_enabled = value;
            }
            if let Some(value) = gpu.disabled {
                self.collector_disabled = value;
            }
            if let Some(value) = gpu.env {
                self.collector_env = value;
            }
        }
        self.last_config_updated_at = config.last_config_updated_at;
        self.source = "server".to_string();
        self.applied_status = "applied".to_string();
        self.requires_restart_fields.clear();
        self.last_apply_error = None;
        let effective_hash = effective_runtime_config_hash(self)?;
        let effective_changed = old_effective_hash != effective_hash;
        self.last_applied_config_version = Some(metadata.config_version);
        self.last_applied_config_hash = Some(metadata.config_hash);
        self.last_applied_effective_config_hash = Some(effective_hash);
        tracing::info!(
            old_config_version = old_version,
            new_config_version = self.config_version,
            version_changed,
            effective_changed,
            heartbeat_changed,
            heartbeat_source = if heartbeat_remote { "remote_explicit" } else { "local_preserved" },
            task_poll_changed,
            task_poll_source = if task_poll_remote { "remote_explicit" } else { "local_preserved" },
            logging_changed,
            logging_source = if logging_remote { "remote_explicit" } else { "local_preserved" },
            gpu_collectors_changed = collectors_changed,
            gpu_collectors_source = if gpu_remote { "remote_explicit" } else { "local_preserved" },
            gpu_collectors_enabled_source = if gpu_enabled_remote { "remote_explicit" } else { "local_preserved" },
            gpu_collectors_env_source = if gpu_env_remote { "remote_explicit" } else { "local_preserved" },
            env_source = if gpu_env_remote { "remote_explicit" } else { "local_preserved" },
            enabled = ?self.collector_enabled,
            disabled = ?self.collector_disabled,
            env_keys = ?self.collector_env.iter().map(|(id, env)| (id, env.keys().cloned().collect::<Vec<_>>())).collect::<Vec<_>>(),
            applied_status = %self.applied_status,
            "runtime_config_applied"
        );
        Ok(())
    }

    pub fn to_effective_runtime_config(&self) -> EffectiveRuntimeConfig {
        EffectiveRuntimeConfig {
            config_version: self.config_version,
            source: self.source.clone(),
            applied_status: self.applied_status.clone(),
            requires_restart_fields: self.requires_restart_fields.clone(),
            last_apply_error: self.last_apply_error.clone(),
            heartbeat_interval_secs: self.heartbeat_interval_secs,
            task_poll_interval_secs: self.task_poll_interval_secs,
            config_refresh_interval_secs: self.config_refresh_interval_secs,
            metrics_sample_interval_secs: self.metrics_sample_interval_secs,
            command_timeout_secs: self.command_timeout_secs,
            environment_check_timeout_secs: self.environment_check_timeout_secs,
            allowed_model_dirs: self.allowed_model_dirs.clone(),
            collector_timeout_secs: self.collector_timeout_secs,
            collector_max_output_bytes: self.collector_max_output_bytes,
            logging: EffectiveLoggingConfig {
                level: self.log_policy.log_level.clone(),
                max_size_mb: self.log_policy.log_max_file_bytes / (1024 * 1024),
                retention_days: self.log_policy.log_retention_days,
                max_files: self.log_policy.log_retention_files,
                dir: self.log_policy.log_dir.clone(),
                file: self.log_file.clone(),
                append: self.log_append,
            },
            gpu_collectors: EffectiveGpuCollectorsConfig {
                root: self.collector_root.clone(),
                mode: self.collector_mode.clone(),
                enabled: self.collector_enabled.clone(),
                disabled: self.collector_disabled.clone(),
                env_keys: self
                    .collector_env
                    .iter()
                    .map(|(id, env)| (id.clone(), env.keys().cloned().collect()))
                    .collect(),
            },
            last_config_updated_at: self.last_config_updated_at,
        }
    }

    pub fn to_collector_config(&self) -> gpu::CollectorConfig {
        gpu::CollectorConfig {
            collector_root: self.collector_root.as_ref().map(std::path::PathBuf::from),
            collector_mode: self.collector_mode.clone(),
            collector_enabled: self.collector_enabled.clone(),
            collector_disabled: self.collector_disabled.clone(),
            collector_env: self.collector_env.clone(),
            collector_registry: self.collector_registry.clone(),
            collector_timeout_secs: self.collector_timeout_secs,
            collector_max_output_bytes: self.collector_max_output_bytes,
        }
    }
}

fn runtime_patch_hash(config: &AgentRuntimeConfigPatch) -> anyhow::Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(config)?)))
}

fn effective_runtime_config_hash(config: &RuntimeConfig) -> anyhow::Result<String> {
    let effective = config.to_effective_runtime_config();
    let behavior = serde_json::json!({
        "heartbeat_interval_secs": effective.heartbeat_interval_secs,
        "task_poll_interval_secs": effective.task_poll_interval_secs,
        "config_refresh_interval_secs": effective.config_refresh_interval_secs,
        "metrics_sample_interval_secs": effective.metrics_sample_interval_secs,
        "command_timeout_secs": effective.command_timeout_secs,
        "environment_check_timeout_secs": effective.environment_check_timeout_secs,
        "allowed_model_dirs": effective.allowed_model_dirs,
        "collector_timeout_secs": effective.collector_timeout_secs,
        "collector_max_output_bytes": effective.collector_max_output_bytes,
        "logging": effective.logging,
        "gpu_collectors": effective.gpu_collectors,
    });
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&behavior)?)
    ))
}

fn validate_runtime_patch(config: &AgentRuntimeConfigPatch) -> anyhow::Result<()> {
    for (name, value, min) in [
        ("heartbeat_interval_secs", config.heartbeat_interval_secs, 2),
        ("task_poll_interval_secs", config.task_poll_interval_secs, 1),
        (
            "config_refresh_interval_secs",
            config.config_refresh_interval_secs,
            5,
        ),
        (
            "metrics_sample_interval_secs",
            config.metrics_sample_interval_secs,
            1,
        ),
    ] {
        if value.is_some_and(|value| !(min..=3600).contains(&value)) {
            anyhow::bail!("{name} must be between {min} and 3600");
        }
    }
    if config
        .command_timeout_secs
        .is_some_and(|value| !(1..=86_400).contains(&value))
    {
        anyhow::bail!("command_timeout_secs must be between 1 and 86400");
    }
    if config
        .environment_check_timeout_secs
        .is_some_and(|value| !(3..=120).contains(&value))
    {
        anyhow::bail!("environment_check_timeout_secs must be between 3 and 120");
    }
    if let Some(logging) = &config.logging {
        if logging
            .level
            .as_deref()
            .is_some_and(|value| !matches!(value, "error" | "warn" | "info" | "debug"))
        {
            anyhow::bail!("logging.level must be error, warn, info, or debug");
        }
    }
    if let Some(gpu) = &config.gpu_collectors {
        if gpu
            .mode
            .as_deref()
            .is_some_and(|value| !matches!(value, "explicit" | "auto"))
        {
            anyhow::bail!("gpu_collectors.mode must be explicit or auto");
        }
        if let (Some(enabled), Some(disabled)) = (&gpu.enabled, &gpu.disabled) {
            if enabled.iter().any(|id| disabled.contains(id)) {
                anyhow::bail!("gpu_collectors enabled and disabled lists must not overlap");
            }
        }
    }
    Ok(())
}

fn is_unauthorized(error: &anyhow::Error) -> bool {
    crate::client::error_has_status(error, reqwest::StatusCode::UNAUTHORIZED)
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GpuProbeFingerprint {
    status: gpu::CollectorStatus,
    devices: Vec<String>,
    collector_allowed: usize,
    collector_executed: usize,
    collector_skipped: usize,
}

#[derive(Debug, Default)]
struct GpuProbeLogState {
    previous: Option<GpuProbeFingerprint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GpuProbeLogDecision {
    Debug,
    Info,
    Warn,
}

fn gpu_probe_log_decision(
    state: &mut GpuProbeLogState,
    report: &gpu::CollectionReport,
) -> GpuProbeLogDecision {
    let mut devices = report
        .gpus
        .iter()
        .map(|gpu| {
            format!(
                "{}|{}|{}|{}",
                gpu.gpu_key,
                gpu.vendor,
                gpu.name,
                gpu.memory_total_bytes.unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    devices.sort();
    let current = GpuProbeFingerprint {
        status: report.status,
        devices,
        collector_allowed: report.summary.collector_allowed,
        collector_executed: report.summary.collector_executed,
        collector_skipped: report.summary.collector_skipped,
    };
    let failed = report.summary.collector_failed > 0 || report.summary.errors_count > 0;
    let decision = if failed {
        GpuProbeLogDecision::Warn
    } else {
        match &state.previous {
            None => GpuProbeLogDecision::Info,
            Some(previous) if previous == &current => GpuProbeLogDecision::Debug,
            Some(previous) if !previous.devices.is_empty() && current.devices.is_empty() => {
                GpuProbeLogDecision::Warn
            }
            Some(_) => GpuProbeLogDecision::Info,
        }
    };
    state.previous = Some(current);
    decision
}

fn log_gpu_probe_transition(state: &mut GpuProbeLogState, report: &gpu::CollectionReport) {
    let decision = gpu_probe_log_decision(state, report);
    let summary = &report.summary;
    match decision {
        GpuProbeLogDecision::Debug => tracing::debug!(
            collector_allowed = summary.collector_allowed,
            collector_executed = summary.collector_executed,
            collector_skipped = summary.collector_skipped,
            devices_discovered = summary.devices_discovered,
            metrics_collected = summary.metrics_collected,
            result = %summary.result,
            "gpu_probe_summary"
        ),
        GpuProbeLogDecision::Info => tracing::info!(
            collector_allowed = summary.collector_allowed,
            collector_executed = summary.collector_executed,
            collector_skipped = summary.collector_skipped,
            devices_discovered = summary.devices_discovered,
            metrics_collected = summary.metrics_collected,
            result = %summary.result,
            "gpu_probe_summary"
        ),
        GpuProbeLogDecision::Warn => tracing::warn!(
            collector_allowed = summary.collector_allowed,
            collector_executed = summary.collector_executed,
            collector_skipped = summary.collector_skipped,
            collector_failed = summary.collector_failed,
            devices_discovered = summary.devices_discovered,
            metrics_collected = summary.metrics_collected,
            errors_count = summary.errors_count,
            result = %summary.result,
            "gpu_probe_summary"
        ),
    }
}

/// Log detailed registry fetch info once per process (on the first successful fetch).
static REGISTRY_FETCH_LOGGED: AtomicBool = AtomicBool::new(false);

async fn log_registry_fetch_details(
    log_policy: &LogPolicy,
    entries: &[crate::collector::registry::RegistryEntry],
) {
    if REGISTRY_FETCH_LOGGED.swap(true, Ordering::Relaxed) {
        return;
    }

    if entries.is_empty() {
        let _ = platform_log::append(
            log_policy,
            AGENT_SERVICE_LOG_FILE,
            "warn",
            "GPU collector registry fetch: entries=0. No collectors registered on Server.\
             Register collectors via the Web collector registry page; Agent will auto-fetch.",
        )
        .await;
        return;
    }

    let _ = platform_log::append(
        log_policy,
        AGENT_SERVICE_LOG_FILE,
        "info",
        &format!(
            "GPU collector registry fetch: entries={}, endpoint=/api/agent/collector-registry",
            entries.len(),
        ),
    )
    .await;

    for entry in entries {
        let _ = platform_log::append(
            log_policy,
            AGENT_SERVICE_LOG_FILE,
            "debug",
            &format!(
                "  registry entry: id={}, version={}, enabled={}, \
                 discover_sha256={}, metrics_sha256={}",
                entry.id,
                entry.version,
                entry.enabled,
                &entry.discover_sha256[..entry.discover_sha256.len().min(16)],
                &entry.metrics_sha256[..entry.metrics_sha256.len().min(16)],
            ),
        )
        .await;
    }
}

/// Enhance collector_errors to distinguish "registry empty" from
/// "registry loaded but no match" and "hash mismatch" details.
fn enhance_collector_errors(
    mut errors: Vec<String>,
    registry: &[crate::collector::registry::RegistryEntry],
) -> Vec<String> {
    if registry.is_empty() {
        // Replace the generic "registry is empty" message with a more actionable one.
        if let Some(pos) = errors.iter().position(|e| e.contains("registry is empty")) {
            errors[pos] =
                "collector registry fetch: entries=0 (no collectors registered on Server).\
                 Register collectors via the Web collector registry page."
                    .to_string();
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{CollectionReport, CollectionSummary};
    use crate::models::{GpuMetrics, RuntimeGpuCollectorsConfigPatch};

    fn metadata(version: i64, hash: &str) -> RuntimeConfigMetadata {
        RuntimeConfigMetadata {
            config_version: version,
            config_updated_at: Some(100),
            config_hash: hash.to_string(),
        }
    }

    fn gpu(index: i64) -> GpuMetrics {
        GpuMetrics {
            gpu_key: format!("metax-{index}"),
            gpu_index: Some(index),
            vendor: "metax".to_string(),
            name: "C500".to_string(),
            uuid: None,
            driver_version: None,
            memory_total_bytes: Some(64 * 1024 * 1024 * 1024),
            memory_used_bytes: None,
            utilization_percent: None,
            temperature_celsius: None,
            power_watts: None,
            collector: "metax".to_string(),
            raw_json: None,
        }
    }

    fn report(
        status: gpu::CollectorStatus,
        devices: Vec<GpuMetrics>,
        collector_failed: usize,
        errors_count: usize,
    ) -> CollectionReport {
        CollectionReport {
            summary: CollectionSummary {
                collector_allowed: 1,
                collector_executed: 1,
                devices_discovered: devices.len(),
                metrics_collected: devices.len(),
                collector_failed,
                errors_count,
                result: if devices.is_empty() {
                    "no_devices".to_string()
                } else {
                    "success".to_string()
                },
                ..CollectionSummary::default()
            },
            gpus: devices,
            errors: Vec::new(),
            diagnostics: Vec::new(),
            status,
        }
    }

    #[test]
    fn unchanged_runtime_metadata_does_not_fetch() {
        let mut runtime = RuntimeConfig::default_effective();
        runtime.last_applied_config_version = Some(1);
        runtime.last_applied_config_hash = Some("hash-1".to_string());
        let metadata = metadata(1, "hash-1");

        assert!(!should_fetch_runtime_config(&runtime, Some(&metadata), 100));
        assert!(!should_fetch_runtime_config(&runtime, Some(&metadata), 105));
        assert!(!should_fetch_runtime_config(&runtime, Some(&metadata), 110));
    }

    #[test]
    fn startup_and_version_change_fetch_runtime_config() {
        let mut runtime = RuntimeConfig::default_effective();
        assert!(should_fetch_runtime_config(
            &runtime,
            Some(&metadata(1, "hash-1")),
            100
        ));

        runtime.last_applied_config_version = Some(1);
        runtime.last_applied_config_hash = Some("hash-1".to_string());
        assert!(should_fetch_runtime_config(
            &runtime,
            Some(&metadata(2, "hash-2")),
            105
        ));
    }

    #[test]
    fn missing_metadata_uses_low_frequency_fallback() {
        LAST_FALLBACK_FETCH_AT.store(100, Ordering::Relaxed);
        let runtime = RuntimeConfig::default_effective();

        assert!(!should_fetch_runtime_config(&runtime, None, 200));
        assert!(should_fetch_runtime_config(&runtime, None, 400));
        assert!(!should_fetch_runtime_config(&runtime, None, 405));
    }

    #[test]
    fn failed_runtime_patch_preserves_local_gpu_config() {
        let mut runtime = RuntimeConfig::default_effective();
        runtime.collector_enabled = vec!["metax".to_string()];
        let invalid = AgentRuntimeConfigPatch {
            config_version: 2,
            heartbeat_interval_secs: Some(0),
            gpu_collectors: Some(RuntimeGpuCollectorsConfigPatch {
                enabled: Some(Vec::new()),
                ..RuntimeGpuCollectorsConfigPatch::default()
            }),
            ..AgentRuntimeConfigPatch::default()
        };

        assert!(runtime.apply_server_config(Some(invalid)).is_err());
        assert_eq!(runtime.collector_enabled, ["metax"]);
        assert_eq!(runtime.last_applied_config_version, None);
    }

    #[test]
    fn identical_runtime_patch_is_only_applied_once() {
        let mut runtime = RuntimeConfig::default_effective();
        runtime.collector_enabled = vec!["metax".to_string()];
        let patch = AgentRuntimeConfigPatch {
            config_version: 1,
            ..AgentRuntimeConfigPatch::default()
        };

        runtime.apply_server_config(Some(patch.clone())).unwrap();
        let first_hash = runtime.last_applied_effective_config_hash.clone();
        runtime.apply_server_config(Some(patch)).unwrap();

        assert_eq!(runtime.last_applied_config_version, Some(1));
        assert_eq!(runtime.last_applied_effective_config_hash, first_hash);
        assert_eq!(runtime.collector_enabled, ["metax"]);
    }

    #[test]
    fn runtime_config_hash_matches_server_serialization() {
        let server_update = lightai_server::models::AgentRuntimeConfigUpdate {
            config_version: 2,
            patch: lightai_server::models::AgentRuntimeConfigPatch {
                heartbeat_interval_secs: Some(30),
                ..lightai_server::models::AgentRuntimeConfigPatch::default()
            },
            last_config_updated_at: Some(100),
        };
        let agent_patch = AgentRuntimeConfigPatch {
            config_version: 2,
            heartbeat_interval_secs: Some(30),
            last_config_updated_at: Some(100),
            ..AgentRuntimeConfigPatch::default()
        };

        assert_eq!(
            runtime_patch_hash(&agent_patch).unwrap(),
            lightai_server::repository::runtime_config_hash(&server_update).unwrap()
        );
    }

    #[test]
    fn gpu_success_is_logged_only_when_state_changes() {
        let mut state = GpuProbeLogState::default();
        let first = report(
            gpu::CollectorStatus::CollectorOkDevicesFound,
            vec![gpu(0), gpu(1)],
            0,
            0,
        );
        let same = report(
            gpu::CollectorStatus::CollectorOkDevicesFound,
            vec![gpu(0), gpu(1)],
            0,
            0,
        );
        let lost = report(gpu::CollectorStatus::CollectorOkNoDevices, Vec::new(), 0, 0);
        let recovered = report(
            gpu::CollectorStatus::CollectorOkDevicesFound,
            vec![gpu(0), gpu(1)],
            0,
            0,
        );

        assert_eq!(
            gpu_probe_log_decision(&mut state, &first),
            GpuProbeLogDecision::Info
        );
        assert_eq!(
            gpu_probe_log_decision(&mut state, &same),
            GpuProbeLogDecision::Debug
        );
        assert_eq!(
            gpu_probe_log_decision(&mut state, &lost),
            GpuProbeLogDecision::Warn
        );
        assert_eq!(
            gpu_probe_log_decision(&mut state, &recovered),
            GpuProbeLogDecision::Info
        );
    }

    #[test]
    fn gpu_collector_failure_is_warned() {
        let mut state = GpuProbeLogState::default();
        let failed = report(
            gpu::CollectorStatus::CollectorConfiguredButFailed,
            Vec::new(),
            1,
            1,
        );
        assert_eq!(
            gpu_probe_log_decision(&mut state, &failed),
            GpuProbeLogDecision::Warn
        );
    }
}
