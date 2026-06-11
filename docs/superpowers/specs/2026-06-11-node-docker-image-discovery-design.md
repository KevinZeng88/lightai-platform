# Node Docker Image Discovery Design

## Goal

Allow users creating or editing a Docker runtime environment to select an image
already present on the selected node while preserving free-form image input.

The feature is read-only. It must not pull, delete, inspect in depth, or run an
image.

## Architecture

The Server must not execute Docker commands. Image discovery uses the existing
Agent task queue:

1. Web requests images for the currently selected node.
2. Server verifies that the node exists and is online.
3. Server queues a `list_docker_images` Agent task for that node.
4. The target Agent executes a controlled Docker CLI command.
5. Agent parses the command output and reports the task result.
6. Server returns the normalized image list to Web.

This keeps node-local discovery on the Agent and reuses the existing authenticated
task poll and result reporting paths.

## Server API

Add:

```text
GET /api/nodes/{node_id}/docker/images
```

Successful response:

```json
{
  "images": [
    {
      "repository": "registry.local/qwen",
      "tag": "latest",
      "image": "registry.local/qwen:latest",
      "image_id": "sha256:abcdef...",
      "short_id": "abcdef123456",
      "size": "12.3GB",
      "created": "2026-06-10 10:00:00 +0800 CST",
      "dangling": false
    }
  ]
}
```

The Server creates a `list_docker_images` task and waits up to five seconds for
completion. The task is scoped to `node_id`; no global or Server-local image
list is used.

Error behavior:

- Missing node: `404`.
- Offline Agent: `409` with a readable message.
- Agent task timeout: `504` with a readable message.
- Docker missing, permission denied, daemon unavailable, or command failure:
  return a non-500 business error with the Agent's sanitized summary.
- Internal details and stack traces are not returned.

## Agent Capability

Add a `list_docker_images` task handler. It runs Docker with separate argv:

```text
docker image ls --no-trunc --format {{json .}}
```

Execution requirements:

- Five-second timeout.
- Null stdin and captured stdout/stderr.
- No shell command construction.
- Bounded stderr and output summaries.
- Parse one JSON object per output line.
- Preserve multiple repository/tag rows for one image ID.
- Mark `<none>:<none>` or equivalent rows as dangling.
- Build `image` only as `repository:tag`.
- Derive `short_id` from an optional `sha256:` prefix and the first 12 hex
  characters.

Agent tracing events:

- `docker_image_list_start`
- `docker_image_list_done` with `node_id`, `image_count`, and `duration_ms`
- `docker_image_list_failed` with `node_id`, `duration_ms`, failure category,
  and sanitized error summary

No tokens, credentials, authorization values, or environment secrets are
logged.

## Web Interaction

In `RuntimeEnvironmentsPanel.vue`, for both create and edit dialogs when
`deploy_type === "docker"`:

- Replace the plain image input with an Element Plus `el-select`.
- Enable `filterable`, `allow-create`, and `default-first-option`.
- Bind directly to the existing Docker image value so manually entered values
  remain valid.
- Load options from the selected node.
- Keep the current image value when the node changes.
- Clear options from the previous node before loading the new node.
- Do not load images for non-Docker runtime types.
- If no node is selected, keep free-form input enabled and show "请先选择节点".
- Show loading state during discovery.
- On failure, show "无法获取该节点镜像列表，可继续手工输入镜像名。"
  without blocking save.
- Filter dangling images from the displayed options.

Each option shows the runnable `repository:tag` as the primary label and may
show short ID, size, and creation information as secondary text.

Existing runtime environment save behavior remains unchanged. An image name not
present in the discovered list is still accepted and saved.

## State Handling

Image options are dialog-local state:

- `dockerImages`: options for the current node.
- `dockerImagesLoading`: request status.
- `dockerImagesError`: short UI error.
- A request generation or node check prevents a stale response from replacing
  options after the user switches nodes.

Opening either a create or edit Docker environment loads images for its selected
node. Switching to a non-Docker deploy type clears discovery options but does
not alter the image field.

## Testing

### Agent

- Parse valid Docker JSON lines into normalized image records.
- Preserve multiple tags for one image ID.
- Mark `<none>:<none>` as dangling.
- Report Docker executable missing.
- Report permission or daemon errors with sanitized stderr.
- Report a five-second timeout.

### Server

- The API queues `list_docker_images` for the requested node.
- The response shape matches Web requirements.
- Offline nodes return a readable conflict.
- Agent failure returns a readable business error.
- Timeout returns a gateway timeout.
- The Server never invokes Docker locally.

### Web

- Non-Docker types do not trigger discovery.
- Docker type without a node still allows manual input.
- Selecting a node loads options.
- Selecting an option updates the image field.
- A custom image not in the list can be saved.
- Failed discovery leaves manual input usable.
- Changing nodes clears stale options but preserves the typed image.
- Dangling images are hidden.

### Integration

On a node with Docker:

1. Open create and edit Docker runtime dialogs.
2. Confirm local images are listed for the selected node.
3. Select an image and save successfully.
4. Enter an image absent from the list and save successfully.
5. Confirm a different node returns its own image list.

## Deployment

Server, Agent, and Web must be packaged and deployed together because the
feature changes the task protocol and UI. Test-environment validation is
required after packaging.
