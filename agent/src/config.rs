use std::collections::BTreeMap;

use serde::Deserialize;

/// Config loading source, for logging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSource {
    Cli,
    Env,
    ExecutableDir,
    BuiltInDefault,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub listen_addr: String,
    pub server_url: String,
    pub node_name: String,
    pub state_path: String,
    pub ca_cert_path: Option<String>,
    pub insecure_skip_tls_verify: bool,
    pub heartbeat_interval_secs: u64,
    pub task_poll_interval_secs: u64,
    pub config_refresh_interval_secs: u64,
    pub metrics_sample_interval_secs: u64,
    pub command_timeout_secs: u64,
    pub environment_check_timeout_secs: u64,
    pub allowed_model_dirs: Vec<String>,
    pub collector_timeout_secs: u64,
    pub collector_max_output_bytes: usize,
    pub log_policy: crate::platform_log::LogPolicy,
    pub log_file: String,
    pub log_append: bool,
    pub collector_root: Option<String>,
    pub collector_mode: String,
    pub collector_enabled: Vec<String>,
    pub collector_disabled: Vec<String>,
    pub collector_env: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen_addr: "127.0.0.1:18081".to_string(),
            server_url: "https://127.0.0.1:18443".to_string(),
            node_name: hostname(),
            state_path: "data/agent-state.toml".to_string(),
            ca_cert_path: Some("./certs/ca.crt".to_string()),
            insecure_skip_tls_verify: false,
            heartbeat_interval_secs: 5,
            task_poll_interval_secs: 2,
            config_refresh_interval_secs: 10,
            metrics_sample_interval_secs: 10,
            command_timeout_secs: 5,
            environment_check_timeout_secs: 5,
            allowed_model_dirs: Vec::new(),
            collector_timeout_secs: 5,
            collector_max_output_bytes: 1024 * 1024,
            log_policy: crate::platform_log::LogPolicy::default(),
            log_file: crate::platform_log::AGENT_SERVICE_LOG_FILE.to_string(),
            log_append: true,
            collector_root: Some("./collectors/gpu".to_string()),
            collector_mode: "explicit".to_string(),
            collector_enabled: vec!["nvidia-wsl".to_string()],
            collector_disabled: Vec::new(),
            collector_env: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Default Agent config path.
    const DEFAULT_AGENT_CONFIG_PATH: &str = "/etc/lightai/lightai-agent.toml";

    /// Load config with full priority:
    /// 1. `--config <PATH>` (cli_path)
    /// 2. `LIGHTAI_AGENT_CONFIG` env var
    /// 3. `/etc/lightai/lightai-agent.toml`
    /// 4. Built-in defaults
    ///
    /// Returns the config and the source used for logging.
    pub fn load_with_priority(cli_path: Option<&str>) -> anyhow::Result<(Self, ConfigSource)> {
        // 1. --config
        if let Some(path) = cli_path {
            if path.is_empty() {
                anyhow::bail!("--config requires a non-empty path");
            }
            let config = Self::from_file(path)?;
            return Ok((config, ConfigSource::Cli));
        }

        // 2. LIGHTAI_AGENT_CONFIG env var
        if let Ok(env_path) = std::env::var("LIGHTAI_AGENT_CONFIG") {
            if !env_path.trim().is_empty() {
                let config = Self::from_file(&env_path)?;
                return Ok((config, ConfigSource::Env));
            }
        }

        // 3. System default path
        let default_path = std::path::Path::new(Self::DEFAULT_AGENT_CONFIG_PATH);
        if default_path.is_file() {
            let config = Self::from_file(default_path)?;
            return Ok((config, ConfigSource::ExecutableDir));
        }

        // 4. Built-in defaults
        Ok((Self::default(), ConfigSource::BuiltInDefault))
    }

    pub fn from_file(path: impl AsRef<std::path::Path>) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path.as_ref()).map_err(|e| {
            anyhow::anyhow!("cannot read config file '{}': {e}", path.as_ref().display())
        })?;
        Self::from_toml(&content)
    }

    pub fn from_toml(toml_str: &str) -> anyhow::Result<Self> {
        let file_config: FileConfig = toml::from_str(toml_str)?;
        let mut config = Self::default();

        if let Some(agent) = file_config.agent {
            if let Some(value) = agent.listen_addr {
                config.listen_addr = value;
            }
            if let Some(value) = agent.server_url {
                config.server_url = value;
            }
            if let Some(value) = agent.node_name {
                config.node_name = value;
            }
            if let Some(value) = agent.state_path {
                config.state_path = value;
            }
            if let Some(value) = agent.heartbeat_interval_secs {
                config.heartbeat_interval_secs = value;
            }
            if let Some(value) = agent.task_poll_interval_secs {
                config.task_poll_interval_secs = value;
            }
            if let Some(value) = agent.config_refresh_interval_secs {
                config.config_refresh_interval_secs = value;
            }
            if let Some(value) = agent.metrics_sample_interval_secs {
                config.metrics_sample_interval_secs = value;
            }
            if let Some(value) = agent.command_timeout_secs {
                config.command_timeout_secs = value;
            }
            if let Some(value) = agent.environment_check_timeout_secs {
                config.environment_check_timeout_secs = value;
            }
            if let Some(value) = agent.allowed_model_dirs {
                config.allowed_model_dirs = value;
            }
            if let Some(value) = agent.collector_timeout_secs {
                config.collector_timeout_secs = value;
            }
            if let Some(value) = agent.collector_max_output_bytes {
                config.collector_max_output_bytes = value;
            }
        }
        if let Some(server) = file_config.server {
            if let Some(value) = server.url {
                config.server_url = value;
            }
            if let Some(value) = server.ca_cert_path {
                config.ca_cert_path = if value.is_empty() { None } else { Some(value) };
            }
            if let Some(value) = server.insecure_skip_tls_verify {
                config.insecure_skip_tls_verify = value;
            }
        }
        if let Some(logging) = file_config.logging {
            if let Some(value) = logging.level {
                config.log_policy.log_level = value;
            }
            if let Some(value) = logging.dir {
                config.log_policy.log_dir = value;
            }
            if let Some(value) = logging.file {
                crate::platform_log::validate_log_file_name(&value)?;
                config.log_file = value.clone();
                config.log_policy.log_file = value;
            }
            if let Some(value) = logging.append {
                config.log_append = value;
            }
            if let Some(value) = logging.max_size_mb {
                config.log_policy.log_max_file_bytes = value.saturating_mul(1024 * 1024);
            }
            if let Some(value) = logging.retention_days {
                config.log_policy.log_retention_days = value;
            }
            if let Some(value) = logging.max_files {
                config.log_policy.log_retention_files = value;
            }
            crate::platform_log::validate_policy(&config.log_policy)?;
        }

        if let Some(gc) = file_config.gpu_collectors {
            if let Some(root) = gc.root {
                if !root.trim().is_empty() {
                    config.collector_root = Some(root);
                }
            }
            if let Some(mode) = gc.mode {
                match mode.as_str() {
                    "explicit" | "auto" => config.collector_mode = mode,
                    other => anyhow::bail!(
                        "gpu_collectors.mode must be 'explicit' or 'auto', got '{other}'"
                    ),
                }
            }
            if let Some(enabled) = gc.enabled {
                config.collector_enabled = enabled;
            }
            if let Some(disabled) = gc.disabled {
                config.collector_disabled = disabled;
            }
            config.collector_env = gc.env;
        }

        validate_runtime_values(&config)?;

        Ok(config)
    }

    pub fn source_label(source: ConfigSource) -> &'static str {
        match source {
            ConfigSource::Cli => "cli (--config)",
            ConfigSource::Env => "env (LIGHTAI_AGENT_CONFIG)",
            ConfigSource::ExecutableDir => "/etc/lightai/lightai-agent.toml",
            ConfigSource::BuiltInDefault => "built_in_default",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    agent: Option<AgentSection>,
    server: Option<ServerSection>,
    gpu_collectors: Option<GpuCollectorsSection>,
    logging: Option<LoggingSection>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentSection {
    listen_addr: Option<String>,
    server_url: Option<String>,
    node_name: Option<String>,
    state_path: Option<String>,
    heartbeat_interval_secs: Option<u64>,
    task_poll_interval_secs: Option<u64>,
    config_refresh_interval_secs: Option<u64>,
    metrics_sample_interval_secs: Option<u64>,
    command_timeout_secs: Option<u64>,
    environment_check_timeout_secs: Option<u64>,
    allowed_model_dirs: Option<Vec<String>>,
    collector_timeout_secs: Option<u64>,
    collector_max_output_bytes: Option<usize>,
}

fn validate_runtime_values(config: &Config) -> anyhow::Result<()> {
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
        if !(min..=3600).contains(&value) {
            anyhow::bail!("{name} must be between {min} and 3600");
        }
    }
    if !(1..=86_400).contains(&config.command_timeout_secs) {
        anyhow::bail!("command_timeout_secs must be between 1 and 86400");
    }
    if !(3..=120).contains(&config.environment_check_timeout_secs) {
        anyhow::bail!("environment_check_timeout_secs must be between 3 and 120");
    }
    if !(1..=86_400).contains(&config.collector_timeout_secs) {
        anyhow::bail!("collector_timeout_secs must be between 1 and 86400");
    }
    if config.collector_max_output_bytes == 0
        || config.collector_max_output_bytes > 16 * 1024 * 1024
    {
        anyhow::bail!("collector_max_output_bytes must be between 1 and 16777216");
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServerSection {
    url: Option<String>,
    ca_cert_path: Option<String>,
    insecure_skip_tls_verify: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GpuCollectorsSection {
    root: Option<String>,
    mode: Option<String>,
    enabled: Option<Vec<String>>,
    disabled: Option<Vec<String>>,
    #[serde(default)]
    env: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LoggingSection {
    level: Option<String>,
    dir: Option<String>,
    file: Option<String>,
    append: Option<bool>,
    max_size_mb: Option<u64>,
    retention_days: Option<u64>,
    max_files: Option<usize>,
}

fn hostname() -> String {
    std::env::var("HOSTNAME").unwrap_or_else(|_| "lightai-agent".to_string())
}

/// Template TOML content for `lightai-agent config init`.
pub const CONFIG_TEMPLATE: &str = r#"# LightAI Agent configuration.
# Generated by: lightai-agent config init

[agent]
# Agent local listen address.
listen_addr = "127.0.0.1:18081"

# Agent state file path.
state_path = "data/agent-state.toml"

# Local runtime defaults. Server runtime policy only overrides fields it explicitly sends.
heartbeat_interval_secs = 5
task_poll_interval_secs = 2
config_refresh_interval_secs = 10
metrics_sample_interval_secs = 10
command_timeout_secs = 5
environment_check_timeout_secs = 5
allowed_model_dirs = []
collector_timeout_secs = 5
collector_max_output_bytes = 1048576

[server]
# LightAI Server URL (HTTPS required for production).
url = "https://127.0.0.1:18443"

# Path to CA certificate for Server TLS verification.
ca_cert_path = "./certs/ca.crt"

# WARNING: Only for temporary diagnostics.  Never use in production.
# insecure_skip_tls_verify = false

[logging]
level = "info"
dir = "./logs"
file = "lightai-agent.log"
append = true
max_size_mb = 100
retention_days = 14
max_files = 20

# ── GPU / accelerator collector configuration ──
# Paths are relative to the process CWD.
# With systemd WorkingDirectory=/opt/lightai, root="./collectors/gpu"
# resolves to /opt/lightai/collectors/gpu.
#
# Enabling workflow:
#   1. Place collector files on the agent machine:
#        /opt/lightai/collectors/gpu/nvidia-wsl/{collector.toml,discover.sh,metrics.sh}
#   2. Register via Server CLI (recommended):
#        lightai-server collector register --dir /opt/lightai/collectors/gpu/nvidia-wsl
#      Or inspect + Web:
#        lightai-agent collector inspect /opt/lightai/collectors/gpu/nvidia-wsl
#        -> paste JSON into Web collector registry page
#   3. Start the agent
#
# The framework is fail-closed: without a registered Server registry entry
# matching id+version+hash, the collector will NOT execute.
#
# The default nvidia-wsl collector uses /usr/lib/wsl/lib/nvidia-smi.
# For non-WSL environments, edit the NVIDIA_SMI path in the collector scripts
# and re-register via the Server CLI.

[gpu_collectors]
root = "./collectors/gpu"
mode = "explicit"         # "explicit" (only enabled list) or "auto" (scan all)
enabled = ["nvidia-wsl"]
# disabled = []
#
# Optional environment variables are scoped to one collector id.
# [gpu_collectors.env.metax]
# MX_SMI = "/usr/bin/mx-smi"
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
    }

    #[test]
    fn parses_minimal_agent_config() {
        let toml = "[agent]\nlisten_addr = \"0.0.0.0:9090\"\n";
        let config = Config::from_toml(toml).unwrap();
        assert_eq!(config.listen_addr, "0.0.0.0:9090");
        assert_eq!(config.collector_root.as_deref(), Some("./collectors/gpu"));
    }

    #[test]
    fn missing_gpu_collectors_section_not_an_error() {
        let toml = "[agent]\nnode_name = \"test-node\"\n";
        let config = Config::from_toml(toml).unwrap();
        assert_eq!(config.node_name, "test-node");
        assert_eq!(config.collector_root.as_deref(), Some("./collectors/gpu"));
    }

    #[test]
    fn parses_gpu_collectors_section() {
        let toml = r#"
[agent]
node_name = "gpu-01"

[gpu_collectors]
root = "/opt/lightai/collectors/gpu"
mode = "explicit"
enabled = ["nvidia-wsl"]
disabled = ["example-disabled"]

[gpu_collectors.env.metax]
MX_SMI = "/usr/bin/mx-smi"
"#;
        let config = Config::from_toml(toml).unwrap();
        assert_eq!(
            config.collector_root,
            Some("/opt/lightai/collectors/gpu".to_string())
        );
        assert_eq!(config.collector_mode, "explicit");
        assert_eq!(config.collector_enabled, vec!["nvidia-wsl"]);
        assert_eq!(config.collector_env["metax"]["MX_SMI"], "/usr/bin/mx-smi");
    }

    #[test]
    fn gpu_collectors_invalid_mode_errors() {
        let toml = "[gpu_collectors]\nroot = \"/tmp/gpu\"\nmode = \"invalid\"\n";
        assert!(Config::from_toml(toml).is_err());
    }

    #[test]
    fn config_template_parses() {
        let config = Config::from_toml(CONFIG_TEMPLATE).unwrap();
        assert_eq!(config.listen_addr, "127.0.0.1:18081");
        assert_eq!(config.collector_root.as_deref(), Some("./collectors/gpu"));
    }

    #[test]
    fn config_template_with_gpu_uncommented_parses() {
        let toml = CONFIG_TEMPLATE
            .replace("# [gpu_collectors]", "[gpu_collectors]")
            .replace("# root =", "root =")
            .replace("# mode =", "mode =")
            .replace("# enabled =", "enabled =")
            .replace("# disabled =", "disabled =");
        let config = Config::from_toml(&toml).unwrap();
        assert_eq!(config.collector_root, Some("./collectors/gpu".to_string()));
        assert_eq!(config.collector_mode, "explicit");
        assert_eq!(config.collector_enabled, vec!["nvidia-wsl"]);
    }

    #[test]
    fn cli_path_has_top_priority() {
        let _guard = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let cli_file = dir.path().join("cli.toml");
        std::fs::write(&cli_file, "[agent]\nnode_name = \"cli-node\"\n").unwrap();
        // Set env to point somewhere else.
        let env_file = dir.path().join("env.toml");
        std::fs::write(&env_file, "[agent]\nnode_name = \"env-node\"\n").unwrap();
        std::env::set_var("LIGHTAI_AGENT_CONFIG", env_file.to_str().unwrap());

        let (config, source) =
            Config::load_with_priority(Some(cli_file.to_str().unwrap())).unwrap();
        assert_eq!(config.node_name, "cli-node");
        assert_eq!(source, ConfigSource::Cli);

        std::env::remove_var("LIGHTAI_AGENT_CONFIG");
    }

    #[test]
    fn env_path_falls_back_from_cli() {
        let _guard = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let env_file = dir.path().join("env.toml");
        std::fs::write(&env_file, "[agent]\nnode_name = \"env-node\"\n").unwrap();
        std::env::set_var("LIGHTAI_AGENT_CONFIG", env_file.to_str().unwrap());

        let (config, source) = Config::load_with_priority(None).unwrap();
        assert_eq!(config.node_name, "env-node");
        assert_eq!(source, ConfigSource::Env);

        std::env::remove_var("LIGHTAI_AGENT_CONFIG");
    }

    #[test]
    fn explicit_cli_missing_file_errors() {
        let result = Config::load_with_priority(Some("/nonexistent/path/config.toml"));
        assert!(result.is_err());
    }

    #[test]
    fn explicit_env_missing_file_errors() {
        let _guard = env_lock();
        std::env::set_var("LIGHTAI_AGENT_CONFIG", "/nonexistent/path/env.toml");
        let result = Config::load_with_priority(None);
        std::env::remove_var("LIGHTAI_AGENT_CONFIG");
        assert!(result.is_err());
    }

    #[test]
    fn no_config_falls_back_to_defaults() {
        let _guard = env_lock();
        std::env::remove_var("LIGHTAI_AGENT_CONFIG");
        let (config, source) = Config::load_with_priority(None).unwrap();
        assert_eq!(source, ConfigSource::BuiltInDefault);
        // defaults
        assert_eq!(config.listen_addr, "127.0.0.1:18081");
    }

    #[test]
    fn from_file_missing_errors() {
        let result = Config::from_file("/nonexistent/path.toml");
        assert!(result.is_err());
    }

    #[test]
    fn empty_cli_path_errors() {
        let result = Config::load_with_priority(Some(""));
        assert!(result.is_err());
    }

    // ── default-path test: uses a temporary file (not the real /etc/lightai/) ──

    #[test]
    fn env_path_overrides_default_path() {
        let _guard = env_lock();
        let dir = tempfile::tempdir().unwrap();
        let env_file = dir.path().join("env.toml");
        std::fs::write(&env_file, "[agent]\nnode_name = \"env-node\"\n").unwrap();
        std::env::set_var("LIGHTAI_AGENT_CONFIG", env_file.to_str().unwrap());

        let (config, source) = Config::load_with_priority(None).unwrap();
        std::env::remove_var("LIGHTAI_AGENT_CONFIG");
        assert_eq!(config.node_name, "env-node");
        assert_eq!(source, ConfigSource::Env);
    }
}
