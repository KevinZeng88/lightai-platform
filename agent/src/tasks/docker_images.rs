use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::time::timeout;

const DOCKER_IMAGE_LIST_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_DOCKER_IMAGE_OUTPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DockerImage {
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DockerImageRow {
    repository: String,
    tag: String,
    #[serde(rename = "ID")]
    id: String,
    #[serde(default)]
    size: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    created_since: String,
}

pub async fn list_docker_images(node_id: &str) -> anyhow::Result<Vec<DockerImage>> {
    let started = std::time::Instant::now();
    tracing::info!(node_id, "docker_image_list_start");
    match list_docker_images_with(Path::new("docker"), DOCKER_IMAGE_LIST_TIMEOUT).await {
        Ok(images) => {
            tracing::info!(
                node_id,
                image_count = images.len(),
                duration_ms = started.elapsed().as_millis(),
                "docker_image_list_done"
            );
            Ok(images)
        }
        Err(error) => {
            let error_summary = crate::platform_log::sanitize_summary(&format!("{error:#}"), 1000);
            tracing::warn!(
                node_id,
                duration_ms = started.elapsed().as_millis(),
                error_kind = docker_image_error_kind(&error_summary),
                error = %error_summary,
                "docker_image_list_failed"
            );
            Err(error)
        }
    }
}

fn docker_image_error_kind(error: &str) -> &'static str {
    let error = error.to_ascii_lowercase();
    if error.contains("timed out") {
        "timeout"
    } else if error.contains("permission denied") {
        "permission_denied"
    } else if error.contains("no such file") || error.contains("not found") {
        "executable_missing"
    } else if error.contains("daemon") || error.contains("connect") {
        "daemon_unavailable"
    } else {
        "command_failed"
    }
}

async fn list_docker_images_with(
    program: &Path,
    timeout_duration: Duration,
) -> anyhow::Result<Vec<DockerImage>> {
    let output = timeout(
        timeout_duration,
        Command::new(program)
            .args(["image", "ls", "--no-trunc", "--format", "{{json .}}"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("docker image list timed out"))?
    .with_context(|| {
        format!(
            "failed to start docker image list command program={}",
            program.display()
        )
    })?;

    if !output.status.success() {
        let stderr =
            crate::platform_log::sanitize_summary(&String::from_utf8_lossy(&output.stderr), 1000);
        anyhow::bail!(
            "docker image list failed exit_status={} stderr={}",
            output
                .status
                .code()
                .map_or_else(|| "signal".to_string(), |code| code.to_string()),
            if stderr.is_empty() {
                "<empty>"
            } else {
                stderr.as_str()
            }
        );
    }
    if output.stdout.len() > MAX_DOCKER_IMAGE_OUTPUT_BYTES {
        anyhow::bail!(
            "docker image list output exceeds {} bytes",
            MAX_DOCKER_IMAGE_OUTPUT_BYTES
        );
    }
    let stdout =
        String::from_utf8(output.stdout).context("docker image list output is not UTF-8")?;
    parse_docker_image_lines(&stdout)
}

fn parse_docker_image_lines(output: &str) -> anyhow::Result<Vec<DockerImage>> {
    output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
        .map(|(index, line)| {
            let row: DockerImageRow = serde_json::from_str(line)
                .with_context(|| format!("invalid docker image list JSON at line {}", index + 1))?;
            let dangling = row.repository == "<none>" || row.tag == "<none>";
            let short_id = row
                .id
                .strip_prefix("sha256:")
                .unwrap_or(&row.id)
                .chars()
                .take(12)
                .collect();
            Ok(DockerImage {
                image: format!("{}:{}", row.repository, row.tag),
                repository: row.repository,
                tag: row.tag,
                image_id: row.id,
                short_id,
                size: row.size,
                created: row.created_at,
                created_since: row.created_since,
                dangling,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::{list_docker_images_with, parse_docker_image_lines};

    #[test]
    fn parses_tagged_multiple_and_dangling_images() {
        let output = [
            r#"{"Repository":"registry.local/qwen","Tag":"latest","ID":"sha256:abcdef1234567890","CreatedAt":"2026-06-10 10:00:00 +0800 CST","CreatedSince":"2 days ago","Size":"12.3GB"}"#,
            r#"{"Repository":"registry.local/qwen","Tag":"v1","ID":"sha256:abcdef1234567890","CreatedAt":"2026-06-10 10:00:00 +0800 CST","CreatedSince":"2 days ago","Size":"12.3GB"}"#,
            r#"{"Repository":"<none>","Tag":"<none>","ID":"sha256:1234567890abcdef","CreatedAt":"2026-06-09 10:00:00 +0800 CST","CreatedSince":"3 days ago","Size":"1.2GB"}"#,
        ]
        .join("\n");

        let images = parse_docker_image_lines(&output).unwrap();

        assert_eq!(images.len(), 3);
        assert_eq!(images[0].image, "registry.local/qwen:latest");
        assert_eq!(images[0].short_id, "abcdef123456");
        assert_eq!(images[1].image, "registry.local/qwen:v1");
        assert!(!images[1].dangling);
        assert!(images[2].dangling);
    }

    #[tokio::test]
    async fn executes_docker_image_list_and_parses_output() {
        let temp = tempfile::tempdir().unwrap();
        let program = write_script(
            temp.path(),
            "docker-ok",
            "#!/bin/sh\nprintf '%s\\n' '{\"Repository\":\"registry.local/qwen\",\"Tag\":\"latest\",\"ID\":\"sha256:abcdef1234567890\",\"CreatedAt\":\"2026-06-10\",\"CreatedSince\":\"1 day ago\",\"Size\":\"12.3GB\"}'\n",
        );

        let images = list_docker_images_with(&program, Duration::from_secs(1))
            .await
            .unwrap();

        assert_eq!(images.len(), 1);
        assert_eq!(images[0].image, "registry.local/qwen:latest");
    }

    #[tokio::test]
    async fn reports_missing_docker_executable() {
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("missing-docker");

        let error = list_docker_images_with(&program, Duration::from_secs(1))
            .await
            .unwrap_err();

        assert!(error
            .to_string()
            .contains("failed to start docker image list command"));
    }

    #[tokio::test]
    async fn reports_command_failure_with_stderr() {
        let temp = tempfile::tempdir().unwrap();
        let program = write_script(
            temp.path(),
            "docker-fail",
            "#!/bin/sh\necho 'permission denied connecting to daemon' >&2\nexit 1\n",
        );

        let error = list_docker_images_with(&program, Duration::from_secs(1))
            .await
            .unwrap_err();

        assert!(error
            .to_string()
            .contains("permission denied connecting to daemon"));
    }

    #[tokio::test]
    async fn reports_command_timeout() {
        let temp = tempfile::tempdir().unwrap();
        let program = write_script(temp.path(), "docker-slow", "#!/bin/sh\nsleep 1\n");

        let error = list_docker_images_with(&program, Duration::from_millis(20))
            .await
            .unwrap_err();

        assert!(error.to_string().contains("timed out"));
    }

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, contents: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&path, permissions).unwrap();
        path
    }
}
