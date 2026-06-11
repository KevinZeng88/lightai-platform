use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Executor, Row, SqlitePool};
use std::str::FromStr;

pub async fn connect(database_url: &str) -> anyhow::Result<SqlitePool> {
    let started = std::time::Instant::now();
    tracing::info!(
        database_url = %crate::platform_log::sanitize_summary(database_url, 256),
        "db_open_start"
    );
    ensure_sqlite_parent_dir(database_url).await?;

    let options = SqliteConnectOptions::from_str(database_url)?
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal);

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    migrate(&pool).await?;
    tracing::info!(
        duration_ms = started.elapsed().as_millis(),
        migration_status = "applied",
        "db_open_success"
    );
    Ok(pool)
}

pub async fn migrate(pool: &SqlitePool) -> anyhow::Result<()> {
    execute_sql_file(pool, include_str!("../../migrations/0001_init.sql")).await?;
    execute_sql_file(pool, include_str!("../../migrations/0002_stage2_nodes.sql")).await?;
    // Agent identity rules: name globally unique, hostname globally unique.
    pool.execute("CREATE UNIQUE INDEX IF NOT EXISTS idx_nodes_name ON nodes(name)")
        .await?;
    pool.execute("CREATE UNIQUE INDEX IF NOT EXISTS idx_nodes_hostname ON nodes(hostname)")
        .await?;
    execute_sql_file(
        pool,
        include_str!("../../migrations/0003_stage3a_models.sql"),
    )
    .await?;
    execute_sql_file(pool, include_str!("../../migrations/0005_platform.sql")).await?;
    execute_sql_file(
        pool,
        include_str!("../../migrations/0006_agent_runtime_config.sql"),
    )
    .await?;
    ensure_node_runtime_config_columns(pool).await?;
    Ok(())
}

async fn ensure_node_runtime_config_columns(pool: &SqlitePool) -> anyhow::Result<()> {
    let columns = sqlx::query("PRAGMA table_info(node_runtime_config_status)")
        .fetch_all(pool)
        .await?;
    if !columns
        .iter()
        .any(|row| row.get::<String, _>("name") == "collector_diagnostics_json")
    {
        pool.execute(
            "ALTER TABLE node_runtime_config_status \
             ADD COLUMN collector_diagnostics_json TEXT NOT NULL DEFAULT '[]'",
        )
        .await?;
    }
    Ok(())
}

async fn ensure_sqlite_parent_dir(database_url: &str) -> anyhow::Result<()> {
    let path = database_url
        .strip_prefix("sqlite://")
        .unwrap_or(database_url);
    if path == ":memory:" || path.starts_with("file:") {
        return Ok(());
    }

    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }

    Ok(())
}

async fn execute_sql_file(pool: &SqlitePool, sql: &str) -> anyhow::Result<()> {
    for statement in sql.split(';') {
        let statement = statement.trim();
        if !statement.is_empty() && !statement.starts_with("--") {
            pool.execute(statement).await?;
        }
    }
    Ok(())
}
