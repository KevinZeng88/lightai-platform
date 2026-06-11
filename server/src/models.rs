use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct AuthUser {
    pub id: String,
    pub username: String,
    pub role: String,
    pub effective_role: String,
    pub enabled: bool,
    pub must_change_password: bool,
}

impl AuthUser {
    pub fn is_admin(&self) -> bool {
        self.effective_role == "admin"
    }
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct SetupStatusResponse {
    pub setup_required: bool,
}

#[derive(Debug, Deserialize)]
pub struct SetupAdminRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub setup_token: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub user: AuthUser,
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Serialize)]
pub struct UserListResponse {
    pub users: Vec<AuthUser>,
}

#[derive(Debug, Deserialize)]
pub struct UserCreateRequest {
    pub username: String,
    pub password: String,
    #[serde(default = "default_user_role")]
    pub role: String,
}

#[derive(Debug, Deserialize)]
pub struct UserUpdateRequest {
    pub password: Option<String>,
    pub role: Option<String>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UserGroupView {
    pub id: String,
    pub name: String,
    pub role: String,
    pub enabled: bool,
    pub member_count: i64,
    pub members: Vec<AuthUser>,
}

#[derive(Debug, Serialize)]
pub struct UserGroupListResponse {
    pub groups: Vec<UserGroupView>,
}

#[derive(Debug, Serialize)]
pub struct UserGroupResponse {
    pub group: UserGroupView,
}

#[derive(Debug, Deserialize)]
pub struct UserGroupCreateRequest {
    pub name: String,
    #[serde(default = "default_user_role")]
    pub role: String,
}

#[derive(Debug, Deserialize)]
pub struct UserGroupUpdateRequest {
    pub name: Option<String>,
    pub role: Option<String>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct UserGroupMembersRequest {
    #[serde(default)]
    pub user_ids: Vec<String>,
}

fn default_user_role() -> String {
    "viewer".to_string()
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub name: String,
    pub hostname: String,
    pub agent_version: Option<String>,
    pub os: Option<String>,
    pub arch: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RegisterResponse {
    pub node_id: String,
    pub agent_token: String,
    pub runtime_config: RuntimeConfigMetadata,
}

#[derive(Debug, Deserialize)]
pub struct HeartbeatRequest {
    pub node_id: String,
    pub sampled_at: i64,
    #[serde(default)]
    pub metrics: NodeMetrics,
    #[serde(default)]
    pub gpus: Vec<GpuMetrics>,
    #[serde(default)]
    pub collector_errors: Vec<String>,
    #[serde(default)]
    pub collector_diagnostics: Vec<String>,
    #[serde(default = "default_collector_status")]
    pub collector_status: String,
    pub effective_runtime_config: Option<EffectiveRuntimeConfig>,
    #[serde(default)]
    pub managed_instances: Vec<ManagedInstanceReport>,
}

fn default_collector_status() -> String {
    "no_collector_configured".to_string()
}

#[derive(Debug, Clone, Deserialize)]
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

fn default_collector_timeout_secs() -> u64 {
    5
}

fn default_collector_max_output_bytes() -> usize {
    1024 * 1024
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
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRuntimeConfigUpdate {
    pub config_version: i64,
    #[serde(flatten)]
    pub patch: AgentRuntimeConfigPatch,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_config_updated_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfigMetadata {
    pub config_version: i64,
    pub config_updated_at: Option<i64>,
    pub config_hash: String,
}

#[derive(Debug, Serialize)]
pub struct AgentRuntimeConfigFetchResponse {
    #[serde(flatten)]
    pub metadata: RuntimeConfigMetadata,
    pub desired_runtime_config: AgentRuntimeConfigUpdate,
}

#[derive(Debug, Serialize)]
pub struct AgentRuntimeConfigView {
    pub scope: String,
    pub node_id: Option<String>,
    pub version: i64,
    pub updated_at: i64,
    pub policy: AgentRuntimeConfigPatch,
    pub desired_runtime_config: AgentRuntimeConfig,
    pub effective_runtime_config: Option<EffectiveRuntimeConfig>,
    pub applied_status: String,
    pub requires_restart_fields: Vec<String>,
    pub last_apply_error: Option<String>,
    pub last_reported_at: Option<i64>,
    pub restart_required_fields: Vec<&'static str>,
    pub online_reload_fields: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct AgentRuntimeConfigPoliciesResponse {
    pub global: AgentRuntimeConfigView,
    pub nodes: Vec<AgentRuntimeConfigView>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EffectiveLoggingConfig {
    pub level: String,
    pub max_size_mb: u64,
    pub retention_days: u64,
    pub max_files: usize,
    pub dir: String,
    pub file: String,
    pub append: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EffectiveGpuCollectorsConfig {
    pub root: Option<String>,
    pub mode: String,
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
    #[serde(default)]
    pub env_keys: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EffectiveRuntimeConfig {
    pub config_version: i64,
    pub source: String,
    pub applied_status: String,
    #[serde(default)]
    pub requires_restart_fields: Vec<String>,
    pub last_apply_error: Option<String>,
    pub heartbeat_interval_secs: u64,
    pub task_poll_interval_secs: u64,
    pub config_refresh_interval_secs: u64,
    pub metrics_sample_interval_secs: u64,
    pub command_timeout_secs: u64,
    pub environment_check_timeout_secs: u64,
    #[serde(default)]
    pub allowed_model_dirs: Vec<String>,
    pub collector_timeout_secs: u64,
    pub collector_max_output_bytes: usize,
    pub logging: EffectiveLoggingConfig,
    pub gpu_collectors: EffectiveGpuCollectorsConfig,
    pub last_config_updated_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct NodeMetrics {
    pub cpu_usage_percent: Option<f64>,
    pub memory_total_bytes: Option<i64>,
    pub memory_used_bytes: Option<i64>,
    pub disk_total_bytes: Option<i64>,
    pub disk_used_bytes: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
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
pub struct HeartbeatResponse {
    pub status: &'static str,
    #[serde(flatten)]
    pub runtime_config: RuntimeConfigMetadata,
    #[serde(default)]
    pub collector_registry: Vec<CollectorRegistryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectorRegistryEntry {
    pub id: String,
    pub vendor: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub discover_sha256: String,
    pub metrics_sha256: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Deserialize)]
pub struct RegisterCollectorRequest {
    pub id: String,
    pub vendor: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub discover_sha256: String,
    pub metrics_sha256: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Serialize)]
pub struct NodeListResponse {
    pub nodes: Vec<NodeView>,
}

#[derive(Debug, Serialize)]
pub struct NodeView {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub agent_version: Option<String>,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub status: String,
    pub registered_at: i64,
    pub updated_at: i64,
    pub last_heartbeat_at: Option<i64>,
    pub metrics: Option<NodeMetrics>,
    pub effective_runtime_config: Option<EffectiveRuntimeConfig>,
    pub desired_runtime_config: AgentRuntimeConfig,
    pub applied_status: String,
    pub requires_restart_fields: Vec<String>,
    pub last_apply_error: Option<String>,
    pub runtime_config_reported_at: Option<i64>,
    pub config_sync_status: String,
    pub gpus: Vec<GpuView>,
    /// GPU collector status: no_collector_configured,
    /// collector_configured_but_failed, collector_ok_no_devices,
    /// collector_ok_devices_found.
    #[serde(default)]
    pub collector_status: String,
    /// Recent collector errors (truncated summary, one per error type).
    #[serde(default)]
    pub collector_errors: Vec<String>,
    pub collector_diagnostics: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct GpuView {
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
    pub status: Option<String>,
    pub last_error: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Deserialize)]
pub struct MetricsQuery {
    pub from: Option<i64>,
    pub to: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct GpuMetricsQuery {
    pub gpu_key: String,
    pub from: Option<i64>,
    pub to: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct NodeMetricSamplesResponse {
    pub node_id: String,
    pub requested_from: i64,
    pub requested_to: i64,
    pub actual_from: Option<i64>,
    pub actual_to: Option<i64>,
    pub sample_count: usize,
    pub samples: Vec<NodeMetricSample>,
}

#[derive(Debug, Serialize)]
pub struct NodeMetricSample {
    pub sampled_at: i64,
    pub cpu_usage_percent: Option<f64>,
    pub memory_total_bytes: Option<i64>,
    pub memory_used_bytes: Option<i64>,
    pub disk_total_bytes: Option<i64>,
    pub disk_used_bytes: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct GpuMetricSamplesResponse {
    pub node_id: String,
    pub gpu_key: String,
    pub requested_from: i64,
    pub requested_to: i64,
    pub actual_from: Option<i64>,
    pub actual_to: Option<i64>,
    pub sample_count: usize,
    pub samples: Vec<GpuMetricSample>,
}

#[derive(Debug, Serialize)]
pub struct GpuMetricSample {
    pub sampled_at: i64,
    pub vendor: String,
    pub memory_total_bytes: Option<i64>,
    pub memory_used_bytes: Option<i64>,
    pub utilization_percent: Option<f64>,
    pub temperature_celsius: Option<f64>,
    pub power_watts: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct RuntimeEnvironmentRequest {
    pub name: String,
    pub backend: String,
    pub deploy_type: String,
    pub version: Option<String>,
    pub base_url: Option<String>,
    pub health_url: Option<String>,
    pub endpoint_url: Option<String>,
    pub binary_path: Option<String>,
    pub docker_image: Option<String>,
    pub working_dir: Option<String>,
    pub log_dir: Option<String>,
    pub allowed_model_dirs_json: Option<String>,
    pub params_json: Option<String>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct RuntimeEnvironmentView {
    pub id: String,
    pub node_id: Option<String>,
    pub name: String,
    pub backend: String,
    pub deploy_type: String,
    pub version: Option<String>,
    pub base_url: Option<String>,
    pub health_url: Option<String>,
    pub endpoint_url: Option<String>,
    pub binary_path: Option<String>,
    pub docker_image: Option<String>,
    pub working_dir: Option<String>,
    pub log_dir: Option<String>,
    pub allowed_model_dirs_json: Option<String>,
    pub params_json: Option<String>,
    pub enabled: bool,
    pub last_checked_at: Option<i64>,
    pub check_status: Option<String>,
    pub check_message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Serialize)]
pub struct RuntimeEnvironmentListResponse {
    pub runtime_environments: Vec<RuntimeEnvironmentView>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DockerImageView {
    pub repository: String,
    pub tag: String,
    pub image: String,
    pub image_id: String,
    pub short_id: String,
    pub size: String,
    pub created: String,
    pub created_since: String,
    pub dangling: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct DockerImageListResponse {
    pub images: Vec<DockerImageView>,
}

#[derive(Debug, Deserialize)]
pub struct ModelRequest {
    pub name: String,
    pub display_name: Option<String>,
    pub model_type: String,
    pub model_path: Option<String>,
    pub description: Option<String>,
    pub default_backend: Option<String>,
    #[serde(default)]
    pub params_json: Option<String>,
    pub initial_file: Option<ModelFileRequest>,
}

#[derive(Debug, Serialize)]
pub struct ModelView {
    pub id: String,
    pub name: String,
    pub display_name: Option<String>,
    pub model_type: String,
    pub model_path: Option<String>,
    pub description: Option<String>,
    pub default_backend: Option<String>,
    pub params_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
    pub file_status: String,
    pub total_file_count: i64,
    pub verified_file_count: i64,
    pub available_node_count: i64,
    pub last_file_verified_at: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct ModelListResponse {
    pub models: Vec<ModelView>,
}

#[derive(Debug, Deserialize)]
pub struct ModelFileRequest {
    pub node_id: String,
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct ModelFileView {
    pub id: String,
    pub model_id: String,
    pub model_name: Option<String>,
    pub node_id: String,
    pub node_name: Option<String>,
    pub node_status: String,
    pub path: String,
    pub path_type: Option<String>,
    pub status: String,
    pub size_bytes: Option<i64>,
    pub last_verified_at: Option<i64>,
    pub last_error: Option<String>,
    pub verify_task_id: Option<String>,
    pub verify_task_status: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Serialize)]
pub struct ModelFileListResponse {
    pub files: Vec<ModelFileView>,
}

#[derive(Debug, Deserialize)]
pub struct AgentTaskPollRequest {
    pub node_id: String,
    pub current_config_version: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct AgentTaskPollResponse {
    pub task: Option<AgentTaskView>,
}

#[derive(Debug, Serialize)]
pub struct AgentTaskView {
    pub id: String,
    pub node_id: String,
    pub kind: String,
    pub status: String,
    pub payload: serde_json::Value,
    pub lease_until: Option<i64>,
    pub attempt_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Deserialize)]
pub struct AgentTaskResultRequest {
    pub node_id: String,
    pub status: String,
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GatewayTaskRequest {
    pub binary_path: Option<String>,
    pub config_path: Option<String>,
    pub work_dir: Option<String>,
    pub log_path: Option<String>,
    pub state_path: Option<String>,
    pub health_url: Option<String>,
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GatewayTaskResponse {
    pub gateway_status: String,
    pub message: String,
    pub process_id: Option<i64>,
    pub process_ref: Option<String>,
    pub health_url: Option<String>,
    pub log_tail: Option<String>,
    pub command: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ModelInstanceCreateRequest {
    pub model_id: Option<String>,
    pub model_file_id: Option<String>,
    pub node_id: Option<String>,
    pub runtime_environment_id: Option<String>,
    pub name: String,
    pub deploy_type: Option<String>,
    pub backend: Option<String>,
    pub base_url: Option<String>,
    pub endpoint_url: Option<String>,
    pub health_url: Option<String>,
    pub runtime_version: Option<String>,
    pub model_name: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub params_json: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ModelInstanceUpdateRequest {
    pub name: Option<String>,
    pub backend: Option<String>,
    pub base_url: Option<String>,
    pub endpoint_url: Option<String>,
    pub health_url: Option<String>,
    pub runtime_version: Option<String>,
    pub model_name: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub params_json: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ModelInstanceView {
    pub id: String,
    pub model_id: Option<String>,
    pub model_file_id: Option<String>,
    pub model_definition_name: Option<String>,
    pub model_file_path: Option<String>,
    pub node_id: Option<String>,
    pub node_name: Option<String>,
    pub node_online: bool,
    pub last_heartbeat_at: Option<i64>,
    pub runtime_environment_id: Option<String>,
    pub runtime_environment_name: Option<String>,
    pub name: String,
    pub backend: String,
    pub deploy_type: String,
    pub status: String,
    pub base_url: Option<String>,
    pub endpoint_url: Option<String>,
    pub health_url: Option<String>,
    pub runtime_version: Option<String>,
    pub model_name: Option<String>,
    pub description: Option<String>,
    pub params_json: Option<String>,
    pub process_id: Option<i64>,
    pub process_ref: Option<String>,
    pub log_tail: Option<String>,
    pub command: Option<String>,
    pub last_checked_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Serialize)]
pub struct ModelInstanceListResponse {
    pub model_instances: Vec<ModelInstanceView>,
}

#[derive(Debug, Deserialize)]
pub struct ModelFileTrashRequest {
    pub reason: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ModelFileTrashView {
    pub id: String,
    pub model_file_id: Option<String>,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub node_id: Option<String>,
    pub node_name: Option<String>,
    pub path: String,
    pub reason: Option<String>,
    pub status: String,
    pub file_deleted_at: Option<i64>,
    pub cleanup_task_id: Option<String>,
    pub last_error: Option<String>,
    pub note: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Serialize)]
pub struct ModelFileTrashListResponse {
    pub items: Vec<ModelFileTrashView>,
}

#[derive(Debug, Deserialize)]
pub struct LogQuery {
    pub source_type: Option<String>,
    pub node_id: Option<String>,
    pub instance_id: Option<String>,
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct LogResponse {
    pub source_type: String,
    pub node_id: Option<String>,
    pub instance_id: Option<String>,
    pub content: String,
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AuditQuery {
    pub operation_type: Option<String>,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub node_id: Option<String>,
    pub instance_id: Option<String>,
    pub actor_type: Option<String>,
    pub result: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Maximum number of events to return (default 500, max 1000).
    pub limit: Option<i64>,
    /// Number of events to skip for pagination (default 0).
    pub offset: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct FrontendErrorReport {
    pub message: String,
    #[serde(default)]
    pub stack: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub occurred_at: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct AuditEventView {
    pub id: String,
    pub occurred_at: i64,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub actor_group_id: Option<String>,
    pub operation_type: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub node_id: Option<String>,
    pub instance_id: Option<String>,
    pub result: String,
    pub error_message: Option<String>,
    pub source: String,
    pub detail_json: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AuditListResponse {
    pub events: Vec<AuditEventView>,
}
