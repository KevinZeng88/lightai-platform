# Agent Runtime Config And Observability Implementation Plan

> **For agentic workers:** REQUIRED: Use superpowers:subagent-driven-development (if subagents available) or superpowers:executing-plans to implement this plan. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Unify Agent runtime configuration, persist desired/effective state, make logging append-safe with retention, and add actionable Agent/Server/GPU diagnostics.

**Architecture:** Extend the existing global/node policy and config-version flow instead of adding another configuration service. Use one nested runtime config for policy storage and wire delivery, keep bootstrap-only paths local, persist the Agent's sanitized effective report as JSON, and enrich the existing collector report with execution and parser diagnostics.

**Tech Stack:** Rust, Axum, SQLx/SQLite, Tokio, tracing, shell collectors, Vue 3/TypeScript.

---

### Task 1: Runtime Config Models

**Files:**
- Modify: `agent/src/models.rs`
- Modify: `agent/src/config.rs`
- Modify: `agent/src/heartbeat.rs`
- Modify: `server/src/models.rs`
- Modify: `server/src/repository.rs`
- Test: `agent/tests/config_state_metrics.rs`
- Test: `server/tests/stage2_api.rs`

- [ ] Add failing tests for defaults, validation, nested JSON, updates, and failed apply preservation.
- [ ] Introduce nested logging and GPU collector runtime sections.
- [ ] Replace flat policy merge and wire fields.
- [ ] Apply intervals, logging, and collector settings atomically.

### Task 2: Effective Runtime Persistence And API

**Files:**
- Create: `migrations/0006_agent_runtime_config.sql`
- Modify: `server/src/repository.rs`
- Modify: `server/src/routes.rs`
- Modify: `server/src/models.rs`
- Test: `server/tests/agent_recovery_api.rs`
- Test: `server/tests/stage2_api.rs`

- [ ] Add failing persistence and PATCH authorization tests.
- [ ] Store effective runtime report and apply state in `node_status`.
- [ ] Add PATCH updates while retaining the existing route layout.
- [ ] Return desired/effective state and audit updates.

### Task 3: Logging Bootstrap And Rotation

**Files:**
- Modify: `agent/src/platform_log.rs`
- Modify: `server/src/platform_log.rs`
- Modify: `agent/src/main.rs`
- Modify: `server/src/main.rs`
- Modify: `scripts/package-release.sh`
- Modify: `scripts/verify-local-deployment.sh`
- Test: `agent/tests/file_tasks.rs`
- Test: `server/tests/config.rs`

- [ ] Add failing append, timestamp rotation, age/count retention, and sanitization tests.
- [ ] Add bootstrap logging fields and runtime logging policy conversion.
- [ ] Serialize rotation checks and use timestamped archives.
- [ ] Stop redirecting stdout/stderr into the managed main log.

### Task 4: Collector Diagnostics

**Files:**
- Modify: `agent/src/collector/tsv.rs`
- Modify: `agent/src/collector/execute.rs`
- Modify: `agent/src/gpu/mod.rs`
- Modify: `agent/src/heartbeat.rs`
- Test: `agent/tests/collector_fail_closed.rs`
- Test: `agent/tests/metax_collector.rs`

- [ ] Add failing parser-statistics and aggregation tests.
- [ ] Track malformed rows, ignored rows, output sizes, duration, decisions, and outcomes.
- [ ] Log scan, gate, execution, parse, zero-device reason, and aggregate summaries.
- [ ] Preserve fail-closed registry/hash checks and partial-success behavior.

### Task 5: Server And Agent Critical Logs

**Files:**
- Modify: `agent/src/heartbeat.rs`
- Modify: `agent/src/tasks/mod.rs`
- Modify: `server/src/main.rs`
- Modify: `server/src/db.rs`
- Modify: `server/src/routes.rs`
- Modify: `server/src/agent_tasks.rs`

- [ ] Add stable start/success/failure/duration events to registration, heartbeat, task poll/result, database startup, registry fetch, and config update paths.
- [ ] Sanitize and truncate external-command summaries.
- [ ] Keep high-frequency success paths at debug level.

### Task 6: Web Runtime Config

**Files:**
- Modify: `web/src/types.ts`
- Modify: `web/src/api.ts`
- Modify: `web/src/components/ConfigPanel.vue`
- Modify: `web/src/components/NodesPanel.vue`

- [ ] Replace flat policy types with nested runtime config and patch types.
- [ ] Edit desired config and show effective/apply state.
- [ ] Allow admin global updates and admin/operator node updates.
- [ ] Hide collector environment values in effective summaries.

### Task 7: Verification

- [ ] Run focused Agent collector and MetaX tests.
- [ ] Run full Agent and Server tests.
- [ ] Run workspace tests, formatting, and clippy.
- [ ] Build Web.
- [ ] Build the Docker release package and inspect collector contents.
