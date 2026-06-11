CREATE TABLE IF NOT EXISTS node_runtime_config_status (
    node_id TEXT PRIMARY KEY REFERENCES nodes(id) ON DELETE CASCADE,
    effective_runtime_config_json TEXT,
    applied_status TEXT NOT NULL DEFAULT 'pending',
    requires_restart_fields_json TEXT NOT NULL DEFAULT '[]',
    last_apply_error TEXT,
    runtime_config_source TEXT NOT NULL DEFAULT 'local',
    runtime_config_reported_at INTEGER,
    collector_diagnostics_json TEXT NOT NULL DEFAULT '[]'
);
