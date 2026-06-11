use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::process::Stdio;
use tokio::process::Command;
use tokio::time::{timeout, Duration};

/// Compute the SHA-256 hex digest of `data`.
///
/// Implemented in-process (no external sha256sum dependency).
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    format!("{:x}", hasher.finalize())
}

/// Result of a collector script execution.
#[derive(Debug)]
pub struct ScriptOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u128,
}

/// Execute a script from memory (already validated).
///
/// The script content is passed via stdin to `/bin/sh -s`.
/// Execution is sandboxed with:
/// - Fixed PATH
/// - Limited environment (whitelist)
/// - Fixed working directory
/// - Hard timeout
/// - Output size limits
pub async fn execute_script(
    script_bytes: &[u8],
    timeout_secs: u64,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
) -> ScriptOutput {
    execute_script_with_env(
        script_bytes,
        timeout_secs,
        max_stdout_bytes,
        max_stderr_bytes,
        None,
    )
    .await
}

pub async fn execute_script_with_env(
    script_bytes: &[u8],
    timeout_secs: u64,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
    env: Option<&BTreeMap<String, String>>,
) -> ScriptOutput {
    let started = std::time::Instant::now();
    let result = timeout(
        Duration::from_secs(timeout_secs),
        run_script(script_bytes, max_stdout_bytes, max_stderr_bytes, env),
    )
    .await;

    match result {
        Ok(mut output) => {
            output.duration_ms = started.elapsed().as_millis();
            output
        }
        Err(_elapsed) => ScriptOutput {
            stdout: String::new(),
            stderr: "collector script timed out".to_string(),
            exit_code: None,
            timed_out: true,
            duration_ms: started.elapsed().as_millis(),
        },
    }
}

async fn run_script(
    script_bytes: &[u8],
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
    env: Option<&BTreeMap<String, String>>,
) -> ScriptOutput {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-s")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env(
            "PATH",
            "/usr/local/nvidia/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        )
        .env("HOME", "/tmp")
        .env("USER", "lightai")
        .current_dir("/tmp")
        .kill_on_drop(true);
    if let Some(env) = env {
        command.envs(env);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return ScriptOutput {
                stdout: String::new(),
                stderr: format!("failed to spawn collector script: {e}"),
                exit_code: None,
                timed_out: false,
                duration_ms: 0,
            };
        }
    };

    // Write script content to stdin, then drop the writer to close stdin.
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        if stdin.write_all(script_bytes).await.is_err() {
            let _ = child.kill().await;
            return ScriptOutput {
                stdout: String::new(),
                stderr: "failed to write script to stdin".to_string(),
                exit_code: None,
                timed_out: false,
                duration_ms: 0,
            };
        }
    }

    let output = match child.wait_with_output().await {
        Ok(output) => output,
        Err(e) => {
            return ScriptOutput {
                stdout: String::new(),
                stderr: format!("failed to wait for collector script: {e}"),
                exit_code: None,
                timed_out: false,
                duration_ms: 0,
            };
        }
    };

    let stdout = truncate_bytes(
        String::from_utf8_lossy(&output.stdout).into_owned(),
        max_stdout_bytes,
    );
    let stderr = truncate_bytes(
        String::from_utf8_lossy(&output.stderr).into_owned(),
        max_stderr_bytes,
    );

    ScriptOutput {
        stdout,
        stderr,
        exit_code: output.status.code(),
        timed_out: false,
        duration_ms: 0,
    }
}

fn truncate_bytes(s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = s[..end].to_string();
    truncated.push_str("\n[output truncated]");
    truncated
}

/// Check whether a file path points to a regular file that is not a symlink
/// and is not world-writable. Returns Ok(()) if safe, or an error otherwise.
pub fn check_file_permissions(path: &std::path::Path) -> anyhow::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        anyhow::bail!("{} is a symlink, not allowed", path.display());
    }
    if !meta.is_file() {
        anyhow::bail!("{} is not a regular file", path.display());
    }
    // Check world-writable.
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode();
    if mode & 0o002 != 0 {
        anyhow::bail!("{} is world-writable, not allowed", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_produces_known_hash() {
        let hash = sha256_hex(b"hello");
        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn truncate_bytes_respects_char_boundary() {
        // 'é' is 2 bytes in UTF-8: h(1) + é(2) = 3 bytes for "hé".
        // max_bytes=2 falls in the middle of 'é', must truncate at byte 1.
        let s = "héllo world".to_string();
        let t = truncate_bytes(s, 2);
        assert_eq!(t, "h\n[output truncated]");
    }

    /// The sandbox PATH must include common NVIDIA driver locations so
    /// collector scripts can find nvidia-smi even with env_clear().
    #[test]
    fn sandbox_path_includes_nvidia_locations() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let output = rt.block_on(execute_script(b"echo $PATH", 5, 4096, 4096));
        let path = output.stdout.trim();
        assert!(
            path.contains("/usr/local/nvidia/bin"),
            "sandbox PATH missing /usr/local/nvidia/bin: {path}"
        );
        assert!(
            path.contains("/usr/bin"),
            "sandbox PATH missing /usr/bin: {path}"
        );
        assert!(
            path.contains("/usr/local/bin"),
            "sandbox PATH missing /usr/local/bin: {path}"
        );
    }

    /// A script that can't find its required tool should report a clear
    /// error including what was checked and the current PATH.
    #[tokio::test]
    async fn script_not_found_reports_diagnostic() {
        let output = execute_script(
            br#"#!/bin/sh
if [ -x /tmp/no-such-tool-xyz ]; then
    echo "FOUND"
else
    echo "STATUS	1	not_available	test	test	tool not found; checked=/tmp/no-such-tool-xyz; PATH=$PATH" >&2
fi
"#,
            5,
            4096,
            4096,
        )
        .await;
        // Script should not panic/timout; stderr should have the diagnostic.
        assert!(!output.timed_out);
        let diag = format!("{}{}", output.stdout, output.stderr);
        assert!(
            diag.contains("tool not found"),
            "expected diagnostic in output: {diag}"
        );
        assert!(
            diag.contains("checked="),
            "expected checked paths in output: {diag}"
        );
    }
}
