export interface NodeMetrics {
  cpu_usage_percent?: number | null
  memory_total_bytes?: number | null
  memory_used_bytes?: number | null
  disk_total_bytes?: number | null
  disk_used_bytes?: number | null
}

export interface GpuStatus {
  gpu_key: string
  gpu_index?: number | null
  vendor: string
  name: string
  uuid?: string | null
  driver_version?: string | null
  memory_total_bytes?: number | null
  memory_used_bytes?: number | null
  utilization_percent?: number | null
  temperature_celsius?: number | null
  power_watts?: number | null
  collector: string
  status?: string | null
  last_error?: string | null
  updated_at: number
}

export interface NodeStatus {
  id: string
  name: string
  hostname: string
  agent_version?: string | null
  os?: string | null
  arch?: string | null
  status: string
  registered_at: number
  updated_at: number
  last_heartbeat_at?: number | null
  metrics?: NodeMetrics | null
  effective_runtime_config?: EffectiveRuntimeConfig | null
  desired_runtime_config: AgentRuntimeConfig
  applied_status: string
  requires_restart_fields: string[]
  last_apply_error?: string | null
  runtime_config_reported_at?: number | null
  config_sync_status: string
  gpus: GpuStatus[]
  /** GPU collector status: no_collector_configured | collector_configured_but_failed | collector_ok_no_devices | collector_ok_devices_found */
  collector_status: string
  /** Recent collector error summaries (one per error type) */
  collector_errors: string[]
  /** Non-fatal collector availability and parsing diagnostics */
  collector_diagnostics: string[]
}

export interface RuntimeLoggingConfig {
  level: string
  max_size_mb: number
  retention_days: number
  max_files: number
}

export interface RuntimeGpuCollectorsConfig {
  mode: 'explicit' | 'auto'
  enabled: string[]
  disabled: string[]
  env: Record<string, Record<string, string>>
}

export interface AgentRuntimeConfig {
  config_version: number
  heartbeat_interval_secs: number
  metrics_sample_interval_secs: number
  task_poll_interval_secs: number
  config_refresh_interval_secs: number
  command_timeout_secs: number
  environment_check_timeout_secs: number
  allowed_model_dirs: string[]
  collector_timeout_secs: number
  collector_max_output_bytes: number
  logging: RuntimeLoggingConfig
  gpu_collectors: RuntimeGpuCollectorsConfig
  last_config_updated_at?: number | null
}

export interface EffectiveRuntimeConfig extends Omit<AgentRuntimeConfig, 'logging' | 'gpu_collectors'> {
  source: string
  applied_status: string
  requires_restart_fields: string[]
  last_apply_error?: string | null
  logging: RuntimeLoggingConfig & {
    dir: string
    file: string
    append: boolean
  }
  gpu_collectors: Omit<RuntimeGpuCollectorsConfig, 'env'> & {
    root?: string | null
    env_keys: Record<string, string[]>
  }
}

export interface AgentRuntimeConfigPatch {
  heartbeat_interval_secs?: number | null
  task_poll_interval_secs?: number | null
  config_refresh_interval_secs?: number | null
  metrics_sample_interval_secs?: number | null
  command_timeout_secs?: number | null
  environment_check_timeout_secs?: number | null
  allowed_model_dirs?: string[] | null
  collector_timeout_secs?: number | null
  collector_max_output_bytes?: number | null
  logging?: Partial<RuntimeLoggingConfig> | null
  gpu_collectors?: Partial<RuntimeGpuCollectorsConfig> | null
}

export interface AgentRuntimeConfigView {
  scope: string
  node_id?: string | null
  version: number
  updated_at: number
  policy: AgentRuntimeConfigPatch
  desired_runtime_config: AgentRuntimeConfig
  effective_runtime_config?: EffectiveRuntimeConfig | null
  applied_status: string
  requires_restart_fields: string[]
  last_apply_error?: string | null
  last_reported_at?: number | null
  restart_required_fields: string[]
  online_reload_fields: string[]
}

export interface AgentRuntimeConfigPoliciesResponse {
  global: AgentRuntimeConfigView
  nodes: AgentRuntimeConfigView[]
}

export interface NodeMetricSample extends NodeMetrics {
  sampled_at: number
}

export interface GpuMetricSample {
  sampled_at: number
  vendor: string
  memory_total_bytes?: number | null
  memory_used_bytes?: number | null
  utilization_percent?: number | null
  temperature_celsius?: number | null
  power_watts?: number | null
}

export interface MetricSampleResponse<TSample> {
  requested_from: number
  requested_to: number
  actual_from?: number | null
  actual_to?: number | null
  sample_count: number
  samples: TSample[]
}

export interface RuntimeEnvironment {
  id: string
  node_id?: string | null
  name: string
  backend: string
  deploy_type: string
  version?: string | null
  base_url?: string | null
  health_url?: string | null
  endpoint_url?: string | null
  binary_path?: string | null
  docker_image?: string | null
  working_dir?: string | null
  log_dir?: string | null
  allowed_model_dirs_json?: string | null
  params_json?: string | null
  enabled: boolean
  last_checked_at?: number | null
  check_status?: string | null
  check_message?: string | null
  created_at: number
  updated_at: number
}

export interface DockerImage {
  repository: string
  tag: string
  image: string
  image_id: string
  short_id: string
  size: string
  created: string
  created_since: string
  dangling: boolean
}

export interface DockerImageListResponse {
  images: DockerImage[]
}

export interface ModelDefinition {
  id: string
  name: string
  display_name?: string | null
  model_type: string
  model_path?: string | null
  description?: string | null
  default_backend?: string | null
  params_json?: string | null
  created_at: number
  updated_at: number
  deleted_at?: number | null
  file_status: string
  total_file_count: number
  verified_file_count: number
  available_node_count: number
  last_file_verified_at?: number | null
}

export interface ModelFile {
  id: string
  model_id: string
  model_name?: string | null
  node_id: string
  node_name?: string | null
  node_status: string
  path: string
  path_type?: string | null
  status: string
  size_bytes?: number | null
  last_verified_at?: number | null
  last_error?: string | null
  verify_task_id?: string | null
  verify_task_status?: string | null
  created_at: number
  updated_at: number
}

export interface ModelInstance {
  id: string
  model_id?: string | null
  model_file_id?: string | null
  model_definition_name?: string | null
  model_file_path?: string | null
  model_name?: string | null
  node_id?: string | null
  node_name?: string | null
  node_online?: boolean
  last_heartbeat_at?: number | null
  runtime_environment_id?: string | null
  runtime_environment_name?: string | null
  name: string
  backend: string
  deploy_type: string
  status: string
  base_url?: string | null
  endpoint_url?: string | null
  health_url?: string | null
  runtime_version?: string | null
  description?: string | null
  params_json?: string | null
  process_id?: number | null
  process_ref?: string | null
  log_tail?: string | null
  command?: string | null
  last_checked_at?: number | null
  last_error?: string | null
  created_at: number
  updated_at: number
}

export interface ModelFileTrashItem {
  id: string
  model_file_id?: string | null
  model_id?: string | null
  model_name?: string | null
  node_id?: string | null
  node_name?: string | null
  path: string
  reason?: string | null
  status: string
  file_deleted_at?: number | null
  cleanup_task_id?: string | null
  last_error?: string | null
  note?: string | null
  created_at: number
  updated_at: number
}

export interface LogResponse {
  source_type: string
  node_id?: string | null
  instance_id?: string | null
  content: string
  message?: string | null
}

export interface LogPolicy {
  log_dir: string
  log_file: string
  log_level: string
  log_max_file_bytes: number
  log_retention_files: number
  log_retention_days: number
}

export interface AuditEvent {
  id: string
  occurred_at: number
  actor_type: string
  actor_id?: string | null
  actor_group_id?: string | null
  operation_type: string
  target_type: string
  target_id?: string | null
  node_id?: string | null
  instance_id?: string | null
  result: string
  error_message?: string | null
  source: string
  detail_json?: string | null
}
