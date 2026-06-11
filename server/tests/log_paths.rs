mod common;

use lightai_server::platform_log::{self, LogPolicy};

#[tokio::test]
async fn server_logs_api_reads_configured_main_log_path() {
    let (app, pool) = common::test_app_with_pool().await;
    let temp = std::env::temp_dir().join(format!(
        "lightai-server-configured-log-api-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp);
    let policy = LogPolicy {
        log_dir: temp.to_string_lossy().into_owned(),
        log_file: "configured-server.log".to_string(),
        ..LogPolicy::default()
    };
    platform_log::set_global(policy.clone());
    let stale_policy = LogPolicy {
        log_dir: temp.join("stale").to_string_lossy().into_owned(),
        log_file: "stale-server.log".to_string(),
        ..policy.clone()
    };
    sqlx::query(
        "INSERT INTO platform_settings (key, value_json, updated_at) VALUES ('server_log_policy', ?, 1)",
    )
    .bind(serde_json::to_string(&stale_policy).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    platform_log::append(
        &policy,
        &policy.log_file,
        "error",
        "configured server log entry",
    )
    .await
    .unwrap();

    let (status, body) = common::request(app, "GET", "/api/logs?source_type=server", None).await;

    assert_eq!(status, axum::http::StatusCode::OK);
    assert!(body["content"]
        .as_str()
        .unwrap()
        .contains("configured server log entry"));
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("configured-server.log"));
    assert!(!temp.join("lightai-server.log").exists());

    let _ = std::fs::remove_dir_all(temp);
}
