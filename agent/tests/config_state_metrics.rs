use std::fs;

use lightai_agent::config::Config;
use lightai_agent::heartbeat;
use lightai_agent::metrics::MetricsCollector;
use lightai_agent::models::{
    AgentRuntimeConfigPatch, RuntimeGpuCollectorsConfigPatch, RuntimeLoggingConfigPatch,
};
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
heartbeat_interval_secs = 30
task_poll_interval_secs = 9
metrics_sample_interval_secs = 45
allowed_model_dirs = ["/models"]
"#,
    )
    .unwrap();

    let config = Config::from_file(&path).unwrap();

    assert_eq!(config.listen_addr, "127.0.0.1:18081");
    assert_eq!(config.server_url, "http://127.0.0.1:18080");
    assert_eq!(config.node_name, "gpu-node-test");
    assert_eq!(config.state_path, "data/test-agent-state.toml");
    assert_eq!(config.heartbeat_interval_secs, 30);
    assert_eq!(config.task_poll_interval_secs, 9);
    assert_eq!(config.metrics_sample_interval_secs, 45);
    assert_eq!(config.allowed_model_dirs, vec!["/models"]);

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
fn register_response_requires_runtime_config_metadata() {
    let response =
        serde_json::from_value::<lightai_agent::models::RegisterResponse>(serde_json::json!({
            "node_id": "node-1",
            "agent_token": "token",
            "runtime_config": {
                "config_version": 1,
                "config_updated_at": null,
                "config_hash": "abc"
            }
        }));
    assert!(response.is_ok());
}

#[test]
fn runtime_patch_distinguishes_absent_null_and_explicit_empty_values() {
    let absent: AgentRuntimeConfigPatch =
        serde_json::from_value(serde_json::json!({"config_version": 2})).unwrap();
    assert!(absent.heartbeat_interval_secs.is_none());
    assert!(absent.gpu_collectors.is_none());

    let nulls: AgentRuntimeConfigPatch = serde_json::from_value(serde_json::json!({
        "config_version": 2,
        "heartbeat_interval_secs": null,
        "gpu_collectors": null
    }))
    .unwrap();
    assert!(nulls.heartbeat_interval_secs.is_none());
    assert!(nulls.gpu_collectors.is_none());

    let explicit: AgentRuntimeConfigPatch = serde_json::from_value(serde_json::json!({
        "config_version": 2,
        "gpu_collectors": {"enabled": [], "env": {}}
    }))
    .unwrap();
    let gpu = explicit.gpu_collectors.unwrap();
    assert_eq!(gpu.enabled, Some(Vec::new()));
    assert_eq!(gpu.env, Some(Default::default()));
}

#[test]
fn empty_runtime_patch_preserves_local_config() {
    let collector_env = [(
        "metax".to_string(),
        [("MX_SMI".to_string(), "/usr/bin/mx-smi".to_string())]
            .into_iter()
            .collect(),
    )]
    .into_iter()
    .collect();
    let config = Config {
        heartbeat_interval_secs: 17,
        task_poll_interval_secs: 11,
        collector_enabled: vec!["metax".to_string()],
        collector_env,
        log_policy: lightai_agent::platform_log::LogPolicy {
            log_level: "warn".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut runtime = heartbeat::RuntimeConfig::from_config(&config);
    let previous = runtime.to_effective_runtime_config();

    runtime
        .apply_server_config(Some(AgentRuntimeConfigPatch {
            config_version: 2,
            last_config_updated_at: Some(1_700_000_000),
            ..AgentRuntimeConfigPatch::default()
        }))
        .unwrap();

    let effective = runtime.to_effective_runtime_config();
    assert_eq!(effective.config_version, 2);
    assert_eq!(
        effective.heartbeat_interval_secs,
        previous.heartbeat_interval_secs
    );
    assert_eq!(effective.heartbeat_interval_secs, 17);
    assert_eq!(effective.task_poll_interval_secs, 11);
    assert_eq!(
        effective.task_poll_interval_secs,
        previous.task_poll_interval_secs
    );
    assert_eq!(effective.logging.level, "warn");
    assert_eq!(effective.gpu_collectors.enabled, vec!["metax"]);
    assert_eq!(
        effective.gpu_collectors.env_keys["metax"],
        vec!["MX_SMI".to_string()]
    );
    assert_eq!(effective.last_config_updated_at, Some(1_700_000_000));
}

#[test]
fn explicit_runtime_patch_only_overrides_present_fields() {
    let config = Config {
        collector_enabled: vec!["metax".to_string()],
        log_policy: lightai_agent::platform_log::LogPolicy {
            log_level: "warn".to_string(),
            log_dir: "custom-logs".to_string(),
            log_file: "custom-agent.log".to_string(),
            ..Default::default()
        },
        log_file: "custom-agent.log".to_string(),
        ..Default::default()
    };
    let mut runtime = heartbeat::RuntimeConfig::from_config(&config);
    let original_task_poll = runtime.task_poll_interval_secs;

    runtime
        .apply_server_config(Some(AgentRuntimeConfigPatch {
            config_version: 2,
            heartbeat_interval_secs: Some(30),
            logging: Some(RuntimeLoggingConfigPatch {
                level: Some("debug".to_string()),
                ..RuntimeLoggingConfigPatch::default()
            }),
            ..AgentRuntimeConfigPatch::default()
        }))
        .unwrap();

    let effective = runtime.to_effective_runtime_config();
    assert_eq!(effective.heartbeat_interval_secs, 30);
    assert_eq!(effective.task_poll_interval_secs, original_task_poll);
    assert_eq!(effective.logging.level, "debug");
    assert_eq!(effective.logging.dir, "custom-logs");
    assert_eq!(effective.logging.file, "custom-agent.log");
    assert_eq!(effective.gpu_collectors.enabled, vec!["metax"]);
}

#[test]
fn explicit_empty_collector_list_disables_all_collectors() {
    let config = Config {
        collector_enabled: vec!["metax".to_string()],
        ..Default::default()
    };
    let mut runtime = heartbeat::RuntimeConfig::from_config(&config);

    runtime
        .apply_server_config(Some(AgentRuntimeConfigPatch {
            config_version: 2,
            gpu_collectors: Some(RuntimeGpuCollectorsConfigPatch {
                enabled: Some(Vec::new()),
                ..RuntimeGpuCollectorsConfigPatch::default()
            }),
            ..AgentRuntimeConfigPatch::default()
        }))
        .unwrap();

    assert!(runtime.collector_enabled.is_empty());
}

#[test]
fn invalid_server_runtime_patch_preserves_previous_effective_config() {
    let mut runtime = heartbeat::RuntimeConfig::from_config(&Config::default());
    let previous = runtime.to_effective_runtime_config();
    let invalid = AgentRuntimeConfigPatch {
        config_version: 2,
        heartbeat_interval_secs: Some(1),
        ..AgentRuntimeConfigPatch::default()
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
