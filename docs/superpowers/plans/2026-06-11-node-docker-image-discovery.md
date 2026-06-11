# Node Docker Image Discovery Implementation Plan

> **For agentic workers:** REQUIRED: Use superpowers:subagent-driven-development (if subagents available) or superpowers:executing-plans to implement this plan. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let create and edit Docker runtime dialogs discover images from the selected node while preserving arbitrary manual image input.

**Architecture:** The Web calls a node-scoped Server API. The Server queues a `list_docker_images` task and waits up to five seconds. The target Agent runs a controlled `docker image ls` command, parses line-delimited JSON, and reports normalized image records through the existing task result channel.

**Tech Stack:** Rust, Axum, SQLx, Tokio, Docker CLI, Vue 3, Element Plus, TypeScript.

---

## Chunk 1: Agent Image Discovery

### Task 1: Parse and execute Docker image listing

**Files:**
- Create: `agent/src/tasks/docker_images.rs`
- Modify: `agent/src/tasks/mod.rs`
- Test: `agent/src/tasks/docker_images.rs`

- [ ] Write failing parser tests for tagged images, multiple tags, short IDs, and dangling images.
- [ ] Run `cargo test -p lightai-agent docker_images --lib` and confirm missing implementation failures.
- [ ] Implement `DockerImage`, line-delimited Docker JSON parsing, and short-ID normalization.
- [ ] Write failing async tests using a controlled fake executable for success, command failure, missing executable, and timeout.
- [ ] Implement argv-only execution with a five-second production timeout, bounded output, and actionable errors.
- [ ] Add `list_docker_images` handling to `agent/src/tasks/mod.rs`.
- [ ] Add `docker_image_list_start`, `docker_image_list_done`, and `docker_image_list_failed` tracing events.
- [ ] Run Agent unit and task tests.

## Chunk 2: Server Task Bridge

### Task 2: Add node-scoped Docker image API

**Files:**
- Modify: `server/src/models.rs`
- Modify: `server/src/domain/runtimes.rs`
- Modify: `server/src/routes.rs`
- Test: `server/tests/runtime_api.rs`

- [ ] Write failing API tests proving the requested node receives a `list_docker_images` task and normalized results are returned.
- [ ] Add failing tests for offline Agent, Agent command failure, and task timeout.
- [ ] Run targeted Server tests and confirm failures are due to the missing endpoint.
- [ ] Add Docker image response models.
- [ ] Implement task creation, notification, five-second result wait, and readable `409/504` errors.
- [ ] Add `GET /api/nodes/{node_id}/docker/images`.
- [ ] Run targeted Server tests.

## Chunk 3: Web Input and Discovery State

### Task 3: Add creatable image selector

**Files:**
- Modify: `web/src/types.ts`
- Modify: `web/src/api.ts`
- Create: `web/src/utils/dockerImages.ts`
- Modify: `web/src/components/RuntimeEnvironmentsPanel.vue`
- Test: `web/tests/dockerImages.test.mjs`

- [ ] Write failing utility tests for dangling filtering, stale-request rejection, and preserving manual values.
- [ ] Run `node --test tests/dockerImages.test.mjs` and confirm missing implementation failure.
- [ ] Add Docker image API types and fetch function.
- [ ] Implement small pure helpers for visible options and node-change state.
- [ ] Replace the Docker image input with `el-select` using `filterable`, `allow-create`, and `default-first-option`.
- [ ] Load on create/edit Docker dialogs and node changes; clear stale options without clearing the image value.
- [ ] Show loading, no-node guidance, and non-blocking failure text.
- [ ] Run Web utility tests and production build.

## Chunk 4: Full Verification

### Task 4: Validate and package

**Files:**
- Verify all modified files.

- [ ] Run `cargo fmt --all --check`.
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings`.
- [ ] Run `cargo test --workspace`.
- [ ] Run `cargo build --workspace`.
- [ ] Run `node --test web/tests/*.test.mjs`.
- [ ] Run `cd web && npm run build`.
- [ ] Run `git diff --check` and review the focused diff.
- [ ] Package Server, Agent, and Web together for test-environment validation.
