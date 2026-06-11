use std::fs;

use lightai_agent::config::Config;
use lightai_agent::heartbeat;
use lightai_agent::metrics::MetricsCollector;
use lightai_agent::models::{AgentRuntimeConfig, RuntimeGpuCollectorsConfig, RuntimeLoggingConfig};
use lightai_agent::state::{self, AgentState};

#[test]
fn loads_agent_config_from_toml_file() {
    let path = unique_temp_path("agent-config.toml");
    fs::write(
        &path,
        r#"
[agent]
listen_addr = "127.0.0.1:18081"
server_url = "http://127.0.0.1:18080"
node_name = "gpu-node-test"
state_path = "data/test-agent-state.toml"
"#,
    )
    .unwrap();

    let config = Config::from_file(&path).unwrap();

    assert_eq!(config.listen_addr, "127.0.0.1:18081");
    assert_eq!(config.server_url, "http://127.0.0.1:18080");
    assert_eq!(config.node_name, "gpu-node-test");
    assert_eq!(config.state_path, "data/test-agent-state.toml");

    let _ = fs::remove_file(path);
}

#[test]
fn agent_logging_file_defaults_and_validates_safe_basename() {
    assert_eq!(Config::default().log_file, "lightai-agent.log");

    let configured = Config::from_toml(
        r#"
[logging]
file = "agent-debug.log"
"#,
    )
    .unwrap();
    assert_eq!(configured.log_file, "agent-debug.log");

    for invalid in ["", "../agent.log", "/tmp/agent.log", "logs/agent.log", "."] {
        let error = Config::from_toml(&format!("[logging]\nfile = {invalid:?}\n"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("logging.file"), "{invalid}: {error}");
    }
}

#[test]
fn rejects_removed_agent_config_fields() {
    let path = unique_temp_path("agent-bootstrap-only.toml");
    fs::write(
        &path,
        r#"
[agent]
server_url = "http://127.0.0.1:18080"
node_name = "gpu-node-test"
heartbeat_interval_secs = 30
metrics_sample_interval_secs = 45
allowed_model_dirs = ["/models"]

[collectors.nvidia]
enabled = false
"#,
    )
    .unwrap();

    let error = Config::from_file(&path).unwrap_err().to_string();
    assert!(
        error.contains("unknown field") || error.contains("unexpected"),
        "{error}"
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn saves_agent_state_with_private_permissions_on_unix() {
    let path = unique_temp_path("agent-state.toml");
    let state = AgentState {
        node_id: "node-1".to_string(),
        agent_token: "secret-token".to_string(),
    };

    state::save(path.to_str().unwrap(), &state).await.unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let _ = fs::remove_file(path);
}

#[test]
fn metrics_collector_reuses_system_state() {
    let mut collector = MetricsCollector::new();

    let first = collector.collect();
    let second = collector.collect();

    assert!(first.cpu_usage_percent.is_some());
    assert!(second.cpu_usage_percent.is_some());
}

#[test]
fn registration_interval_overrides_config_interval_for_next_sleep() {
    assert_eq!(heartbeat::next_interval_secs(15, Some(30)), 30);
    assert_eq!(heartbeat::next_interval_secs(15, None), 15);
}

#[test]
fn register_response_requires_desired_runtime_config() {
    let response =
        serde_json::from_value::<lightai_agent::models::RegisterResponse>(serde_json::json!({
            "node_id": "node-1",
            "agent_token": "token",
            "heartbeat_interval_secs": 15
        }));
    assert!(response.is_err());
}

#[test]
fn runtime_config_applies_server_config_and_reports_effective_values() {
    let config = Config::default();
    let mut runtime = heartbeat::RuntimeConfig::from_config(&config);

    runtime
        .apply_server_config(Some(AgentRuntimeConfig {
            config_version: 2,
            heartbeat_interval_secs: 30,
            metrics_sample_interval_secs: 60,
            task_poll_interval_secs: 7,
            config_refresh_interval_secs: 31,
            command_timeout_secs: 7,
            environment_check_timeout_secs: 8,
            allowed_model_dirs: vec!["/models".to_string()],
            collector_timeout_secs: 9,
            collector_max_output_bytes: 4096,
            logging: RuntimeLoggingConfig {
                level: "debug".to_string(),
                max_size_mb: 100,
                retention_days: 14,
                max_files: 20,
            },
            gpu_collectors: RuntimeGpuCollectorsConfig {
                mode: "explicit".to_string(),
                enabled: vec!["metax".to_string()],
                disabled: vec!["nvidia-wsl".to_string()],
                env: [(
                    "metax".to_string(),
                    [("MX_SMI".to_string(), "/usr/bin/mx-smi".to_string())]
                        .into_iter()
                        .collect(),
                )]
                .into_iter()
                .collect(),
            },
            last_config_updated_at: Some(1_700_000_000),
        }))
        .unwrap();

    let effective = runtime.to_effective_runtime_config();
    assert_eq!(effective.config_version, 2);
    assert_eq!(effective.heartbeat_interval_secs, 30);
    assert_eq!(effective.task_poll_interval_secs, 7);
    assert_eq!(effective.config_refresh_interval_secs, 31);
    assert_eq!(effective.metrics_sample_interval_secs, 60);
    assert_eq!(effective.allowed_model_dirs, vec!["/models"]);
    assert_eq!(effective.logging.level, "debug");
    assert_eq!(effective.gpu_collectors.enabled, vec!["metax"]);
    assert_eq!(
        effective.gpu_collectors.env_keys["metax"],
        vec!["MX_SMI".to_string()]
    );
    assert_eq!(effective.last_config_updated_at, Some(1_700_000_000));
}

#[test]
fn invalid_server_runtime_config_preserves_previous_effective_config() {
    let mut runtime = heartbeat::RuntimeConfig::from_config(&Config::default());
    let previous = runtime.to_effective_runtime_config();
    let invalid = AgentRuntimeConfig {
        config_version: 2,
        heartbeat_interval_secs: 1,
        ..AgentRuntimeConfig::default()
    };

    assert!(runtime.apply_server_config(Some(invalid)).is_err());
    let effective = runtime.to_effective_runtime_config();
    assert_eq!(
        effective.heartbeat_interval_secs,
        previous.heartbeat_interval_secs
    );
    assert_eq!(effective.applied_status, "failed");
    assert!(effective.last_apply_error.is_some());
}

fn unique_temp_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "lightai-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}
