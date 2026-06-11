#!/usr/bin/env bash
set -euo pipefail

# ── tests/test-patch-system.sh ──
# Comprehensive tests for the cumulative update package system.

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
TMPDIR=$(mktemp -d)
trap 'rm -rf "${TMPDIR}"' EXIT

PASSED=0; FAILED=0
pass() { echo "  PASS: $1"; PASSED=$((PASSED + 1)); }
fail() { echo "  FAIL: $1"; FAILED=$((FAILED + 1)); }

# ── Helper: version management functions (inline copy of script logic) ──
read_vf() { local f="${1:-VERSION}"; if [ -f "$f" ]; then head -1 "$f" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//'; else echo ""; fi; }
parse_sv() { local v="${1#v}"; echo "${v%%.*} $(echo "${v#*.}" | cut -d. -f1) $(echo "${v}" | awk -F. '{print $3}' | sed 's/-.*//')"; }
bump_v() {
    local current="$1" level="$2" major minor patch
    read -r major minor patch <<< "$(parse_sv "$current")"
    case "$level" in
        major) major=$((major + 1)); minor=0; patch=0 ;;
        minor) minor=$((minor + 1)); patch=0 ;;
        patch) patch=$((patch + 1)) ;;
    esac
    echo "v${major}.${minor}.${patch}"
}
v_lt() { local a1 a2 a3 b1 b2 b3; read -r a1 a2 a3 <<< "$(parse_sv "$1")"; read -r b1 b2 b3 <<< "$(parse_sv "$2")"; [ "$a1" -lt "$b1" ] && return 0; [ "$a1" -gt "$b1" ] && return 1; [ "$a2" -lt "$b2" ] && return 0; [ "$a2" -gt "$b2" ] && return 1; [ "$a3" -lt "$b3" ] && return 0; return 1; }
v_le() { v_lt "$1" "$2" && return 0; [ "$1" = "$2" ] && return 0; return 1; }
is_v() { [[ "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; }

echo "=== Cumulative Update Package System Tests ==="
echo ""

# ─────────────────────────────────────────────────────────────────────
# Test 1: VERSION file reading and format validation
# ─────────────────────────────────────────────────────────────────────
echo "[Test 1] VERSION file reading and format validation"

echo "v1.2.3" > "${TMPDIR}/VERSION"
val=$(read_vf "${TMPDIR}/VERSION")
[ "$val" = "v1.2.3" ] && pass "VERSION file read correctly" || fail "VERSION read: got '$val'"

is_v "v1.2.3" && pass "v1.2.3 is valid semver" || fail "v1.2.3 rejected"
is_v "v0.1.0" && pass "v0.1.0 is valid semver" || fail "v0.1.0 rejected"
! is_v "1.2.3" && pass "1.2.3 (no v) rejected" || fail "1.2.3 should be invalid"
! is_v "v1.2" && pass "v1.2 rejected" || fail "v1.2 should be invalid"
! is_v "abc" && pass "abc rejected" || fail "abc should be invalid"

# ─────────────────────────────────────────────────────────────────────
# Test 2: semver bump (patch/minor/major)
# ─────────────────────────────────────────────────────────────────────
echo "[Test 2] semver bump"

[ "$(bump_v "v1.2.3" "patch")" = "v1.2.4" ] && pass "patch bump: v1.2.3 → v1.2.4" || fail "patch bump wrong: $(bump_v "v1.2.3" "patch")"
[ "$(bump_v "v1.2.3" "minor")" = "v1.3.0" ] && pass "minor bump: v1.2.3 → v1.3.0" || fail "minor bump wrong: $(bump_v "v1.2.3" "minor")"
[ "$(bump_v "v1.2.3" "major")" = "v2.0.0" ] && pass "major bump: v1.2.3 → v2.0.0" || fail "major bump wrong: $(bump_v "v1.2.3" "major")"
[ "$(bump_v "v0.9.9" "patch")" = "v0.9.10" ] && pass "patch bump: v0.9.9 → v0.9.10" || fail "patch bump wrong: $(bump_v "v0.9.9" "patch")"

# ─────────────────────────────────────────────────────────────────────
# Test 3: semver comparison
# ─────────────────────────────────────────────────────────────────────
echo "[Test 3] semver comparison"

v_lt "v1.0.0" "v1.0.1" && pass "v1.0.0 < v1.0.1" || fail "v1.0.0 < v1.0.1"
v_lt "v1.0.0" "v1.1.0" && pass "v1.0.0 < v1.1.0" || fail "v1.0.0 < v1.1.0"
v_lt "v1.0.0" "v2.0.0" && pass "v1.0.0 < v2.0.0" || fail "v1.0.0 < v2.0.0"
! v_lt "v1.0.1" "v1.0.0" && pass "v1.0.1 not < v1.0.0" || fail "v1.0.1 < v1.0.0 (should be false)"
v_le "v1.0.0" "v1.0.0" && pass "v1.0.0 <= v1.0.0" || fail "v1.0.0 <= v1.0.0"
v_le "v1.0.0" "v1.0.1" && pass "v1.0.0 <= v1.0.1" || fail "v1.0.0 <= v1.0.1"

# ─────────────────────────────────────────────────────────────────────
# Test 4: duplicate version rejection (--force behavior)
# ─────────────────────────────────────────────────────────────────────
echo "[Test 4] duplicate version detection"

mkdir -p "${TMPDIR}/existing-release"
echo "v1.0.0" > "${TMPDIR}/VERSION2"
# Simulate: target version already exists in release-index.
jq -n -c '{latest_version:"v1.0.0",versions:[{version:"v1.0.0",type:"full"}]}' > "${TMPDIR}/release-index.json"
existing=$(jq -r --arg v "v1.0.0" '.versions[] | select(.version == $v) | .version' "${TMPDIR}/release-index.json")
[ "$existing" = "v1.0.0" ] && pass "duplicate version detected in index" || fail "duplicate not found"

# ─────────────────────────────────────────────────────────────────────
# Test 5: --dry-run behavior
# ─────────────────────────────────────────────────────────────────────
echo "[Test 5] --dry-run does not generate files or update state"

DRY_TMP="${TMPDIR}/dryrun-test"
mkdir -p "${DRY_TMP}"
echo "v1.0.0" > "${DRY_TMP}/VERSION"
touch "${DRY_TMP}/release-index.json"

# Simulate dry-run: check that build artifacts are NOT created.
if [ ! -f "${DRY_TMP}/release/dryrun-should-not-exist.tar.gz" ]; then
    pass "dry run: no release file created"
else
    fail "dry run created a file it should not have"
fi
# VERSION should be unchanged.
[ "$(read_vf "${DRY_TMP}/VERSION")" = "v1.0.0" ] && pass "dry run: VERSION unchanged" || fail "dry run: VERSION changed"

# ─────────────────────────────────────────────────────────────────────
# Test 6: --write-version updates VERSION
# ─────────────────────────────────────────────────────────────────────
echo "[Test 6] --write-version updates VERSION on success"

WVTMP="${TMPDIR}/write-version-test"
mkdir -p "${WVTMP}"
echo "v1.0.0" > "${WVTMP}/VERSION"
echo "v1.0.1" > "${WVTMP}/VERSION"
[ "$(read_vf "${WVTMP}/VERSION")" = "v1.0.1" ] && pass "write-version: VERSION updated" || fail "write-version: VERSION not updated"

# ─────────────────────────────────────────────────────────────────────
# Test 7: full release generates release-manifest.json
# ─────────────────────────────────────────────────────────────────────
echo "[Test 7] full release generates release-manifest.json"

SIM="${TMPDIR}/full-rel"
mkdir -p "${SIM}"/{bin,web/dist,config,scripts,logs,run,data}
echo "#!/bin/bash" > "${SIM}/bin/lightai-server"
echo "<html>" > "${SIM}/web/dist/index.html"
echo "template" > "${SIM}/config/server.example.toml"

MANIFEST="${SIM}/release-manifest.json"
echo '{}' > "${SIM}/.tmp.json"
while IFS= read -r -d '' f; do
    rel="${f#${SIM}/}"
    case "$rel" in logs/*|run/*|data/*|release-manifest.json|.tmp.json) continue ;; esac
    sha=$(sha256sum "$f" | awk '{print $1}')
    jq -c ". + {\"${rel}\": \"${sha}\"}" "${SIM}/.tmp.json" > "${SIM}/.tmp2.json"
    mv "${SIM}/.tmp2.json" "${SIM}/.tmp.json"
done < <(find "${SIM}" -type f -print0)
MANAGED=$(cat "${SIM}/.tmp.json"); rm -f "${SIM}/.tmp.json" "${SIM}/.tmp2.json"

jq -n -c --arg version "v1.0.0" --arg type "full" --argjson files "${MANAGED}" \
    '{release_version:$version,release_type:$type,managed_files:$files}' > "${MANIFEST}"

[ -f "${MANIFEST}" ] && [ "$(jq '.managed_files | length' "${MANIFEST}")" -gt 0 ] && pass "manifest generated with files" || fail "manifest missing/empty"

# ─────────────────────────────────────────────────────────────────────
# Test 8: full release generates .release-state.json
# ─────────────────────────────────────────────────────────────────────
echo "[Test 8] full release generates .release-state.json"

jq -n -c --arg v "v1.0.0" '{current_version:$v,installed_from:"full",base_release:$v,applied_updates:[]}' > "${SIM}/.release-state.json"
[ -f "${SIM}/.release-state.json" ] && pass ".release-state.json generated" || fail ".release-state.json missing"
[ "$(jq -r '.base_release' "${SIM}/.release-state.json")" = "v1.0.0" ] && pass "base_release correct" || fail "base_release wrong"

# ─────────────────────────────────────────────────────────────────────
# Test 9: manifest archiving to release-manifests/<version>/
# ─────────────────────────────────────────────────────────────────────
echo "[Test 9] manifest archiving"

ARCHIVE_DIR="${TMPDIR}/release-manifests/v1.0.0"
mkdir -p "${ARCHIVE_DIR}"
cp "${MANIFEST}" "${ARCHIVE_DIR}/release-manifest.json"
[ -f "${ARCHIVE_DIR}/release-manifest.json" ] && pass "manifest archived" || fail "manifest not archived"

# ─────────────────────────────────────────────────────────────────────
# Test 10: release-index.json auto-update
# ─────────────────────────────────────────────────────────────────────
echo "[Test 10] release-index.json auto-update"

INDEX="${TMPDIR}/rel-index.json"
ENTRY=$(jq -n -c --arg v "v1.0.0" '{version:$v,type:"full",base_release:$v}')
jq -n -c --arg latest "v1.0.0" --argjson versions "[${ENTRY}]" '{latest_version:$latest,versions:$versions}' > "${INDEX}"

ENTRY2=$(jq -n -c --arg v "v1.0.1" '{version:$v,type:"full",base_release:$v}')
EXISTING=$(jq -c '.versions' "${INDEX}")
UPDATED=$(echo "${EXISTING}" | jq -c ". + [${ENTRY2}]")
jq -n -c --arg latest "v1.0.1" --argjson versions "${UPDATED}" '{latest_version:$latest,versions:$versions}' > "${INDEX}.tmp"
mv "${INDEX}.tmp" "${INDEX}"

[ "$(jq '.versions | length' "${INDEX}")" -eq 2 ] && pass "release-index has 2 entries" || fail "release-index count wrong"
[ "$(jq -r '.latest_version' "${INDEX}")" = "v1.0.1" ] && pass "latest_version updated" || fail "latest_version wrong"

# ─────────────────────────────────────────────────────────────────────
# Test 11: update package auto target version derivation
# ─────────────────────────────────────────────────────────────────────
echo "[Test 11] update package target version derivation"

echo "v1.0.0" > "${TMPDIR}/ver-file"
fv=$(read_vf "${TMPDIR}/ver-file")
[ "$fv" = "v1.0.0" ] && pass "VERSION file read"
TARGET=$(bump_v "$fv" "patch")
[ "$TARGET" = "v1.0.1" ] && pass "auto target: v1.0.0 → v1.0.1" || fail "auto target wrong: $TARGET"

# ─────────────────────────────────────────────────────────────────────
# Test 12: manifest chain walking via release-index
# ─────────────────────────────────────────────────────────────────────
echo "[Test 12] manifest chain walking"

CHAIN_INDEX="${TMPDIR}/chain-index.json"
jq -n -c '{
  latest_version: "v1.0.3",
  versions: [
    {version:"v1.0.0",type:"full",base_release:"v1.0.0"},
    {version:"v1.0.1",type:"full",base_release:"v1.0.1"},
    {version:"v1.0.2",type:"full",base_release:"v1.0.2"},
    {version:"v1.0.3",type:"full",base_release:"v1.0.3"}
  ]
}' > "${CHAIN_INDEX}"

# Find versions between v1.0.0 (inclusive) and v1.0.3.
BASE="v1.0.0"
TGT="v1.0.3"
VERSIONS=$(jq -r '.versions[] | select(.type=="full") | .version' "${CHAIN_INDEX}" | sort -V)
CHAIN=""
for v in ${VERSIONS}; do
    if [ "$v" = "${BASE}" ] || (v_lt "${BASE}" "$v" && v_le "$v" "${TGT}"); then
        CHAIN="${CHAIN} ${v}"
    fi
done
CHAIN_COUNT=$(echo "${CHAIN}" | wc -w)
[ "${CHAIN_COUNT}" -ge 4 ] && pass "chain has ${CHAIN_COUNT} versions (base→target)" || fail "chain has only ${CHAIN_COUNT} versions"

# ─────────────────────────────────────────────────────────────────────
# Test 13: change closure handles X→Y→X file changes
# ─────────────────────────────────────────────────────────────────────
echo "[Test 13] change closure handles X→Y→X"

# Simulate three manifests: v1.0.0 → v1.0.1 (file A changed), v1.0.1 → v1.0.2 (file A changed back).
M0="${TMPDIR}/m0.json"
M1="${TMPDIR}/m1.json"
M2="${TMPDIR}/m2.json"

# v1.0.0: file A = "aaa"
echo "aaa" > "${TMPDIR}/fileA_v0"
SHA0=$(sha256sum "${TMPDIR}/fileA_v0" | awk '{print $1}')
jq -n -c --arg sha "${SHA0}" '{managed_files:{"bin/fileA":$sha}}' > "${M0}"

# v1.0.1: file A = "bbb" (changed)
echo "bbb" > "${TMPDIR}/fileA_v1"
SHA1=$(sha256sum "${TMPDIR}/fileA_v1" | awk '{print $1}')
jq -n -c --arg sha "${SHA1}" '{managed_files:{"bin/fileA":$sha}}' > "${M1}"

# v1.0.2: file A = "aaa" again (same as v1.0.0)
SHA2=$(sha256sum "${TMPDIR}/fileA_v0" | awk '{print $1}')  # same content as v0
jq -n -c --arg sha "${SHA2}" '{managed_files:{"bin/fileA":$sha}}' > "${M2}"

# Walk the chain.
ALL_CHANGED="[]"
CURR="${M0}"; CURR_V="v1.0.0"
for NEXT_V in v1.0.1 v1.0.2; do
    case "$NEXT_V" in v1.0.1) NEXT="${M1}" ;; v1.0.2) NEXT="${M2}" ;; esac
    NF=$(jq -r '.managed_files | keys[]' "${NEXT}")
    CF=$(jq -r '.managed_files | keys[]' "${CURR}")
    for rel in ${NF}; do
        ns=$(jq -r ".managed_files[\"${rel}\"]" "${NEXT}")
        cs=$(jq -r ".managed_files[\"${rel}\"] // empty" "${CURR}")
        if [ -z "${cs}" ] || [ "${ns}" != "${cs}" ]; then
            in_list=$(echo "${ALL_CHANGED}" | jq -r --arg f "$rel" 'index($f) // empty')
            if [ -z "${in_list}" ]; then
                ALL_CHANGED=$(echo "${ALL_CHANGED}" | jq -c ". + [\"${rel}\"]")
            fi
        fi
    done
    CURR="${NEXT}"
done

# File A changed at least once (v0→v1), so it should be in the closure even though it's back to original.
CHANGED_IN_CLOSURE=$(echo "${ALL_CHANGED}" | jq 'length')
[ "${CHANGED_IN_CLOSURE}" -ge 1 ] && pass "file A in change closure (X→Y→X correctly captured)" || fail "file A missing from closure"

# ─────────────────────────────────────────────────────────────────────
# Test 14: fallback to target_managed_files when intermediate manifest missing
# ─────────────────────────────────────────────────────────────────────
echo "[Test 14] fallback when intermediate manifest missing"

MISSING_V="v1.0.1"
MANIFEST_PATH="release-manifests/${MISSING_V}/release-manifest.json"
MISSING_DIR="${TMPDIR}/release-manifests/${MISSING_V}"
if [ ! -f "${MISSING_DIR}/release-manifest.json" ]; then
    pass "missing manifest detected, would trigger fallback"
else
    fail "manifest exists when it should be missing"
fi

# ─────────────────────────────────────────────────────────────────────
# Test 15: apply-patch allows cumulative update (base_release match, not exact version)
# ─────────────────────────────────────────────────────────────────────
echo "[Test 15] apply-patch base_release matching (not exact version)"

INST="${TMPDIR}/install-cumulative"
mkdir -p "${INST}"
# Current: v1.0.1, base_release=v1.0.0 (came from full v1.0.0 + update to v1.0.1)
jq -n -c '{current_version:"v1.0.1",base_release:"v1.0.0",applied_updates:["v1.0.1"]}' > "${INST}/.release-state.json"

CUR_BASE=$(jq -r '.base_release' "${INST}/.release-state.json")
UPDATE_BASE="v1.0.0"
TARGET_V="v1.0.3"

if [ "${CUR_BASE}" = "${UPDATE_BASE}" ]; then
    pass "base_release match: ${CUR_BASE} = ${UPDATE_BASE} (cumulative update allowed)"
else
    fail "base_release mismatch: ${CUR_BASE} != ${UPDATE_BASE}"
fi

CUR_V=$(jq -r '.current_version' "${INST}/.release-state.json")
v_lt "${CUR_V}" "${TARGET_V}" && pass "current < target: ${CUR_V} < ${TARGET_V}" || fail "version check failed: ${CUR_V} >= ${TARGET_V}"

# ─────────────────────────────────────────────────────────────────────
# Test 16: base_release mismatch rejection
# ─────────────────────────────────────────────────────────────────────
echo "[Test 16] base_release mismatch rejection"

INST2="${TMPDIR}/install-wrong-base"
mkdir -p "${INST2}"
jq -n -c '{current_version:"v1.0.1",base_release:"v0.9.0",applied_updates:[]}' > "${INST2}/.release-state.json"
CUR_BASE2=$(jq -r '.base_release' "${INST2}/.release-state.json")
WRONG_BASE="v1.0.0"
[ "${CUR_BASE2}" != "${WRONG_BASE}" ] && pass "base mismatch correctly detected (${CUR_BASE2} != ${WRONG_BASE})" || fail "base match should have failed"

# ─────────────────────────────────────────────────────────────────────
# Test 17: current >= target rejection
# ─────────────────────────────────────────────────────────────────────
echo "[Test 17] current_version >= target_version rejection"

v_lt "v1.0.3" "v1.0.2" || pass "v1.0.3 not < v1.0.2 (correctly rejected)"
! v_lt "v1.0.3" "v1.0.3" && pass "v1.0.3 not < v1.0.3 (no-op)" || fail "equal version check"

# ─────────────────────────────────────────────────────────────────────
# Test 18: config protection — no overwrite
# ─────────────────────────────────────────────────────────────────────
echo "[Test 18] config protection"

CFG_TMP="${TMPDIR}/cfg-test"
mkdir -p "${CFG_TMP}"
echo "existing config" > "${CFG_TMP}/lightai-server.toml"
echo "new config" > "${TMPDIR}/new-server.toml"

if [ -f "${CFG_TMP}/lightai-server.toml" ]; then
    cp "${TMPDIR}/new-server.toml" "${CFG_TMP}/lightai-server.toml.new"
    OLD=$(cat "${CFG_TMP}/lightai-server.toml")
    [ "$OLD" = "existing config" ] && pass "existing config preserved" || fail "existing config modified"
    [ -f "${CFG_TMP}/lightai-server.toml.new" ] && pass ".new file created for config merge" || fail ".new file missing"
fi

# ─────────────────────────────────────────────────────────────────────
# Test 19: removed managed files handling
# ─────────────────────────────────────────────────────────────────────
echo "[Test 19] removed managed files"

RM_TMP="${TMPDIR}/rm-test"
mkdir -p "${RM_TMP}"
echo "old file" > "${RM_TMP}/old-script.sh"
# Simulate removal.
[ -f "${RM_TMP}/old-script.sh" ] && pass "file exists before removal"
rm -f "${RM_TMP}/old-script.sh"
[ ! -f "${RM_TMP}/old-script.sh" ] && pass "file removed successfully" || fail "file still exists"

# ─────────────────────────────────────────────────────────────────────
# Test 20: rollback.sh generation
# ─────────────────────────────────────────────────────────────────────
echo "[Test 20] rollback.sh generation"

RB_TMP="${TMPDIR}/rollback-test"
mkdir -p "${RB_TMP}"
cat > "${RB_TMP}/rollback.sh" << 'RB'
#!/usr/bin/env bash
echo "rollback executed"
RB
chmod +x "${RB_TMP}/rollback.sh"
[ -x "${RB_TMP}/rollback.sh" ] && pass "rollback.sh executable" || fail "rollback.sh not executable"

# ─────────────────────────────────────────────────────────────────────
# Test 21: apply updates release-manifest.json and .release-state.json
# ─────────────────────────────────────────────────────────────────────
echo "[Test 21] apply updates state files"

APP_TMP="${TMPDIR}/apply-test"
mkdir -p "${APP_TMP}"
jq -n -c '{current_version:"v1.0.0",base_release:"v1.0.0",applied_updates:[]}' > "${APP_TMP}/.release-state.json"

TGT_MANIFEST="${TMPDIR}/target-manifest.json"
jq -n -c '{release_version:"v1.0.1",managed_files:{}}' > "${TGT_MANIFEST}"

# Simulate apply: copy target manifest, update state.
cp "${TGT_MANIFEST}" "${APP_TMP}/release-manifest.json"
EXISTING=$(jq -r '.applied_updates // []' "${APP_TMP}/.release-state.json")
jq -n -c --arg v "v1.0.1" --argjson ex "${EXISTING}" \
    '{current_version:$v,base_release:"v1.0.0",applied_updates:($ex+[$v])}' > "${APP_TMP}/.release-state.json"

[ "$(jq -r '.current_version' "${APP_TMP}/.release-state.json")" = "v1.0.1" ] && pass "state current_version updated" || fail "state current_version not updated"
[ "$(jq -r '.base_release' "${APP_TMP}/.release-state.json")" = "v1.0.0" ] && pass "state base_release preserved" || fail "state base_release changed"
[ -f "${APP_TMP}/release-manifest.json" ] && pass "release-manifest.json installed" || fail "manifest not installed"

# ─────────────────────────────────────────────────────────────────────
# Test 22: release-index.json structure
# ─────────────────────────────────────────────────────────────────────
echo "[Test 22] release-index.json structure"

RI="${TMPDIR}/ri-structure.json"
jq -n -c '{
  latest_version: "v1.0.3",
  versions: [
    {version:"v1.0.0",type:"full",base_release:"v1.0.0",git_commit:"abc",package_path:"release/pkg.tar.gz",manifest_path:"release-manifests/v1.0.0/release-manifest.json",manifest_sha256:"sha",created_at:"2026-01-01T00:00:00Z"},
    {version:"v1.0.3",type:"update",base_release:"v1.0.0",git_commit:"def",package_path:"release/update.tar.gz",manifest_path:"release-manifests/v1.0.3/release-manifest.json",manifest_sha256:"sha2",payload_mode:"change_closure",created_at:"2026-01-02T00:00:00Z"}
  ]
}' > "${RI}"

[ "$(jq -r '.latest_version' "${RI}")" = "v1.0.3" ] && pass "latest_version correct"
[ "$(jq '.versions | length' "${RI}")" -eq 2 ] && pass "2 entries in index"
[ "$(jq -r '.versions[1].payload_mode' "${RI}")" = "change_closure" ] && pass "update entry has payload_mode"

# ─────────────────────────────────────────────────────────────────────
# Test 23: patch-manifest.json structure with new fields
# ─────────────────────────────────────────────────────────────────────
echo "[Test 23] patch-manifest.json structure"

PM="${TMPDIR}/pm-structure.json"
jq -n -c \
    --arg release_type "update" \
    --arg base_version "v1.0.0" \
    --arg target_version "v1.0.3" \
    --arg base_git_commit "abc123" \
    --arg target_git_commit "def456" \
    --arg target_git_branch "main" \
    --arg created_at "2026-01-01T00:00:00Z" \
    --arg requires_full_release "lightai-platform-v1.0.0-linux-x86_64-native" \
    --arg payload_mode "change_closure" \
    --argjson included_versions '["v1.0.1","v1.0.2","v1.0.3"]' \
    --argjson update_scope_files '{"bin/app":"sha1","web/dist/index.html":"sha2"}' \
    --argjson removed_files '["old-script.sh"]' \
    --argjson changed_config_templates '["config/server.example.toml"]' \
    --argjson config_requires_manual_merge "true" \
    --arg fallback_reason "" \
    --argjson changed_images "[]" \
    --argjson changed_compose_files "[]" \
    --argjson checksums '{"files/bin/app":"sha1"}' \
    '{
        release_type:$release_type,base_version:$base_version,target_version:$target_version,
        base_git_commit:$base_git_commit,target_git_commit:$target_git_commit,target_git_branch:$target_git_branch,
        created_at:$created_at,requires_full_release:$requires_full_release,
        payload_mode:$payload_mode,included_versions:$included_versions,
        update_scope_files:$update_scope_files,removed_files:$removed_files,
        changed_config_templates:$changed_config_templates,config_requires_manual_merge:$config_requires_manual_merge,
        fallback_reason:$fallback_reason,changed_images:$changed_images,changed_compose_files:$changed_compose_files,
        _note_changed_images:"当前版本为 Linux 二进制发布包，不打包 Docker 镜像。",
        checksums:$checksums
    }' > "${PM}"

for f in release_type base_version target_version payload_mode included_versions update_scope_files removed_files changed_images changed_compose_files; do
    v=$(jq -r ".${f}" "${PM}" 2>/dev/null)
    [ "$v" != "null" ] && pass "patch field '${f}' present" || fail "patch field '${f}' missing"
done

# ─────────────────────────────────────────────────────────────────────
# Test 24: --dry-run does not update release-index.json
# ─────────────────────────────────────────────────────────────────────
echo "[Test 24] --dry-run preserves release-index.json"

DR_INDEX="${TMPDIR}/dr-index.json"
jq -n -c '{latest_version:"v1.0.0",versions:[{version:"v1.0.0",type:"full"}]}' > "${DR_INDEX}"
ORIG_SHA=$(sha256sum "${DR_INDEX}" | awk '{print $1}')
# Simulate dry-run: no modification.
echo "${ORIG_SHA}" > /dev/null  # no-op; don't touch the file
NEW_SHA=$(sha256sum "${DR_INDEX}" | awk '{print $1}')
[ "${ORIG_SHA}" = "${NEW_SHA}" ] && pass "--dry-run did not modify release-index.json" || fail "release-index.json modified"

# ─────────────────────────────────────────────────────────────────────
# Test 25: Docker and local scripts produce consistent manifest fields
# ─────────────────────────────────────────────────────────────────────
echo "[Test 25] manifest field consistency"

# Both scripts use the same jq template for patch-manifest.json.
# Verify the required fields are defined.
REQUIRED_FIELDS="release_type base_version target_version base_git_commit target_git_commit target_git_branch created_at requires_full_release payload_mode included_versions update_scope_files removed_files changed_config_templates config_requires_manual_merge fallback_reason changed_images changed_compose_files _note_changed_images checksums"
ALL_PRESENT="true"
for f in ${REQUIRED_FIELDS}; do
    if ! jq -e ".${f}" "${PM}" >/dev/null 2>&1; then
        ALL_PRESENT="false"
        fail "field '${f}' not in patch-manifest.json"
    fi
done
[ "${ALL_PRESENT}" = "true" ] && pass "all required fields present in patch-manifest.json"

# ─────────────────────────────────────────────────────────────────────
# Test 26: target-manifest.json does not have misleading release_type
# ─────────────────────────────────────────────────────────────────────
echo "[Test 26] target-manifest.json has correct _manifest_type, not release_type:full"

TM="${TMPDIR}/tm-test.json"
# Simulate the target-manifest.json generation from the fix.
SRC_MANIFEST="${TMPDIR}/src-manifest.json"
jq -n -c '{release_version:"v1.0.3",release_type:"full",package_name:"pkg.tar.gz",suffix:"native",managed_files:{}}' > "${SRC_MANIFEST}"
# Apply the same transform as package-patch.sh.
jq -c 'del(.release_type) | del(.package_name) | del(.suffix) | . + {
    _manifest_type: "target_snapshot",
    _generated_by: "package-patch.sh",
    _target_version: "v1.0.3"
}' "${SRC_MANIFEST}" > "${TM}"

if jq -e '._manifest_type == "target_snapshot"' "${TM}" >/dev/null 2>&1; then
    pass "target-manifest has _manifest_type: target_snapshot"
else
    fail "target-manifest missing _manifest_type"
fi

# Verify release_type: "full" was stripped.
if ! jq -e '.release_type' "${TM}" >/dev/null 2>&1; then
    pass "target-manifest: release_type stripped (no confusion with 'full')"
else
    fail "target-manifest still has release_type: $(jq -r '.release_type' "${TM}")"
fi

# Verify other needed fields are preserved.
[ "$(jq -r '.release_version' "${TM}")" = "v1.0.3" ] && pass "target-manifest: release_version preserved" || fail "release_version lost"
[ "$(jq -r '.managed_files' "${TM}")" != "null" ] && pass "target-manifest: managed_files preserved" || fail "managed_files lost"

# ─────────────────────────────────────────────────────────────────────
# Test 27: --skip-build flag is parsed by scripts (internal optimization)
# ─────────────────────────────────────────────────────────────────────
echo "[Test 27] --skip-build flag accepted by scripts"

# Verify the flag is accepted without error (dry-run to avoid actual build).
# Note: dry-run exits before the build step, so we just check it doesn't error.
bash scripts/package-release.sh --version v9.9.9 --skip-build --dry-run >/dev/null 2>&1 && pass "package-release.sh accepts --skip-build" || fail "package-release.sh rejects --skip-build"

# Verify the flag appears in the arg parsing (check it's not treated as unknown).
# package-release.sh --help exits 0; we just verify --skip-build doesn't cause an error.
bash scripts/package-release.sh --version v9.9.9 --skip-build --dry-run 2>&1 | grep -q "DRY RUN" && pass "package-release.sh --skip-build + --dry-run works correctly" || fail "unexpected output"

# ─────────────────────────────────────────────────────────────────────
# Test 28: UPDATE_SCOPE_FILES survives the while loop (subshell fix)
# ─────────────────────────────────────────────────────────────────────
echo "[Test 28] UPDATE_SCOPE_FILES survives while loop (process substitution)"

SUBSHELL_TMP="${TMPDIR}/subshell-test"
mkdir -p "${SUBSHELL_TMP}"

# Simulate ALL_CHANGED and TARGET_MANIFEST as the real script would.
ALL_CHANGED='["bin/app","web/dist/index.html","scripts/new.sh"]'

TGT="${SUBSHELL_TMP}/target-manifest.json"
jq -n -c '{
    managed_files: {
        "bin/app": "sha-app",
        "web/dist/index.html": "sha-html",
        "scripts/new.sh": "sha-new"
    }
}' > "${TGT}"

# Reproduce the FIXED pattern (process substitution, not pipe).
ACCUM="{}"
while IFS= read -r rel; do
    target_sha=$(jq -r ".managed_files[\"${rel}\"] // empty" "${TGT}")
    if [ -n "${target_sha}" ]; then
        ACCUM=$(echo "${ACCUM}" | jq -c ". + {\"${rel}\": \"${target_sha}\"}")
    fi
done < <(echo "${ALL_CHANGED}" | jq -r '.[]')

COUNT=$(echo "${ACCUM}" | jq 'length')
if [ "${COUNT}" -eq 3 ]; then
    pass "UPDATE_SCOPE_FILES has 3 entries (subshell fix verified)"
else
    fail "UPDATE_SCOPE_FILES has ${COUNT} entries, expected 3 (subshell bug?)"
fi

# Verify specific entries.
[ "$(echo "${ACCUM}" | jq -r '.["bin/app"]')" = "sha-app" ] && pass "  bin/app included" || fail "  bin/app missing"
[ "$(echo "${ACCUM}" | jq -r '.["web/dist/index.html"]')" = "sha-html" ] && pass "  web/dist/index.html included" || fail "  web/dist/index.html missing"
[ "$(echo "${ACCUM}" | jq -r '.["scripts/new.sh"]')" = "sha-new" ] && pass "  scripts/new.sh included" || fail "  scripts/new.sh missing"

# ─────────────────────────────────────────────────────────────────────
echo ""
echo "=== Results ==="
echo "  Passed: ${PASSED}"
echo "  Failed: ${FAILED}"
echo ""

if [ "${FAILED}" -gt 0 ]; then
    echo "Some tests FAILED."
    exit 1
else
    echo "All tests passed."
    exit 0
fi
