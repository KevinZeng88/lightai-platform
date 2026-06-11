#!/usr/bin/env bash
set -euo pipefail

# ── tests/test-asset-rotation.sh ──
# Verify that the update package system correctly handles Vite asset hash
# rotation: old hash files are deleted, new hash files are installed, and
# index.html references match the actual files on disk.

TMPDIR=$(mktemp -d)
trap 'rm -rf "${TMPDIR}"' EXIT
PASSED=0; FAILED=0
pass() { echo "  PASS: $1"; PASSED=$((PASSED + 1)); }
fail() { echo "  FAIL: $1"; FAILED=$((FAILED + 1)); }

echo "=== Asset Rotation Test ==="

# ── 1. Create "old" release (v1.0.0) ──
OLD="${TMPDIR}/old"
mkdir -p "${OLD}/web/dist/assets"
echo '<html><script src="/assets/index-OLD.js"></script></html>' > "${OLD}/web/dist/index.html"
echo "// old code" > "${OLD}/web/dist/assets/index-OLD.js"
echo "/* old css */" > "${OLD}/web/dist/assets/style-OLD.css"

# Generate old manifest.
OLD_MF="${OLD}/release-manifest.json"
echo '{}' > "${TMPDIR}/tmp.json"
for f in "${OLD}/web/dist/index.html" "${OLD}/web/dist/assets/index-OLD.js" "${OLD}/web/dist/assets/style-OLD.css"; do
    rel="${f#${OLD}/}"
    sha=$(sha256sum "$f" | awk '{print $1}')
    jq -c ". + {\"${rel}\": \"${sha}\"}" "${TMPDIR}/tmp.json" > "${TMPDIR}/tmp2.json"
    mv "${TMPDIR}/tmp2.json" "${TMPDIR}/tmp.json"
done
MANAGED=$(cat "${TMPDIR}/tmp.json"); rm -f "${TMPDIR}/tmp.json" "${TMPDIR}/tmp2.json"
jq -n -c --arg v "v1.0.0" --argjson files "${MANAGED}" \
    '{release_version:$v, release_type:"full", managed_files:$files}' > "${OLD_MF}"
OLD_COUNT=$(jq '.managed_files | length' "${OLD_MF}")
[ "${OLD_COUNT}" -eq 3 ] && pass "old release: 3 web/dist files" || fail "old release: ${OLD_COUNT} files, expected 3"

# ── 2. Create "new" release (v1.0.1) with changed asset hashes ──
NEW="${TMPDIR}/new"
mkdir -p "${NEW}/web/dist/assets"
echo '<html><script src="/assets/index-NEW.js"></script></html>' > "${NEW}/web/dist/index.html"
echo "// new code v2" > "${NEW}/web/dist/assets/index-NEW.js"
echo "/* updated css */" > "${NEW}/web/dist/assets/style-NEW.css"
echo "// extra chunk" > "${NEW}/web/dist/assets/vendor-NEW.js"

# Generate new manifest.
NEW_MF="${NEW}/release-manifest.json"
echo '{}' > "${TMPDIR}/tmp.json"
for f in "${NEW}/web/dist/index.html" "${NEW}/web/dist/assets/index-NEW.js" "${NEW}/web/dist/assets/style-NEW.css" "${NEW}/web/dist/assets/vendor-NEW.js"; do
    rel="${f#${NEW}/}"
    sha=$(sha256sum "$f" | awk '{print $1}')
    jq -c ". + {\"${rel}\": \"${sha}\"}" "${TMPDIR}/tmp.json" > "${TMPDIR}/tmp2.json"
    mv "${TMPDIR}/tmp2.json" "${TMPDIR}/tmp.json"
done
MANAGED=$(cat "${TMPDIR}/tmp.json"); rm -f "${TMPDIR}/tmp.json" "${TMPDIR}/tmp2.json"
jq -n -c --arg v "v1.0.1" --argjson files "${MANAGED}" \
    '{release_version:$v, release_type:"full", managed_files:$files}' > "${NEW_MF}"
NEW_COUNT=$(jq '.managed_files | length' "${NEW_MF}")
[ "${NEW_COUNT}" -eq 4 ] && pass "new release: 4 web/dist files" || fail "new release: ${NEW_COUNT} files, expected 4"

# ── 3. Compute change closure ──
ALL_CHANGED="[]"
ALL_REMOVED="[]"
OLD_FILES=$(jq -r '.managed_files | keys[]' "${OLD_MF}")
NEW_FILES=$(jq -r '.managed_files | keys[]' "${NEW_MF}")

for rel in ${NEW_FILES}; do
    ns=$(jq -r ".managed_files[\"${rel}\"]" "${NEW_MF}")
    os=$(jq -r ".managed_files[\"${rel}\"] // empty" "${OLD_MF}")
    if [ -z "${os}" ] || [ "${ns}" != "${os}" ]; then
        ALL_CHANGED=$(echo "${ALL_CHANGED}" | jq -c ". + [\"${rel}\"]")
    fi
done

for rel in ${OLD_FILES}; do
    ns=$(jq -r ".managed_files[\"${rel}\"] // empty" "${NEW_MF}")
    if [ -z "${ns}" ]; then
        ALL_REMOVED=$(echo "${ALL_REMOVED}" | jq -c ". + [\"${rel}\"]")
    fi
done

CHANGED_COUNT=$(echo "${ALL_CHANGED}" | jq 'length')
REMOVED_COUNT=$(echo "${ALL_REMOVED}" | jq 'length')

[ "${CHANGED_COUNT}" -eq 4 ] && pass "changed: 4 files" || fail "changed: ${CHANGED_COUNT}, expected 4"
[ "${REMOVED_COUNT}" -eq 2 ] && pass "removed: 2 old hash files" || fail "removed: ${REMOVED_COUNT}, expected 2"

# Check specific assets.
echo "${ALL_CHANGED}" | jq -r '.[]' | grep -q "index-NEW.js" && pass "  index-NEW.js in changed" || fail "  index-NEW.js missing"
echo "${ALL_CHANGED}" | jq -r '.[]' | grep -q "vendor-NEW.js" && pass "  vendor-NEW.js in changed" || fail "  vendor-NEW.js missing"
echo "${ALL_REMOVED}" | jq -r '.[]' | grep -q "index-OLD.js" && pass "  index-OLD.js in removed" || fail "  index-OLD.js missing"
echo "${ALL_REMOVED}" | jq -r '.[]' | grep -q "style-OLD.css" && pass "  style-OLD.css in removed" || fail "  style-OLD.css missing"

# ── 4. Simulate apply-patch ──
INST="${TMPDIR}/install"
mkdir -p "${INST}/web/dist/assets"
cp -r "${OLD}/web/dist/"* "${INST}/web/dist/"

# Copy changed files from new.
echo "${ALL_CHANGED}" | jq -r '.[]' | while IFS= read -r rel; do
    src="${NEW}/${rel}"
    dest="${INST}/${rel}"
    if [ -f "${src}" ]; then
        mkdir -p "$(dirname "${dest}")"
        cp "${src}" "${dest}"
    fi
done

# Delete removed files.
echo "${ALL_REMOVED}" | jq -r '.[]' | while IFS= read -r rel; do
    rm -f "${INST}/${rel}"
done

# Verify.
[ -f "${INST}/web/dist/assets/index-NEW.js" ] && pass "apply: index-NEW.js installed" || fail "apply: index-NEW.js missing"
[ -f "${INST}/web/dist/assets/vendor-NEW.js" ] && pass "apply: vendor-NEW.js installed" || fail "apply: vendor-NEW.js missing"
[ ! -f "${INST}/web/dist/assets/index-OLD.js" ] && pass "apply: index-OLD.js deleted" || fail "apply: index-OLD.js still present"
[ ! -f "${INST}/web/dist/assets/style-OLD.css" ] && pass "apply: style-OLD.css deleted" || fail "apply: style-OLD.css still present"

# ── 5. Verify index.html references match actual files ──
NEW_HTML="${INST}/web/dist/index.html"
ASSETS_IN_HTML=$(grep -oE 'assets/[a-zA-Z0-9_-]+\.(js|css)' "${NEW_HTML}" | sort -u)
MISMATCH=0
for ref in ${ASSETS_IN_HTML}; do
    if [ -f "${INST}/web/dist/${ref}" ]; then
        pass "  ref OK: ${ref}"
    else
        fail "  ref MISSING: ${ref}"
        MISMATCH=1
    fi
done
[ "${MISMATCH}" -eq 0 ] && pass "all index.html asset references resolve correctly" || fail "some references are broken"

echo ""
echo "=== Results: ${PASSED} passed, ${FAILED} failed ==="
[ "${FAILED}" -eq 0 ] && exit 0 || exit 1
