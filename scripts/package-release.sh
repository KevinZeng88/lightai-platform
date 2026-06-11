#!/usr/bin/env bash
set -euo pipefail

# ── package-release.sh ──
# Full release: compiles Rust binaries + web dist, assembles a Linux binary
# release tarball with manifest, state file, and version tracking.
#
# Usage:
#   bash scripts/package-release.sh [VERSION] [SUFFIX]
#   bash scripts/package-release.sh --version v0.2.0 [--suffix glibc2.28]
#   bash scripts/package-release.sh --bump patch [--dry-run] [--write-version]
#   bash scripts/package-release.sh --bump minor --force --write-version
#
# Options:
#   --version VERSION    Use explicit version (e.g. v1.0.0)
#   --bump major|minor|patch  Derive version by bumping VERSION file
#   --suffix SUFFIX      Default "native"; use "glibc2.28" for RHEL 8 compat
#   --dry-run            Print what would happen, do not build or write files
#   --write-version      Update VERSION file on success
#   --force              Allow overwriting existing release

# ═══════════════════════════════════════════════════════════════════════
# Version management functions
# ═══════════════════════════════════════════════════════════════════════

read_version_file() {
    local f="${1:-VERSION}"
    if [ -f "$f" ]; then
        head -1 "$f" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//'
    else
        echo ""
    fi
}

parse_semver() {
    # Parses "v1.2.3" into three variables: MAJOR MINOR PATCH
    # Sets them in the caller's scope via nameref or stdout.
    # Returns semver parts as: echo "$major $minor $patch"
    local ver="${1#v}"
    local major minor patch
    major="${ver%%.*}"
    local rest="${ver#*.}"
    minor="${rest%%.*}"
    patch="${rest#*.}"
    patch="${patch%%-*}"   # strip pre-release suffix
    echo "${major:-0} ${minor:-0} ${patch:-0}"
}

bump_version() {
    local current="$1" level="$2"
    local ver
    ver=$(parse_semver "$current")
    local major minor patch
    read -r major minor patch <<< "$ver"
    case "$level" in
        major) major=$((major + 1)); minor=0; patch=0 ;;
        minor) minor=$((minor + 1)); patch=0 ;;
        patch) patch=$((patch + 1)) ;;
        *) echo "ERROR: unknown bump level '$level'" >&2; exit 1 ;;
    esac
    echo "v${major}.${minor}.${patch}"
}

version_lt() {
    # Returns 0 (true) if $1 < $2 (semver comparison).
    local a b
    a=$(parse_semver "$1")
    b=$(parse_semver "$2")
    local a1 a2 a3 b1 b2 b3
    read -r a1 a2 a3 <<< "$a"
    read -r b1 b2 b3 <<< "$b"
    [ "$a1" -lt "$b1" ] && return 0
    [ "$a1" -gt "$b1" ] && return 1
    [ "$a2" -lt "$b2" ] && return 0
    [ "$a2" -gt "$b2" ] && return 1
    [ "$a3" -lt "$b3" ] && return 0
    return 1
}

version_le() {
    version_lt "$1" "$2" && return 0
    [ "$1" = "$2" ] && return 0
    return 1
}

is_valid_semver() {
    [[ "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]
}

# ═══════════════════════════════════════════════════════════════════════
# Argument parsing
# ═══════════════════════════════════════════════════════════════════════

PROJECT_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "${PROJECT_ROOT}"

ARG_VERSION=""
ARG_BUMP=""
ARG_SUFFIX="native"
ARG_DRY_RUN="false"
ARG_WRITE_VERSION="false"
ARG_FORCE="false"
ARG_SKIP_BUILD="false"

# Parse named options.  Positional VERSION and SUFFIX still work for
# backwards compatibility.
while [[ $# -gt 0 ]]; do
    case "$1" in
        --version) ARG_VERSION="${2:-}"; shift 2 ;;
        --bump)    ARG_BUMP="${2:-}"; shift 2 ;;
        --suffix)  ARG_SUFFIX="${2:-}"; shift 2 ;;
        --dry-run) ARG_DRY_RUN="true"; shift ;;
        --write-version) ARG_WRITE_VERSION="true"; shift ;;
        --force)   ARG_FORCE="true"; shift ;;
        --skip-build) ARG_SKIP_BUILD="true"; shift ;;
        --help|-h)
            echo "Usage: $0 [--version VERSION | --bump LEVEL] [--suffix SUFFIX] [--dry-run] [--write-version] [--force]"
            echo "       $0 VERSION [SUFFIX]   (backwards-compatible positional form)"
            exit 0
            ;;
        -*)
            echo "ERROR: unknown option: $1" >&2; exit 1 ;;
        *)
            # Positional arguments: first is VERSION, second is SUFFIX.
            if [ -z "${ARG_VERSION}" ] && [ -z "${ARG_BUMP}" ]; then
                ARG_VERSION="$1"
            else
                ARG_SUFFIX="$1"
            fi
            shift
            ;;
    esac
done

# Validate required option values (guarded against set -u via ${2:-} above).
if [ -n "${ARG_VERSION}" ] && ! is_valid_semver "${ARG_VERSION}"; then
    echo "ERROR: --version requires a valid semver (e.g. v1.0.0), got '${ARG_VERSION}'" >&2; exit 1
fi
if [ -n "${ARG_BUMP}" ] && [[ ! "${ARG_BUMP}" =~ ^(major|minor|patch)$ ]]; then
    echo "ERROR: --bump requires major, minor, or patch, got '${ARG_BUMP}'" >&2; exit 1
fi

# Derive VERSION.
VERSION_FILE="${PROJECT_ROOT}/VERSION"
FILE_VERSION=$(read_version_file "${VERSION_FILE}")

if [ -n "${ARG_VERSION}" ]; then
    VERSION="${ARG_VERSION}"
elif [ -n "${ARG_BUMP}" ]; then
    BASE="${FILE_VERSION:-v0.1.0}"
    if [ -z "${FILE_VERSION}" ]; then
        echo "WARNING: VERSION file missing; using default base ${BASE}"
    fi
    VERSION=$(bump_version "${BASE}" "${ARG_BUMP}")
    echo "  bump ${ARG_BUMP}: ${BASE} → ${VERSION}"
else
    # Positional or default.
    VERSION="${FILE_VERSION:-v0.1.0}"
fi

if ! is_valid_semver "${VERSION}"; then
    echo "ERROR: invalid version '${VERSION}' (expected vMAJOR.MINOR.PATCH)" >&2
    exit 1
fi

SUFFIX="${ARG_SUFFIX}"
RELEASE_NAME="lightai-platform-${VERSION}-linux-x86_64-${SUFFIX}"
RELEASE_DIR="release/${RELEASE_NAME}"
MANIFEST_ARCHIVE_DIR="release-manifests/${VERSION}"

# Check for existing release (only the completed tar.gz matters;
# a bare directory without the tarball is a leftover from a failed build).
if [ -f "release/${RELEASE_NAME}.tar.gz" ]; then
    if [ "${ARG_FORCE}" != "true" ]; then
        echo "ERROR: release ${VERSION}.tar.gz already exists. Use --force to overwrite." >&2
        exit 1
    fi
    echo "  overwriting existing release ${VERSION} (--force)"
fi

echo "=== Full release ${VERSION} (${SUFFIX}) ==="
echo "  project:  ${PROJECT_ROOT}"
echo "  version:  ${VERSION}"
echo "  suffix:   ${SUFFIX}"
echo "  dry-run:  ${ARG_DRY_RUN}"
echo ""

if [ "${ARG_DRY_RUN}" = "true" ]; then
    echo "[DRY RUN] Would build release ${VERSION} (${SUFFIX})"
    echo "[DRY RUN] Would create: release/${RELEASE_NAME}.tar.gz"
    echo "[DRY RUN] Would archive: ${MANIFEST_ARCHIVE_DIR}/release-manifest.json"
    echo "[DRY RUN] Would update: release-index.json"
    if [ "${ARG_WRITE_VERSION}" = "true" ]; then
        echo "[DRY RUN] Would write: VERSION ← ${VERSION}"
    fi
    echo "[DRY RUN] Done. No files changed."
    exit 0
fi

# ═══════════════════════════════════════════════════════════════════════
# Build steps
# ═══════════════════════════════════════════════════════════════════════

# ── 1. Build Rust binaries ──
if [ "${ARG_SKIP_BUILD}" = "true" ]; then
    echo "[1/8] Skipping Rust build (--skip-build)"
    echo "[2/8] Skipping Web build (--skip-build)"
else
    echo "[1/8] Building Rust release binaries..."
    cargo build --workspace --release

    # ── 2. Build Web frontend ──
    echo "[2/8] Building Web frontend..."
    ( cd "${PROJECT_ROOT}/web" && npm run build )
fi

# ── 3. Assemble release directory ──
echo "[3/8] Assembling release directory..."
rm -rf "${RELEASE_DIR}"
mkdir -p "${RELEASE_DIR}"/{bin,web/dist,config,scripts,systemd,logs,run,data}

cp "${PROJECT_ROOT}/target/release/lightai-server" "${RELEASE_DIR}/bin/"
cp "${PROJECT_ROOT}/target/release/lightai-agent" "${RELEASE_DIR}/bin/"
cp -r "${PROJECT_ROOT}/web/dist/"* "${RELEASE_DIR}/web/dist/"
cp -r "${PROJECT_ROOT}/deploy/collectors" "${RELEASE_DIR}/"
cp "${PROJECT_ROOT}/deploy/server.example.toml" "${RELEASE_DIR}/config/"
cp "${PROJECT_ROOT}/deploy/agent.example.toml" "${RELEASE_DIR}/config/"
cp "${PROJECT_ROOT}/deploy/lightai-server.service" "${RELEASE_DIR}/systemd/"
cp "${PROJECT_ROOT}/deploy/lightai-agent.service" "${RELEASE_DIR}/systemd/"
cp "${PROJECT_ROOT}/INSTALL.md" "${RELEASE_DIR}/"
cp "${PROJECT_ROOT}/scripts/init-server.sh" "${RELEASE_DIR}/scripts/"
cp "${PROJECT_ROOT}/scripts/init-agent.sh" "${RELEASE_DIR}/scripts/"

chmod +x "${RELEASE_DIR}/bin/lightai-server"
chmod +x "${RELEASE_DIR}/bin/lightai-agent"
chmod +x "${RELEASE_DIR}/scripts/init-server.sh"
chmod +x "${RELEASE_DIR}/scripts/init-agent.sh"
chmod +x "${RELEASE_DIR}/collectors/gpu/nvidia-wsl/discover.sh"
chmod +x "${RELEASE_DIR}/collectors/gpu/nvidia-wsl/metrics.sh"
chmod +x "${RELEASE_DIR}/collectors/gpu/metax/discover.sh"
chmod +x "${RELEASE_DIR}/collectors/gpu/metax/metrics.sh"

# ── 4. Generate start/stop scripts ──
echo "[4/8] Generating start/stop scripts..."

cat > "${RELEASE_DIR}/scripts/start-server.sh" << 'SCRIPT'
#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p run logs data
if [ -f run/lightai-server.pid ]; then
    old_pid=$(cat run/lightai-server.pid)
    if kill -0 "$old_pid" 2>/dev/null; then
        echo "Server is already running (pid $old_pid)"
        exit 0
    fi
    rm -f run/lightai-server.pid
fi
CONFIG_FILE="${LIGHTAI_SERVER_CONFIG:-lightai-server.toml}"
if [ ! -f "$CONFIG_FILE" ]; then
    echo "Config file '$CONFIG_FILE' not found."
    echo "Copy config/server.example.toml to lightai-server.toml and edit it first."
    exit 1
fi
read_logging_value() {
    local key="$1" default_value="$2"
    awk -v key="$key" -v default_value="$default_value" '
        /^\[logging\][[:space:]]*$/ { in_logging=1; next }
        /^\[/ { in_logging=0 }
        in_logging && $0 ~ "^[[:space:]]*" key "[[:space:]]*=" {
            value=$0
            sub(/^[^=]*=[[:space:]]*/, "", value)
            sub(/[[:space:]]*#.*/, "", value)
            gsub(/^"|"$/, "", value)
            print value
            found=1
            exit
        }
        END { if (!found) print default_value }
    ' "$CONFIG_FILE"
}
LOG_DIR=$(read_logging_value dir logs)
LOG_FILE=$(read_logging_value file lightai-server.log)
nohup bin/lightai-server --config "$CONFIG_FILE" > logs/server-stdout.log 2> logs/server-stderr.log &
echo $! > run/lightai-server.pid
echo "Server started (pid $!)"
echo "Main log: ${LOG_DIR%/}/$LOG_FILE"
echo "Stdout/stderr fallback: logs/server-stdout.log, logs/server-stderr.log"
SCRIPT

cat > "${RELEASE_DIR}/scripts/start-agent.sh" << 'SCRIPT'
#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p run logs data
if [ -f run/lightai-agent.pid ]; then
    old_pid=$(cat run/lightai-agent.pid)
    if kill -0 "$old_pid" 2>/dev/null; then
        echo "Agent is already running (pid $old_pid)"
        exit 0
    fi
    rm -f run/lightai-agent.pid
fi
CONFIG_FILE="${LIGHTAI_AGENT_CONFIG:-lightai-agent.toml}"
if [ ! -f "$CONFIG_FILE" ]; then
    echo "Config file '$CONFIG_FILE' not found."
    echo "Copy config/agent.example.toml to lightai-agent.toml and edit it first."
    exit 1
fi
read_logging_value() {
    local key="$1" default_value="$2"
    awk -v key="$key" -v default_value="$default_value" '
        /^\[logging\][[:space:]]*$/ { in_logging=1; next }
        /^\[/ { in_logging=0 }
        in_logging && $0 ~ "^[[:space:]]*" key "[[:space:]]*=" {
            value=$0
            sub(/^[^=]*=[[:space:]]*/, "", value)
            sub(/[[:space:]]*#.*/, "", value)
            gsub(/^"|"$/, "", value)
            print value
            found=1
            exit
        }
        END { if (!found) print default_value }
    ' "$CONFIG_FILE"
}
LOG_DIR=$(read_logging_value dir logs)
LOG_FILE=$(read_logging_value file lightai-agent.log)
nohup bin/lightai-agent --config "$CONFIG_FILE" > logs/agent-stdout.log 2> logs/agent-stderr.log &
echo $! > run/lightai-agent.pid
echo "Agent started (pid $!)"
echo "Main log: ${LOG_DIR%/}/$LOG_FILE"
echo "Stdout/stderr fallback: logs/agent-stdout.log, logs/agent-stderr.log"
SCRIPT

cat > "${RELEASE_DIR}/scripts/stop.sh" << 'SCRIPT'
#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
stopped=0
for service in lightai-agent lightai-server; do
    pidfile="run/${service}.pid"
    if [ -f "$pidfile" ]; then
        pid=$(cat "$pidfile")
        if kill -0 "$pid" 2>/dev/null; then
            echo "Stopping $service (pid $pid)..."
            kill "$pid"
            for i in $(seq 1 20); do
                if ! kill -0 "$pid" 2>/dev/null; then echo "$service stopped."; break; fi
                sleep 0.5
            done
            if kill -0 "$pid" 2>/dev/null; then kill -9 "$pid" 2>/dev/null || true; fi
            stopped=1
        fi
        rm -f "$pidfile"
    fi
done
[ "$stopped" -eq 0 ] && echo "No running services found."
SCRIPT

chmod +x "${RELEASE_DIR}/scripts/start-server.sh"
chmod +x "${RELEASE_DIR}/scripts/start-agent.sh"
chmod +x "${RELEASE_DIR}/scripts/stop.sh"

# Default config template.
cat > "${RELEASE_DIR}/lightai-server.toml" << 'TOML'
[http]
enabled = true
listen_addr = "0.0.0.0:18080"
[web]
dist_dir = "web/dist"
[database]
url = "sqlite://./data/lightai.db"
[metrics]
retention_days = 7
[auth.password]
min_length = 12
complexity_required = false
expires_days = 0
force_change_after_reset = true
[auth.session]
ttl_secs = 43200
idle_timeout_secs = 7200
secure_cookie = false
[logging]
dir = "logs"
level = "info"
file = "lightai-server.log"
append = true
max_size_mb = 100
max_files = 20
retention_days = 14
TOML

# ── 5. LDD check ──
echo "[5/8] Checking dynamic library dependencies..."
{
    echo "=== lightai-server ==="
    ldd "${RELEASE_DIR}/bin/lightai-server" 2>&1 || true
    echo ""
    echo "=== lightai-agent ==="
    ldd "${RELEASE_DIR}/bin/lightai-agent" 2>&1 || true
} | tee "${RELEASE_DIR}/ldd-check.txt"

# ── 6. GLIBC check ──
echo "[6/8] Checking GLIBC symbols..."
{
    echo "=== lightai-server GLIBC symbols ==="
    strings "${RELEASE_DIR}/bin/lightai-server" | grep '^GLIBC_' | sort -u || echo "(none)"
    echo ""
    echo "=== lightai-agent GLIBC symbols ==="
    strings "${RELEASE_DIR}/bin/lightai-agent" | grep '^GLIBC_' | sort -u || echo "(none)"
} | tee "${RELEASE_DIR}/glibc-symbols.txt"

if [ "${SUFFIX}" = "glibc2.28" ]; then
    echo "  (glibc2.28 strict mode)"
    HIGHER_SYMS=$(strings "${RELEASE_DIR}/bin/lightai-server" "${RELEASE_DIR}/bin/lightai-agent" \
        | grep '^GLIBC_' | sort -u | grep -E 'GLIBC_2\.(29|[3-9][0-9]|[0-9]{3,})' || true)
    if [ -n "${HIGHER_SYMS}" ]; then
        echo "ERROR: binaries contain GLIBC symbols newer than 2.28:"; echo "${HIGHER_SYMS}"; exit 1
    fi
    if ldd "${RELEASE_DIR}/bin/lightai-server" 2>&1 | grep -qi 'libsqlite3'; then
        echo "ERROR: lightai-server depends on libsqlite3.so"; exit 1
    fi
    if ldd "${RELEASE_DIR}/bin/lightai-agent" 2>&1 | grep -qi 'libsqlite3'; then
        echo "ERROR: lightai-agent depends on libsqlite3.so"; exit 1
    fi
    echo "  GLIBC 2.28 check: PASSED"
    echo "  libsqlite3 check: PASSED"
fi

# ── 7. Generate manifest + state + archive + release-index ──
echo "[7/8] Generating release manifest and metadata..."

GIT_COMMIT="$(git rev-parse HEAD 2>/dev/null || echo 'unknown')"
GIT_BRANCH="$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo 'unknown')"
BUILD_TIME="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

MANIFEST="${RELEASE_DIR}/release-manifest.json"

echo '{}' > "${RELEASE_DIR}/.managed_files_tmp.json"
while IFS= read -r -d '' file; do
    rel="${file#${RELEASE_DIR}/}"
    case "${rel}" in
        logs/*|run/*|data/*|release-manifest.json|ldd-check.txt|glibc-symbols.txt) continue ;;
    esac
    sha=$(sha256sum "${file}" | awk '{print $1}')
    jq -c ". + {\"${rel}\": \"${sha}\"}" "${RELEASE_DIR}/.managed_files_tmp.json" > "${RELEASE_DIR}/.managed_files_tmp2.json"
    mv "${RELEASE_DIR}/.managed_files_tmp2.json" "${RELEASE_DIR}/.managed_files_tmp.json"
done < <(find "${RELEASE_DIR}" -type f -print0 2>/dev/null)
MANAGED_FILES=$(cat "${RELEASE_DIR}/.managed_files_tmp.json")
rm -f "${RELEASE_DIR}/.managed_files_tmp.json" "${RELEASE_DIR}/.managed_files_tmp2.json"

DIRS=$(cd "${RELEASE_DIR}" && find . -type d ! -path './logs/*' ! -path './run/*' ! -path './data/*' \
    | sort | sed 's|^\./||' | grep -v '^\.' | grep -v '^$' || true)
DIRS_JSON=$(echo "${DIRS}" | jq -R -s -c 'split("\n") | map(select(length > 0))')

jq -n -c \
    --arg version "${VERSION}" \
    --arg type "full" \
    --arg commit "${GIT_COMMIT}" \
    --arg branch "${GIT_BRANCH}" \
    --arg build_time "${BUILD_TIME}" \
    --arg package "${RELEASE_NAME}.tar.gz" \
    --arg suffix "${SUFFIX}" \
    --argjson files "${MANAGED_FILES}" \
    --argjson dirs "${DIRS_JSON}" \
    '{
        release_version: $version,
        release_type: $type,
        git_commit: $commit,
        git_branch: $branch,
        build_time: $build_time,
        package_name: $package,
        suffix: $suffix,
        managed_files: $files,
        directories: $dirs
    }' > "${MANIFEST}"

echo "  manifest: ${MANIFEST} ($(jq '.managed_files | length' "${MANIFEST}") managed files)"

# .release-state.json
jq -n -c \
    --arg version "${VERSION}" \
    --arg from "full" \
    --arg at "${BUILD_TIME}" \
    --arg commit "${GIT_COMMIT}" \
    --arg base "${VERSION}" \
    '{
        current_version: $version,
        installed_from: $from,
        installed_at: $at,
        git_commit: $commit,
        base_release: $base,
        applied_updates: []
    }' > "${RELEASE_DIR}/.release-state.json"

# .release-state (text file, no jq needed for apply-patch.sh)
cat > "${RELEASE_DIR}/.release-state" << STATEEOF
current_version=${VERSION}
base_release=${VERSION}
installed_from=full
installed_at=${BUILD_TIME}
STATEEOF

# Archive manifest.
mkdir -p "${MANIFEST_ARCHIVE_DIR}"
cp "${MANIFEST}" "${MANIFEST_ARCHIVE_DIR}/release-manifest.json"
echo "  archived: ${MANIFEST_ARCHIVE_DIR}/release-manifest.json"

# Update release-index.json.
INDEX_FILE="${PROJECT_ROOT}/release-index.json"
MANIFEST_SHA=$(sha256sum "${MANIFEST}" | awk '{print $1}')
NEW_ENTRY=$(jq -n -c \
    --arg version "${VERSION}" \
    --arg type "full" \
    --arg base_release "${VERSION}" \
    --arg commit "${GIT_COMMIT}" \
    --arg branch "${GIT_BRANCH}" \
    --arg package "release/${RELEASE_NAME}.tar.gz" \
    --arg manifest_path "${MANIFEST_ARCHIVE_DIR}/release-manifest.json" \
    --arg manifest_sha "${MANIFEST_SHA}" \
    --arg created_at "${BUILD_TIME}" \
    '{
        version: $version,
        type: $type,
        base_release: $base_release,
        git_commit: $commit,
        git_branch: $branch,
        package_path: $package,
        manifest_path: $manifest_path,
        manifest_sha256: $manifest_sha,
        created_at: $created_at
    }')

if [ -f "${INDEX_FILE}" ]; then
    # Remove existing entry for this version if present, then add/update.
    EXISTING_VERSIONS=$(jq -c '.versions' "${INDEX_FILE}")
    FILTERED=$(echo "${EXISTING_VERSIONS}" | jq -c --arg v "${VERSION}" '[.[] | select(.version != $v)]')
    UPDATED_VERSIONS=$(echo "${FILTERED}" | jq -c ". + [${NEW_ENTRY}]")
    LATEST="${VERSION}"
    # Sort versions by semver and pick latest.
    LATEST=$(echo "${UPDATED_VERSIONS}" | jq -r '[.[].version] | sort | last // "'"${VERSION}"'"')
    jq -n -c --arg latest "${LATEST}" --argjson versions "${UPDATED_VERSIONS}" \
        '{latest_version: $latest, versions: $versions}' > "${INDEX_FILE}.tmp"
    mv "${INDEX_FILE}.tmp" "${INDEX_FILE}"
else
    jq -n -c --arg latest "${VERSION}" --argjson versions "[${NEW_ENTRY}]" \
        '{latest_version: $latest, versions: $versions}' > "${INDEX_FILE}"
fi
echo "  release-index: ${INDEX_FILE} (latest=${VERSION})"

# ── 8. Package tar.gz ──
echo "[8/8] Creating tar.gz..."
cd release
tar czf "${RELEASE_NAME}.tar.gz" "${RELEASE_NAME}"
cd ..

# Optionally write VERSION.
if [ "${ARG_WRITE_VERSION}" = "true" ]; then
    echo "${VERSION}" > "${VERSION_FILE}"
    echo "  VERSION written: ${VERSION}"
fi

echo ""
echo "=== Docker 构建的 Linux 二进制发布包 ==="
echo "  release/${RELEASE_NAME}.tar.gz"
echo "  (${SUFFIX}, SQLite bundled, Web self-hosted)"
echo ""
echo "To install:"
echo "  tar xzf release/${RELEASE_NAME}.tar.gz"
echo "  cd ${RELEASE_NAME}"
echo "  cat INSTALL.md"
