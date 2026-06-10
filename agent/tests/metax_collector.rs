use std::path::{Path, PathBuf};
use std::process::Command;

use lightai_agent::collector::registry::RegistryEntry;
use lightai_agent::{collector, gpu};

const METAX_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../deploy/collectors/gpu/metax"
);
const FIXTURE_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/collectors/metax"
);

#[test]
fn metax_manifest_inspects_without_empty_hash_warnings() {
    let output = collector::inspect::inspect(Path::new(METAX_DIR)).unwrap();

    assert_eq!(output.id, "metax");
    assert_eq!(output.vendor, "metax");
    assert_eq!(output.discover, "discover.sh");
    assert_eq!(output.metrics, "metrics.sh");
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
    assert!(!output.discover_sha256.is_empty());
    assert!(!output.metrics_sha256.is_empty());
}

#[test]
fn metax_discover_parses_fake_mx_smi_list() {
    let fake_bin = fake_mx_smi_dir();
    let output = run_script("discover.sh", Some(&fake_bin));

    assert!(output.status.success(), "stderr: {}", output.stderr);
    let parsed = collector::tsv::parse_discovery(&output.stdout).unwrap();
    assert_eq!(parsed.status, collector::tsv::CollectorStatus::Ok);
    assert_eq!(parsed.vendor.as_deref(), Some("metax"));
    assert_eq!(parsed.collector.as_deref(), Some("metax"));
    assert_eq!(parsed.devices.len(), 8);
    assert_eq!(parsed.devices[0].index, Some(0));
    assert_eq!(parsed.devices[0].name, "MXC500");
    assert_eq!(
        parsed.devices[0].uuid.as_deref(),
        Some("GPU-0b8d779d-fb57-dd1e-053f-618f95014f52")
    );
    assert_eq!(parsed.devices[0].driver_version.as_deref(), Some("3.6.11"));
}

#[test]
fn metax_metrics_parse_real_summary_fixture() {
    let fake_bin = fake_mx_smi_dir();
    let output = run_script("metrics.sh", Some(&fake_bin));

    assert!(output.status.success(), "stderr: {}", output.stderr);
    let parsed = collector::tsv::parse_metrics(&output.stdout).unwrap();
    assert_eq!(parsed.status, collector::tsv::CollectorStatus::Ok);
    assert_eq!(parsed.samples.len(), 8);
    let first = &parsed.samples[0];
    assert_eq!(
        first.device_key,
        "metax:GPU-0b8d779d-fb57-dd1e-053f-618f95014f52"
    );
    assert_eq!(first.memory_total_mb, Some(65536.0));
    assert_eq!(first.memory_used_mb, Some(858.0));
    assert_eq!(first.memory_free_mb, Some(64678.0));
    assert_eq!(first.utilization_percent, Some(0.0));
    assert_eq!(first.temperature_c, Some(40.0));
    assert_eq!(first.power_w, Some(57.0));
    assert_eq!(first.health_status, "ok");
}

#[test]
fn metax_scripts_report_not_available_without_mx_smi() {
    for script in ["discover.sh", "metrics.sh"] {
        let output = run_script(script, None);
        assert!(output.status.success(), "{script}: {}", output.stderr);
        let status = output.stdout.lines().next().unwrap_or_default();
        assert!(
            status.starts_with("STATUS\t1\tnot_available\tmetax\tmetax\t"),
            "{script}: {status}"
        );
        assert!(status.contains("mx-smi"), "{script}: {status}");
    }
}

#[tokio::test]
async fn metax_hash_mismatch_remains_fail_closed() {
    let dir = collector::CollectorDir::from_dir(Path::new(METAX_DIR)).unwrap();
    let mut entry = registry_entry(&dir, true);
    entry.metrics_sha256 = "0".repeat(64);

    let (gpus, errors) = gpu::collect_gpus(&collector_config(vec![entry], vec![])).await;

    assert!(gpus.is_empty());
    assert!(
        errors.iter().any(|error| error.contains("hash mismatch")),
        "{errors:?}"
    );
}

#[tokio::test]
async fn disabled_metax_collector_does_not_execute() {
    let dir = collector::CollectorDir::from_dir(Path::new(METAX_DIR)).unwrap();
    let entry = registry_entry(&dir, true);

    let (gpus, errors) =
        gpu::collect_gpus(&collector_config(vec![entry], vec!["metax".to_string()])).await;

    assert!(gpus.is_empty());
    assert!(
        errors
            .iter()
            .any(|error| error.contains("disabled in Agent config")),
        "{errors:?}"
    );
}

#[test]
fn release_package_includes_and_marks_metax_scripts_executable() {
    let package_script = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../scripts/package-release.sh"
    ))
    .unwrap();

    assert!(package_script.contains("deploy/collectors"));
    assert!(package_script.contains("collectors/gpu/metax/discover.sh"));
    assert!(package_script.contains("collectors/gpu/metax/metrics.sh"));
}

struct ScriptResult {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

fn run_script(script: &str, fake_bin: Option<&Path>) -> ScriptResult {
    let path = Path::new(METAX_DIR).join(script);
    let mut command = Command::new("/bin/sh");
    command.arg(path);
    command.env_clear();
    command.env("HOME", "/tmp");
    command.env(
        "PATH",
        fake_bin
            .map(|path| format!("{}:/usr/bin:/bin", path.display()))
            .unwrap_or_else(|| "/tmp/lightai-no-mx-smi".to_string()),
    );
    let output = command.output().unwrap();
    ScriptResult {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn fake_mx_smi_dir() -> PathBuf {
    let dir = unique_temp_path("metax-fake-bin");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("mx-smi");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"-L\" ] || [ \"${{1:-}}\" = \"--list\" ]; then\n\
               /bin/cat \"{FIXTURE_DIR}/mx-smi-L.txt\"\n\
             else\n\
               /bin/cat \"{FIXTURE_DIR}/mx-smi.txt\"\n\
             fi\n"
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

fn registry_entry(dir: &collector::CollectorDir, enabled: bool) -> RegistryEntry {
    RegistryEntry {
        id: dir.manifest.id.clone(),
        vendor: dir.manifest.vendor.clone(),
        name: dir.manifest.name.clone(),
        version: dir.manifest.version.clone(),
        description: dir.manifest.description.clone(),
        discover_sha256: dir.discover_sha256.clone(),
        metrics_sha256: dir.metrics_sha256.clone(),
        enabled,
        created_at: 1,
        updated_at: 1,
    }
}

fn collector_config(registry: Vec<RegistryEntry>, disabled: Vec<String>) -> gpu::CollectorConfig {
    gpu::CollectorConfig {
        collector_root: Some(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../deploy/collectors/gpu"
        ))),
        collector_mode: "explicit".to_string(),
        collector_enabled: vec!["metax".to_string()],
        collector_disabled: disabled,
        collector_registry: registry,
        collector_timeout_secs: 5,
        collector_max_output_bytes: 1024 * 1024,
    }
}

fn unique_temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}
