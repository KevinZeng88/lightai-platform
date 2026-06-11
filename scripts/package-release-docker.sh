#!/usr/bin/env bash
set -euo pipefail

# ── package-release-docker.sh ──
# Docker 工具链包装器：在 Rocky Linux 8 容器内编译并调用
# scripts/package-release.sh 生成 Linux 二进制发布包。
#
# Docker 只是 glibc 2.28 构建环境；产物是 tar.gz，不是 Docker 镜像。
#
# Usage:
#   bash scripts/package-release-docker.sh [--version VERSION] [--bump LEVEL] [...]
#
# 所有 --version/--bump/--dry-run/--write-version/--force 参数
# 会直接转发给容器内的 scripts/package-release.sh。

PROJECT_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DOCKERFILE="${PROJECT_ROOT}/Dockerfile.release.glibc228"
IMAGE_TAG="lightai-release-glibc228:latest"
SUFFIX="glibc2.28"

# Collect all arguments to forward (always glibc2.28 for Docker builds).
FORWARD_ARGS=("--suffix" "${SUFFIX}" "--skip-build")
while [[ $# -gt 0 ]]; do
    case "$1" in
        --suffix) shift 2 ;;  # ignore caller's suffix, always glibc2.28
        *) FORWARD_ARGS+=("$1"); shift ;;
    esac
done

echo "=== Docker 工具链 glibc 2.28 构建环境 ==="
echo "  产物: Linux 二进制发布包 (tar.gz，非 Docker 镜像)"
echo ""

# ── 1. Build toolchain container ──
echo "[1/3] 构建 glibc 2.28 工具链容器镜像..."
docker build -t "${IMAGE_TAG}" -f "${DOCKERFILE}" "${PROJECT_ROOT}"

# ── 2. Compile + test + package inside container ──
echo "[2/3] 在容器内编译、测试并调用 package-release.sh..."

# Build the inner script with a quoted heredoc (no host-shell expansion),
# then pass the forwarding args as positional parameters via -- "$@".
# This avoids quoting/expansion issues with ${FORWARD_ARGS[@]} inside
# a double-quoted bash -c string.
INNER_SCRIPT=$(cat <<'INNEREOF'
set -euo pipefail
echo '=== Build environment ==='
gcc --version | head -1
rustc --version
node --version
npm --version
ldd --version | head -1
echo ''

echo '=== cargo build --release ==='
cargo build --workspace --release

echo ''
echo '=== cargo test --workspace ==='
cargo test --workspace

echo ''
echo '=== cargo clippy ==='
cargo clippy --workspace --all-targets --all-features -- -D warnings

echo ''
echo '=== web build ==='
cd web && npm ci && npm run build && cd ..

echo ''
echo '=== package ==='
bash scripts/package-release.sh "$@"
INNEREOF
)

docker run --rm \
    -v "${PROJECT_ROOT}:/build" \
    -v "${CARGO_HOME:-${HOME}/.cargo}/registry:/usr/local/cargo/registry" \
    "${IMAGE_TAG}" \
    bash -c "${INNER_SCRIPT}" -- "${FORWARD_ARGS[@]}"

# ── 3. Verify ──
# Determine VERSION from the release directory (find the latest one).
VERSION=$(cd "${PROJECT_ROOT}" && ls -d release/lightai-platform-*-linux-x86_64-${SUFFIX} 2>/dev/null | sort -V | tail -1 | sed 's|.*/lightai-platform-||;s|-linux-x86_64-.*||')
if [ -z "${VERSION}" ]; then
    echo "WARNING: could not determine version from release directory"
    VERSION="unknown"
fi

RELEASE_NAME="lightai-platform-${VERSION}-linux-x86_64-${SUFFIX}"
STAGING="${PROJECT_ROOT}/release/${RELEASE_NAME}"

echo "[3/3] Verifying outputs..."

if [ -f "${STAGING}/release-manifest.json" ]; then
    echo "  release-manifest.json: OK ($(jq '.managed_files | length' "${STAGING}/release-manifest.json") files tracked)"
else
    echo "  WARNING: release-manifest.json not found"
fi
if [ -f "${STAGING}/.release-state.json" ]; then
    echo "  .release-state.json: OK"
fi

echo "  ldd lightai-server:"
ldd "${STAGING}/bin/lightai-server" 2>&1 | grep -v linux-vdso || true
echo ""
echo "  ldd lightai-agent:"
ldd "${STAGING}/bin/lightai-agent" 2>&1 | grep -v linux-vdso || true

SERVER_GLIBC=$(strings "${STAGING}/bin/lightai-server" | grep '^GLIBC_' | sort -u)
AGENT_GLIBC=$(strings "${STAGING}/bin/lightai-agent" | grep '^GLIBC_' | sort -u)
ALL_GLIBC="${SERVER_GLIBC}
${AGENT_GLIBC}"
HIGHER_SYMS=$(echo "${ALL_GLIBC}" | grep -E 'GLIBC_2\.(29|[3-9][0-9]|[0-9]{3,})' || true)
if [ -n "${HIGHER_SYMS}" ]; then
    echo "ERROR: binaries contain GLIBC symbols newer than 2.28:"; echo "${HIGHER_SYMS}"; exit 1
fi

for bin in lightai-server lightai-agent; do
    if ldd "${STAGING}/bin/${bin}" 2>&1 | grep -qi 'libsqlite3'; then
        echo "ERROR: ${bin} depends on libsqlite3.so"; exit 1
    fi
done

echo "  GLIBC check: PASSED (max 2.28)"
echo "  libsqlite3 check: PASSED (not present)"
echo ""
echo "=== Docker 工具链构建的 Linux 二进制发布包 ==="
echo "  release/${RELEASE_NAME}.tar.gz"
echo ""
echo "To install on RHEL 8 / Rocky 8 / AlmaLinux 8:"
echo "  tar xzf release/${RELEASE_NAME}.tar.gz"
echo "  cd ${RELEASE_NAME}"
echo "  cat INSTALL.md"
