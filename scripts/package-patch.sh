#!/usr/bin/env bash
set -euo pipefail

# ── package-patch.sh ──
# Cumulative update package generator.
#
# Compares the managed files of a base full release against a target version
# (built from the current codebase).  When intermediate version manifests are
# available in release-manifests/, this script walks them to compute the full
# change closure; otherwise it falls back to shipping all target managed files.
#
# Usage:
#   bash scripts/package-patch.sh --from-release <DIR> --version v1.0.2
#   bash scripts/package-patch.sh --from-release <DIR> --bump patch [--write-version]
#   bash scripts/package-patch.sh --from-release <DIR> --bump minor --dry-run
#
# Options:
#   --from-release DIR     Path to the base full release directory
#   --from-manifest JSON   Path to base release-manifest.json (alternative)
#   --version VERSION      Target version
#   --bump LEVEL           Derive target version from VERSION file
#   --suffix SUFFIX        Default "native"
#   --output DIR           Output directory (default: release/)
#   --dry-run              Print plan only
#   --write-version        Update VERSION on success
#   --force                Allow overwriting existing update package

# ═══════════════════════════════════════════════════════════════════════
# Version management (same as package-release.sh)
# ═══════════════════════════════════════════════════════════════════════

read_version_file() {
    local f="${1:-VERSION}"
    if [ -f "$f" ]; then head -1 "$f" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//'; else echo ""; fi
}

parse_semver() {
    local ver="${1#v}"; local major minor patch
    major="${ver%%.*}"; local rest="${ver#*.}"; minor="${rest%%.*}"; patch="${rest#*.}"; patch="${patch%%-*}"
    echo "${major:-0} ${minor:-0} ${patch:-0}"
}

bump_version() {
    local current="$1" level="$2"
    local major minor patch
    read -r major minor patch <<< "$(parse_semver "$current")"
    case "$level" in
        major) major=$((major + 1)); minor=0; patch=0 ;;
        minor) minor=$((minor + 1)); patch=0 ;;
        patch) patch=$((patch + 1)) ;;
        *) echo "ERROR: unknown bump level '$level'" >&2; exit 1 ;;
    esac
    echo "v${major}.${minor}.${patch}"
}

version_lt() {
    local a1 a2 a3 b1 b2 b3
    read -r a1 a2 a3 <<< "$(parse_semver "$1")"
    read -r b1 b2 b3 <<< "$(parse_semver "$2")"
    [ "$a1" -lt "$b1" ] && return 0; [ "$a1" -gt "$b1" ] && return 1
    [ "$a2" -lt "$b2" ] && return 0; [ "$a2" -gt "$b2" ] && return 1
    [ "$a3" -lt "$b3" ] && return 0; return 1
}

version_le() { version_lt "$1" "$2" && return 0; [ "$1" = "$2" ] && return 0; return 1; }

is_valid_semver() { [[ "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; }

# ═══════════════════════════════════════════════════════════════════════
# Argument parsing
# ═══════════════════════════════════════════════════════════════════════

PROJECT_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "${PROJECT_ROOT}"

FROM_RELEASE=""
FROM_MANIFEST=""
ARG_VERSION=""
ARG_BUMP=""
ARG_SUFFIX="native"
OUTPUT_DIR="${PROJECT_ROOT}/release"
ARG_DRY_RUN="false"
ARG_WRITE_VERSION="false"
ARG_FORCE="false"
ARG_SKIP_BUILD="false"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --from-release) FROM_RELEASE="$2"; shift 2 ;;
        --from-manifest) FROM_MANIFEST="$2"; shift 2 ;;
        --version) ARG_VERSION="$2"; shift 2 ;;
        --bump) ARG_BUMP="$2"; shift 2 ;;
        --suffix) ARG_SUFFIX="$2"; shift 2 ;;
        --output) OUTPUT_DIR="$2"; shift 2 ;;
        --dry-run) ARG_DRY_RUN="true"; shift ;;
        --write-version) ARG_WRITE_VERSION="true"; shift ;;
        --force) ARG_FORCE="true"; shift ;;
        --skip-build) ARG_SKIP_BUILD="true"; shift ;;
        --help|-h)
            echo "Usage: $0 --from-release DIR [--version V | --bump L] [--suffix S] [--dry-run] [--write-version] [--force]"
            exit 0 ;;
        *) echo "ERROR: unknown option: $1" >&2; exit 1 ;;
    esac
done

# Resolve baseline manifest.
if [ -n "${FROM_MANIFEST}" ]; then
    BASELINE_MANIFEST="${FROM_MANIFEST}"
else
    if [ -z "${FROM_RELEASE}" ]; then
        echo "ERROR: --from-release or --from-manifest is required" >&2; exit 1
    fi
    BASELINE_MANIFEST="${FROM_RELEASE}/release-manifest.json"
fi

if [ ! -f "${BASELINE_MANIFEST}" ]; then
    echo "ERROR: baseline manifest not found: ${BASELINE_MANIFEST}" >&2; exit 1
fi

BASE_VERSION=$(jq -r '.release_version' "${BASELINE_MANIFEST}")
BASE_TYPE=$(jq -r '.release_type' "${BASELINE_MANIFEST}")
BASE_COMMIT=$(jq -r '.git_commit' "${BASELINE_MANIFEST}")

if [ "${BASE_TYPE}" != "full" ]; then
    echo "ERROR: baseline must be a full release (got '${BASE_TYPE}')" >&2; exit 1
fi

# Derive target version.
VERSION_FILE="${PROJECT_ROOT}/VERSION"
FILE_VERSION=$(read_version_file "${VERSION_FILE}")

if [ -n "${ARG_VERSION}" ]; then
    TARGET_VERSION="${ARG_VERSION}"
elif [ -n "${ARG_BUMP}" ]; then
    BASE_VER="${FILE_VERSION:-${BASE_VERSION}}"
    TARGET_VERSION=$(bump_version "${BASE_VER}" "${ARG_BUMP}")
    echo "  bump ${ARG_BUMP}: ${BASE_VER} → ${TARGET_VERSION}"
else
    # Default: bump patch from VERSION file or base version.
    BASE_VER="${FILE_VERSION:-${BASE_VERSION}}"
    TARGET_VERSION=$(bump_version "${BASE_VER}" "patch")
    echo "  auto bump patch: ${BASE_VER} → ${TARGET_VERSION}"
fi

if ! is_valid_semver "${TARGET_VERSION}"; then
    echo "ERROR: invalid target version '${TARGET_VERSION}'" >&2; exit 1
fi

if version_le "${TARGET_VERSION}" "${BASE_VERSION}"; then
    echo "ERROR: target version ${TARGET_VERSION} must be greater than base version ${BASE_VERSION}" >&2
    exit 1
fi

echo "=== Cumulative update package ==="
echo "  base:    ${BASE_VERSION}"
echo "  target:  ${TARGET_VERSION}"
echo "  suffix:  ${ARG_SUFFIX}"
echo ""

# Check for existing.
UPDATE_NAME="lightai-platform-update-${BASE_VERSION}-to-${TARGET_VERSION}"
UPDATE_DIR="${OUTPUT_DIR}/${UPDATE_NAME}"
if [ -d "${UPDATE_DIR}" ] || [ -f "${OUTPUT_DIR}/${UPDATE_NAME}.tar.gz" ]; then
    if [ "${ARG_FORCE}" != "true" ]; then
        echo "ERROR: update package ${UPDATE_NAME} already exists. Use --force to overwrite." >&2
        exit 1
    fi
    echo "  overwriting existing update (--force)"
fi

if [ "${ARG_DRY_RUN}" = "true" ]; then
    echo "[DRY RUN] Would build cumulative update ${BASE_VERSION} → ${TARGET_VERSION}"
    echo "[DRY RUN] Would create: ${OUTPUT_DIR}/${UPDATE_NAME}.tar.gz"
    echo "[DRY RUN] base release: ${BASE_VERSION}"
    echo "[DRY RUN] target version: ${TARGET_VERSION}"
    if [ "${ARG_WRITE_VERSION}" = "true" ]; then
        echo "[DRY RUN] Would write: VERSION ← ${TARGET_VERSION}"
    fi
    echo "[DRY RUN] Done. No files changed."
    exit 0
fi

# ═══════════════════════════════════════════════════════════════════════
# Build the target version
# ═══════════════════════════════════════════════════════════════════════

echo "[1/5] Building target version ${TARGET_VERSION}..."
RELEASE_ARGS=(--version "${TARGET_VERSION}" --suffix "${ARG_SUFFIX}" --force)
if [ "${ARG_SKIP_BUILD}" = "true" ]; then
    RELEASE_ARGS+=(--skip-build)
fi
bash scripts/package-release.sh "${RELEASE_ARGS[@]}"

TARGET_RELEASE_NAME="lightai-platform-${TARGET_VERSION}-linux-x86_64-${ARG_SUFFIX}"
TARGET_RELEASE_DIR="${PROJECT_ROOT}/release/${TARGET_RELEASE_NAME}"
TARGET_MANIFEST="${TARGET_RELEASE_DIR}/release-manifest.json"

if [ ! -f "${TARGET_MANIFEST}" ]; then
    echo "ERROR: target release manifest not found after build: ${TARGET_MANIFEST}" >&2; exit 1
fi

# ═══════════════════════════════════════════════════════════════════════
# Compute change closure
# ═══════════════════════════════════════════════════════════════════════

echo "[2/5] Computing change closure..."

PAYLOAD_MODE="change_closure"
INCLUDED_VERSIONS="[]"
FALLBACK_REASON=""
UPDATE_SCOPE_FILES="{}"
REMOVED_FILES="[]"
CHANGED_CONFIG_TEMPLATES="[]"
CONFIG_REQUIRES_MANUAL_MERGE="false"

# Find intermediate manifests from release-manifests/.
INTERMEDIATE_VERSIONS=""
INDEX_FILE="${PROJECT_ROOT}/release-index.json"

if [ -f "${INDEX_FILE}" ]; then
    # Get all full-release versions between BASE and TARGET (inclusive of BASE, exclusive of TARGET).
    ALL_VERSIONS=$(jq -r '.versions[] | select(.type == "full") | .version' "${INDEX_FILE}" | sort -V)
    BETWEEN=""
    for v in ${ALL_VERSIONS}; do
        if [ "$v" = "${BASE_VERSION}" ] || (version_lt "${BASE_VERSION}" "$v" && version_lt "$v" "${TARGET_VERSION}"); then
            BETWEEN="${BETWEEN} ${v}"
        fi
    done
    BETWEEN="${BETWEEN} ${TARGET_VERSION}"
    INTERMEDIATE_VERSIONS=$(echo "${BETWEEN}" | tr ' ' '\n' | sort -Vu | tr '\n' ' ')
fi

# Check if we have all intermediate manifests.
HAVE_FULL_CHAIN="true"
PREV_VERSION="${BASE_VERSION}"
PREV_MANIFEST="${BASELINE_MANIFEST}"

for v in ${INTERMEDIATE_VERSIONS}; do
    if [ "$v" = "${BASE_VERSION}" ]; then continue; fi
    if [ "$v" = "${TARGET_VERSION}" ]; then continue; fi
    M="release-manifests/${v}/release-manifest.json"
    if [ ! -f "${M}" ]; then
        HAVE_FULL_CHAIN="false"
        FALLBACK_REASON="missing intermediate manifest for ${v}"
        break
    fi
done

if [ "${HAVE_FULL_CHAIN}" = "true" ] && [ -n "$(echo "${INTERMEDIATE_VERSIONS}" | tr -d ' ')" ]; then
    echo "  mode: change_closure (walking intermediate manifests)"

    # Walk the chain: for each pair (prev, curr), compute diffs.
    declare -a CHAIN_VERSIONS=()
    for v in ${INTERMEDIATE_VERSIONS}; do
        [ "$v" = "${BASE_VERSION}" ] && continue
        CHAIN_VERSIONS+=("$v")
    done

    # For each step, compare manifests.
    for target_v in "${CHAIN_VERSIONS[@]}"; do
        if version_le "$target_v" "${TARGET_VERSION}"; then
            true  # process below
        fi
    done

    # Walk through each intermediate version to compute union of changes.
    CURR_MANIFEST="${BASELINE_MANIFEST}"
    CURR_VERSION="${BASE_VERSION}"
    ALL_CHANGED="[]"
    ALL_REMOVED="[]"

    for v in ${INTERMEDIATE_VERSIONS}; do
        if [ "$v" = "${BASE_VERSION}" ]; then continue; fi
        if version_lt "${TARGET_VERSION}" "$v"; then break; fi

        if [ "$v" = "${TARGET_VERSION}" ]; then
            NEXT_MANIFEST="${TARGET_MANIFEST}"
        else
            NEXT_MANIFEST="release-manifests/${v}/release-manifest.json"
        fi

        if [ ! -f "${NEXT_MANIFEST}" ]; then continue; fi

        NEXT_FILES=$(jq -r '.managed_files | keys[]' "${NEXT_MANIFEST}" 2>/dev/null || echo "")
        CURR_FILES=$(jq -r '.managed_files | keys[]' "${CURR_MANIFEST}" 2>/dev/null || echo "")

        # Changed files in this step.
        for rel in ${NEXT_FILES}; do
            next_sha=$(jq -r ".managed_files[\"${rel}\"]" "${NEXT_MANIFEST}")
            curr_sha=$(jq -r ".managed_files[\"${rel}\"] // empty" "${CURR_MANIFEST}")
            if [ -z "${curr_sha}" ] || [ "${next_sha}" != "${curr_sha}" ]; then
                # Check if already in all_changed.
                already=$(echo "${ALL_CHANGED}" | jq -r --arg f "$rel" 'index($f) // empty')
                if [ -z "${already}" ]; then
                    ALL_CHANGED=$(echo "${ALL_CHANGED}" | jq -c ". + [\"${rel}\"]")
                fi
            fi
        done

        # Removed files in this step.
        for rel in ${CURR_FILES}; do
            next_sha=$(jq -r ".managed_files[\"${rel}\"] // empty" "${NEXT_MANIFEST}")
            if [ -z "${next_sha}" ]; then
                already=$(echo "${ALL_REMOVED}" | jq -r --arg f "$rel" 'index($f) // empty')
                if [ -z "${already}" ]; then
                    ALL_REMOVED=$(echo "${ALL_REMOVED}" | jq -c ". + [\"${rel}\"]")
                fi
            fi
        done

        INCLUDED_VERSIONS=$(echo "${INCLUDED_VERSIONS}" | jq -c ". + [\"${v}\"]")
        CURR_MANIFEST="${NEXT_MANIFEST}"
        CURR_VERSION="$v"
    done

    # The final update scope: all files in ALL_CHANGED that still exist in target,
    # plus target's version of those files.
    # Use process substitution (not a pipe) so UPDATE_SCOPE_FILES mutations
    # survive the loop — a pipe would fork a subshell and discard changes.
    UPDATE_SCOPE_FILES="{}"
    while IFS= read -r rel; do
        target_sha=$(jq -r ".managed_files[\"${rel}\"] // empty" "${TARGET_MANIFEST}")
        if [ -n "${target_sha}" ]; then
            UPDATE_SCOPE_FILES=$(echo "${UPDATE_SCOPE_FILES}" | jq -c ". + {\"${rel}\": \"${target_sha}\"}")
        fi
    done < <(echo "${ALL_CHANGED}" | jq -r '.[]')

    REMOVED_FILES="${ALL_REMOVED}"

else
    # Fallback: ship all target managed files.
    echo "  mode: target_managed_files (${FALLBACK_REASON:-no intermediate manifests})"
    PAYLOAD_MODE="target_managed_files"
    UPDATE_SCOPE_FILES=$(jq -c '.managed_files' "${TARGET_MANIFEST}")
    REMOVED_FILES=$(jq -c -n '[]')
    INCLUDED_VERSIONS=$(jq -c -n '["'"${TARGET_VERSION}"'"]')
fi

CHANGED_COUNT=$(echo "${UPDATE_SCOPE_FILES}" | jq 'length')
REMOVED_COUNT=$(echo "${REMOVED_FILES}" | jq 'length')

# Detect config template changes.
CONFIG_CHANGED=$(echo "${UPDATE_SCOPE_FILES}" | jq -r 'keys[]' | grep '^config/' || true)
if [ -n "${CONFIG_CHANGED}" ]; then
    CONFIG_REQUIRES_MANUAL_MERGE="true"
    while IFS= read -r rel; do
        CHANGED_CONFIG_TEMPLATES=$(echo "${CHANGED_CONFIG_TEMPLATES}" | jq -c ". + [\"${rel}\"]")
    done <<< "${CONFIG_CHANGED}"
fi

echo "  changed files:  ${CHANGED_COUNT}"
echo "  removed files:  ${REMOVED_COUNT}"
echo "  included versions: $(echo "${INCLUDED_VERSIONS}" | jq -c '.')"
echo "  payload mode: ${PAYLOAD_MODE}"
echo ""

# ═══════════════════════════════════════════════════════════════════════
# Assemble update package
# ═══════════════════════════════════════════════════════════════════════

echo "[3/5] Assembling update package..."

rm -rf "${UPDATE_DIR}"
mkdir -p "${UPDATE_DIR}"/{files,rollback-info}

# Copy changed files from target release.
if [ "${CHANGED_COUNT}" -gt 0 ]; then
    echo "${UPDATE_SCOPE_FILES}" | jq -r 'keys[]' | while IFS= read -r rel; do
        src="${TARGET_RELEASE_DIR}/${rel}"
        dest="${UPDATE_DIR}/files/${rel}"
        if [ -f "${src}" ]; then
            mkdir -p "$(dirname "${dest}")"
            cp "${src}" "${dest}"
        fi
    done
fi

# Copy removed file list for apply-patch reference.
echo "${REMOVED_FILES}" | jq -c '.' > "${UPDATE_DIR}/rollback-info/removed-files.json"

# Compute checksums for update package contents.
UPDATE_CHECKSUMS="{}"
while IFS= read -r -d '' f; do
    rel="${f#${UPDATE_DIR}/}"
    sha=$(sha256sum "$f" | awk '{print $1}')
    UPDATE_CHECKSUMS=$(echo "${UPDATE_CHECKSUMS}" | jq -c ". + {\"${rel}\": \"${sha}\"}")
done < <(find "${UPDATE_DIR}" -type f -not -name 'patch-manifest.json' -not -name 'target-manifest.json' -print0 2>/dev/null)

# ═══════════════════════════════════════════════════════════════════════
# Generate manifests
# ═══════════════════════════════════════════════════════════════════════

echo "[4/5] Generating update manifests..."

GIT_COMMIT="$(git rev-parse HEAD 2>/dev/null || echo 'unknown')"
GIT_BRANCH="$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo 'unknown')"
BUILD_TIME="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

# patch-manifest.json
jq -n -c \
    --arg release_type "update" \
    --arg base_version "${BASE_VERSION}" \
    --arg target_version "${TARGET_VERSION}" \
    --arg base_git_commit "${BASE_COMMIT}" \
    --arg target_git_commit "${GIT_COMMIT}" \
    --arg target_git_branch "${GIT_BRANCH}" \
    --arg created_at "${BUILD_TIME}" \
    --arg requires_full_release "lightai-platform-${BASE_VERSION}-linux-x86_64-${ARG_SUFFIX}" \
    --arg payload_mode "${PAYLOAD_MODE}" \
    --argjson included_versions "${INCLUDED_VERSIONS}" \
    --argjson update_scope_files "${UPDATE_SCOPE_FILES}" \
    --argjson removed_files "${REMOVED_FILES}" \
    --argjson changed_config_templates "${CHANGED_CONFIG_TEMPLATES}" \
    --argjson config_requires_manual_merge "${CONFIG_REQUIRES_MANUAL_MERGE}" \
    --arg fallback_reason "${FALLBACK_REASON}" \
    --argjson changed_images "[]" \
    --argjson changed_compose_files "[]" \
    --argjson checksums "${UPDATE_CHECKSUMS}" \
    '{
        release_type: $release_type,
        base_version: $base_version,
        target_version: $target_version,
        base_git_commit: $base_git_commit,
        target_git_commit: $target_git_commit,
        target_git_branch: $target_git_branch,
        created_at: $created_at,
        requires_full_release: $requires_full_release,
        payload_mode: $payload_mode,
        included_versions: $included_versions,
        update_scope_files: $update_scope_files,
        removed_files: $removed_files,
        changed_config_templates: $changed_config_templates,
        config_requires_manual_merge: $config_requires_manual_merge,
        fallback_reason: $fallback_reason,
        changed_images: $changed_images,
        changed_compose_files: $changed_compose_files,
        _note_changed_images: "当前版本为 Linux 二进制发布包，不打包 Docker 镜像。",
        checksums: $checksums
    }' > "${UPDATE_DIR}/patch-manifest.json"

# target-manifest.json — complete managed-files snapshot of the target version.
# We strip the original release_type to avoid confusion: this manifest is a
# snapshot included inside an update package, not a standalone full release.
jq -c 'del(.release_type) | del(.package_name) | del(.suffix) | . + {
    _manifest_type: "target_snapshot",
    _generated_by: "package-patch.sh",
    _target_version: $target_version
}' --arg target_version "${TARGET_VERSION}" "${TARGET_MANIFEST}" > "${UPDATE_DIR}/target-manifest.json"

# Archive target manifest.
MANIFEST_ARCHIVE_DIR="release-manifests/${TARGET_VERSION}"
mkdir -p "${MANIFEST_ARCHIVE_DIR}"
cp "${TARGET_MANIFEST}" "${MANIFEST_ARCHIVE_DIR}/release-manifest.json"
echo "  archived: ${MANIFEST_ARCHIVE_DIR}/release-manifest.json"

# Update release-index.json.
INDEX_FILE="${PROJECT_ROOT}/release-index.json"
MANIFEST_SHA=$(sha256sum "${TARGET_MANIFEST}" | awk '{print $1}')
UPDATE_ENTRY=$(jq -n -c \
    --arg version "${TARGET_VERSION}" \
    --arg type "full" \
    --arg base_release "${TARGET_VERSION}" \
    --arg commit "${GIT_COMMIT}" \
    --arg branch "${GIT_BRANCH}" \
    --arg package "release/${TARGET_RELEASE_NAME}.tar.gz" \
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

PATCH_ENTRY=$(jq -n -c \
    --arg version "${TARGET_VERSION}" \
    --arg type "update" \
    --arg base_release "${BASE_VERSION}" \
    --arg commit "${GIT_COMMIT}" \
    --arg branch "${GIT_BRANCH}" \
    --arg package "${OUTPUT_DIR}/${UPDATE_NAME}.tar.gz" \
    --arg manifest_path "${MANIFEST_ARCHIVE_DIR}/release-manifest.json" \
    --arg manifest_sha "${MANIFEST_SHA}" \
    --arg created_at "${BUILD_TIME}" \
    --arg payload_mode "${PAYLOAD_MODE}" \
    '{
        version: $version,
        type: $type,
        base_release: $base_release,
        git_commit: $commit,
        git_branch: $branch,
        package_path: $package,
        manifest_path: $manifest_path,
        manifest_sha256: $manifest_sha,
        payload_mode: $payload_mode,
        created_at: $created_at
    }')

if [ -f "${INDEX_FILE}" ]; then
    EXISTING=$(jq -c '.versions' "${INDEX_FILE}")
    FILTERED=$(echo "${EXISTING}" | jq -c --arg v "${TARGET_VERSION}" '[.[] | select(.version != $v)]')
    UPDATED=$(echo "${FILTERED}" | jq -c ". + [${UPDATE_ENTRY}, ${PATCH_ENTRY}]")
    jq -n -c --arg latest "${TARGET_VERSION}" --argjson versions "${UPDATED}" \
        '{latest_version: $latest, versions: $versions}' > "${INDEX_FILE}.tmp"
    mv "${INDEX_FILE}.tmp" "${INDEX_FILE}"
else
    jq -n -c --arg latest "${TARGET_VERSION}" --argjson versions "[${UPDATE_ENTRY}, ${PATCH_ENTRY}]" \
        '{latest_version: $latest, versions: $versions}' > "${INDEX_FILE}"
fi
echo "  release-index updated (latest=${TARGET_VERSION})"

# =====================================================================
# Generate apply-time metadata files (no jq required on target)
# =====================================================================

# patch-meta.env -- shell-sourcable variables for apply-patch.sh
cat > "${UPDATE_DIR}/patch-meta.env" << METADONE
BASE_VERSION='${BASE_VERSION}'
TARGET_VERSION='${TARGET_VERSION}'
BASE_COMMIT='${BASE_COMMIT}'
PAYLOAD_MODE='${PAYLOAD_MODE}'
CONFIG_REQUIRES_MANUAL_MERGE='${CONFIG_REQUIRES_MANUAL_MERGE}'
CREATED_AT='${BUILD_TIME}'
REQUIRES_FULL_RELEASE='lightai-platform-${BASE_VERSION}-linux-x86_64-${ARG_SUFFIX}'
METADONE

# patch-files.tsv -- TAB-separated: REL_PATH SHA256
echo "${UPDATE_SCOPE_FILES}" | jq -r 'to_entries[] | "\(.key)\t\(.value)"' > "${UPDATE_DIR}/patch-files.tsv"

# removed-files.txt -- one path per line
echo "${REMOVED_FILES}" | jq -r '.[]' > "${UPDATE_DIR}/removed-files.txt"

# config-templates.txt if there are config template changes
jq -r '.[]' <<< "${CHANGED_CONFIG_TEMPLATES}" > "${UPDATE_DIR}/config-templates.txt" 2>/dev/null || true

echo "  apply-time metadata files generated"

# =====================================================================
# Generate apply-patch.sh (no jq dependency)
# =====================================================================

cat > "${UPDATE_DIR}/apply-patch.sh" << 'APPLYSCRIPT'
#!/usr/bin/env bash
set -euo pipefail

# ── apply-patch.sh ──
# Applies a cumulative update package to a LightAI Platform installation.
# Requires: bash, cp, mv, rm, mkdir, find, sed, date, sha256sum.
# Does NOT require jq — all metadata is pre-rendered as simple text files.
#
# Usage: bash apply-patch.sh [INSTALL_DIR]

INSTALL_DIR="${1:-$(pwd)}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PATCH_DIR="${SCRIPT_DIR}"

echo "=== LightAI Platform Cumulative Update Installer ==="
echo "  install dir: ${INSTALL_DIR}"
echo "  update dir:  ${PATCH_DIR}"

# ── Load patch metadata (simple key=value, no jq needed) ──
META="${PATCH_DIR}/patch-meta.env"
TARGET_MANIFEST="${PATCH_DIR}/target-manifest.json"
if [ ! -f "${META}" ]; then
    echo "ERROR: patch-meta.env not found in ${PATCH_DIR}" >&2; exit 1
fi
# shellcheck disable=SC1090
source "${META}"

echo "  target: ${TARGET_VERSION}"
echo "  base:   ${BASE_VERSION}"

# ── Helper: extract a string value from a flat JSON object (no jq) ──
_json_get() {
    sed -n 's/.*"'"${1}"'":"\([^"]*\)".*/\1/p' "${2}" | head -1
}

# ── 1. Version check ──
STATE_FILE="${INSTALL_DIR}/.release-state.json"
STATE_TXT="${INSTALL_DIR}/.release-state"

if [ -f "${STATE_TXT}" ]; then
    # shellcheck disable=SC1090
    source "${STATE_TXT}"
    CURRENT_VERSION="${current_version:-}"
    CURRENT_BASE="${base_release:-${CURRENT_VERSION}}"
elif [ -f "${STATE_FILE}" ]; then
    CURRENT_VERSION=$(_json_get "current_version" "${STATE_FILE}")
    CURRENT_BASE=$(_json_get "base_release" "${STATE_FILE}")
    CURRENT_BASE="${CURRENT_BASE:-${CURRENT_VERSION}}"
else
    echo "WARNING: no .release-state found in ${INSTALL_DIR}"
    echo "  Cannot verify version compatibility. The update will proceed but"
    echo "  you should reinstall from the full release if problems occur."
    read -r -p "Continue anyway? [y/N] " yn
    if [ "${yn}" != "y" ] && [ "${yn}" != "Y" ]; then echo "Aborted."; exit 1; fi
fi

if [ -n "${CURRENT_VERSION:-}" ] && [ -n "${CURRENT_BASE:-}" ]; then
    if [ "${CURRENT_BASE}" != "${BASE_VERSION}" ]; then
        echo "ERROR: base release mismatch" >&2
        echo "  installed base_release: ${CURRENT_BASE}" >&2
        echo "  update requires:        ${BASE_VERSION}" >&2
        exit 1
    fi

    _parse() { local v="${1#v}"; echo "${v%%.*} $(echo "${v#*.}" | cut -d. -f1) $(echo "${v}" | awk -F. '{print $3}' | sed 's/-.*//')"; }
    _lt() {
        local a1 a2 a3 b1 b2 b3
        read -r a1 a2 a3 <<< "$(_parse "$1")"
        read -r b1 b2 b3 <<< "$(_parse "$2")"
        [ "$a1" -lt "$b1" ] && return 0; [ "$a1" -gt "$b1" ] && return 1
        [ "$a2" -lt "$b2" ] && return 0; [ "$a2" -gt "$b2" ] && return 1
        [ "$a3" -lt "$b3" ] && return 0; return 1
    }

    if ! _lt "${CURRENT_VERSION}" "${TARGET_VERSION}"; then
        if [ "${CURRENT_VERSION}" = "${TARGET_VERSION}" ]; then
            echo "Already at ${TARGET_VERSION}. Nothing to do."
            exit 0
        fi
        echo "ERROR: current version ${CURRENT_VERSION} is not less than target ${TARGET_VERSION}" >&2
        echo "  Downgrades are not supported by this update." >&2
        exit 1
    fi
    echo "  version check: ${CURRENT_VERSION} < ${TARGET_VERSION} (base=${CURRENT_BASE}) OK"
fi

# ── 2. Verify checksums ──
echo ""
echo "[2/8] Verifying update integrity..."
CHECKSUMS="${PATCH_DIR}/checksums.txt"
if [ -f "${CHECKSUMS}" ]; then
    FAIL=0
    while read -r rel expected || [ -n "${rel}" ]; do
        [ -z "${rel}" ] && continue
        f="${PATCH_DIR}/${rel}"
        if [ -f "${f}" ]; then
            actual=$(sha256sum "${f}" | awk '{print $1}')
            if [ "${actual}" != "${expected}" ]; then
                echo "CHECKSUM FAILED: ${rel}" >&2
                FAIL=1
            fi
        fi
    done < "${CHECKSUMS}"
    if [ "${FAIL}" -ne 0 ]; then exit 1; fi
fi
echo "  checksums: OK"

# ── 3. Backup ──
echo ""
echo "[3/8] Backing up current state..."
BACKUP_DIR="${INSTALL_DIR}/.patch-backups/${BASE_VERSION}-to-${TARGET_VERSION}-$(date +%Y%m%d-%H%M%S)"
mkdir -p "${BACKUP_DIR}"
[ -f "${STATE_FILE}" ] && cp "${STATE_FILE}" "${BACKUP_DIR}/.release-state.json"
[ -f "${STATE_TXT}" ] && cp "${STATE_TXT}" "${BACKUP_DIR}/.release-state"

if [ -f "${PATCH_DIR}/patch-files.tsv" ]; then
    while IFS=$'\t' read -r rel _ || [ -n "${rel}" ]; do
        [ -z "${rel}" ] && continue
        src="${INSTALL_DIR}/${rel}"
        if [ -f "${src}" ]; then
            mkdir -p "$(dirname "${BACKUP_DIR}/${rel}")"
            cp "${src}" "${BACKUP_DIR}/${rel}"
        fi
    done < "${PATCH_DIR}/patch-files.tsv"
fi
echo "  backup: ${BACKUP_DIR}"

# ── 4. Apply file changes ──
echo ""
echo "[4/8] Applying file changes..."

if [ -f "${PATCH_DIR}/patch-files.tsv" ]; then
    while IFS=$'\t' read -r rel sha || [ -n "${rel}" ]; do
        [ -z "${rel}" ] && continue
        src="${PATCH_DIR}/files/${rel}"
        dest="${INSTALL_DIR}/${rel}"
        if [ ! -f "${src}" ]; then continue; fi
        case "${rel}" in
            lightai-server.toml|lightai-agent.toml|.env|.env.*|config/*.toml|config/*.yml|config/*.yaml)
                if [ -f "${dest}" ]; then
                    cp "${src}" "${dest}.new"
                    echo "  [CONFIG] ${rel} -> ${rel}.new (preserved existing)"
                    continue
                fi
                ;;
            config/*.example.*|config/*.template.*) ;;  # templates overwrite OK
        esac
        mkdir -p "$(dirname "${dest}")"
        cp "${src}" "${dest}"
        case "${rel}" in bin/*|scripts/*.sh|collectors/**/*.sh) chmod +x "${dest}" 2>/dev/null || true ;; esac
        echo "  [UPDATED] ${rel}"
    done < "${PATCH_DIR}/patch-files.tsv"
fi

# ── 5. Remove deleted files ──
echo ""
echo "[5/8] Processing removed files..."
if [ -f "${PATCH_DIR}/removed-files.txt" ]; then
    while read -r rel || [ -n "${rel}" ]; do
        [ -z "${rel}" ] && continue
        dest="${INSTALL_DIR}/${rel}"
        if [ -f "${dest}" ]; then
            echo "  [REMOVED] ${rel}"
            rm -f "${dest}"
        fi
    done < "${PATCH_DIR}/removed-files.txt"
fi

# ── 6. Config merge notice ──
if [ "${CONFIG_REQUIRES_MANUAL_MERGE}" = "true" ] && [ -f "${PATCH_DIR}/config-templates.txt" ]; then
    echo ""
    echo "[6/8] Config templates changed:"
    while read -r rel || [ -n "${rel}" ]; do
        [ -z "${rel}" ] && continue
        echo "  - ${rel}"
    done < "${PATCH_DIR}/config-templates.txt"
    echo "  Review .new files and merge manually if needed."
fi

# ── 7. Update state ──
echo ""
echo "[7/8] Updating release state..."
if [ -f "${TARGET_MANIFEST}" ]; then
    cp "${TARGET_MANIFEST}" "${INSTALL_DIR}/release-manifest.json"
fi

INSTALLED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
# Write simple text state file for future apply-patch.sh runs (no jq needed).
cat > "${STATE_TXT}" << STATEEOF
current_version=${TARGET_VERSION}
base_release=${BASE_VERSION}
installed_from=update
installed_at=${INSTALLED_AT}
STATEEOF

# Also write .release-state.json for audit / server compatibility.
if [ -f "${STATE_FILE}" ]; then
    OLD_UPDATES=$(_json_get "applied_updates" "${STATE_FILE}")
    OLD_UPDATES="${OLD_UPDATES:-[]}"
    if [ "${OLD_UPDATES}" = "[]" ]; then
        NEW_UPDATES='["'"${TARGET_VERSION}"'"]'
    else
        NEW_UPDATES=$(echo "${OLD_UPDATES}" | sed 's/]$/, "'"${TARGET_VERSION}"'"]/')
    fi
    cat > "${STATE_FILE}" << STATEEOF
{"current_version":"${TARGET_VERSION}","installed_from":"update","installed_at":"${INSTALLED_AT}","git_commit":"","base_release":"${BASE_VERSION}","applied_updates":${NEW_UPDATES}}
STATEEOF
else
    cat > "${STATE_FILE}" << STATEEOF
{"current_version":"${TARGET_VERSION}","installed_from":"update","installed_at":"${INSTALLED_AT}","base_release":"${BASE_VERSION}","applied_updates":["${TARGET_VERSION}"]}
STATEEOF
fi
echo "  state: ${STATE_FILE}"

# ── 8. Rollback script ──
echo ""
echo "[8/8] Generating rollback script..."
ROLLBACK="${BACKUP_DIR}/rollback.sh"
cat > "${ROLLBACK}" << 'ROLLBACK'
#!/usr/bin/env bash
set -euo pipefail
echo "Rolling back update ..."
BACKUP_DIR="$(cd "$(dirname "$0")" && pwd)"
INSTALL_DIR="$(cd "${BACKUP_DIR}/../../../.." && pwd)"
if [ -f "${BACKUP_DIR}/.release-state.json" ]; then
    cp "${BACKUP_DIR}/.release-state.json" "${INSTALL_DIR}/.release-state.json"
fi
if [ -f "${BACKUP_DIR}/.release-state" ]; then
    cp "${BACKUP_DIR}/.release-state" "${INSTALL_DIR}/.release-state"
fi
find "${BACKUP_DIR}" -type f -not -name '.release-state.json' -not -name '.release-state' -not -name 'rollback.sh' | while read -r f; do
    rel="${f#${BACKUP_DIR}/}"
    mkdir -p "$(dirname "${INSTALL_DIR}/${rel}")"
    cp "$f" "${INSTALL_DIR}/${rel}"
    echo "  restored: ${rel}"
done
echo "Rollback complete. Restart services to apply."
ROLLBACK
chmod +x "${ROLLBACK}"

echo ""
echo "=== Update applied ==="
echo "  version: ${TARGET_VERSION}"
echo "  backup:  ${BACKUP_DIR}"
echo "  rollback: ${ROLLBACK}"
echo ""
echo "Next: bash scripts/stop.sh && bash scripts/start-server.sh && bash scripts/start-agent.sh"
if [ "${CONFIG_REQUIRES_MANUAL_MERGE}" = "true" ]; then echo "  Config templates changed - review .new files."; fi
APPLYSCRIPT
chmod +x "${UPDATE_DIR}/apply-patch.sh"

# Generate checksums.txt now that apply-patch.sh exists.
{
    sha256sum "${UPDATE_DIR}/apply-patch.sh" | awk '{print "apply-patch.sh " $1}'
    sha256sum "${UPDATE_DIR}/patch-meta.env" | awk '{print "patch-meta.env " $1}'
    sha256sum "${UPDATE_DIR}/patch-files.tsv" | awk '{print "patch-files.tsv " $1}'
    if [ -f "${UPDATE_DIR}/removed-files.txt" ]; then
        sha256sum "${UPDATE_DIR}/removed-files.txt" | awk '{print "removed-files.txt " $1}'
    fi
    if [ -s "${UPDATE_DIR}/config-templates.txt" ]; then
        sha256sum "${UPDATE_DIR}/config-templates.txt" | awk '{print "config-templates.txt " $1}'
    fi
    while IFS= read -r -d '' f; do
        rel="${f#${UPDATE_DIR}/files/}"
        sha=$(sha256sum "$f" | awk '{print $1}')
        echo "files/${rel} ${sha}"
    done < <(find "${UPDATE_DIR}/files" -type f -print0 2>/dev/null)
} > "${UPDATE_DIR}/checksums.txt"

# ── Generate README ──
cat > "${UPDATE_DIR}/README.md" << READMEEND
# LightAI Platform Cumulative Update: ${BASE_VERSION} → ${TARGET_VERSION}

## Overview

Cumulative update from full release **${BASE_VERSION}** to **${TARGET_VERSION}**.
This package contains all managed files that changed across intermediate versions.

**This is a Linux binary update — no Docker images are included.**

## Build info

- Base version: ${BASE_VERSION}
- Target version: ${TARGET_VERSION}
- Base commit: ${BASE_COMMIT}
- Target commit: ${GIT_COMMIT}
- Payload mode: ${PAYLOAD_MODE}
- Included versions: $(echo "${INCLUDED_VERSIONS}" | jq -c '.')
- Config changes: ${CONFIG_REQUIRES_MANUAL_MERGE}

## How to apply

\`\`\`bash
tar xzf ${UPDATE_NAME}.tar.gz
cd ${UPDATE_NAME}
bash apply-patch.sh /path/to/install
\`\`\`

## How to rollback

\`\`\`bash
bash /path/to/install/.patch-backups/${BASE_VERSION}-to-${TARGET_VERSION}-*/rollback.sh
\`\`\`

Rollback restores previous managed files. No Docker image rollback needed.
READMEEND

# ═══════════════════════════════════════════════════════════════════════
# Package
# ═══════════════════════════════════════════════════════════════════════

echo "[5/5] Creating update package..."
mkdir -p "${OUTPUT_DIR}"
cd "${OUTPUT_DIR}"
tar czf "${UPDATE_NAME}.tar.gz" "${UPDATE_NAME}"
cd "${PROJECT_ROOT}"

# Optionally write VERSION.
if [ "${ARG_WRITE_VERSION}" = "true" ]; then
    echo "${TARGET_VERSION}" > "${VERSION_FILE}"
    echo "  VERSION written: ${TARGET_VERSION}"
fi

echo ""
echo "=== Cumulative update package created ==="
echo "  ${OUTPUT_DIR}/${UPDATE_NAME}.tar.gz"
echo "  payload mode: ${PAYLOAD_MODE}"
echo "  changed files: ${CHANGED_COUNT}"
echo "  removed files: ${REMOVED_COUNT}"
echo ""
echo "To apply on test/staging environment:"
echo "  tar xzf ${UPDATE_NAME}.tar.gz"
echo "  cd ${UPDATE_NAME}"
echo "  bash apply-patch.sh /path/to/install"
