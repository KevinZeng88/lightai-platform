#!/usr/bin/env bash
set -euo pipefail

# ── package-patch-docker.sh ──
# Docker 工具链包装器：在 Rocky Linux 8 容器内编译并调用
# scripts/package-patch.sh 生成累积更新包。
#
# Docker 只是 glibc 2.28 构建环境；产物是 tar.gz，不是 Docker 镜像。
# 所有核心逻辑由 scripts/package-patch.sh 实现，本脚本仅负责启动容器
# 并转发参数。
#
# Usage:
#   bash scripts/package-patch-docker.sh --from-release DIR [--version V | --bump L]
#
# Requires: docker

PROJECT_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DOCKERFILE="${PROJECT_ROOT}/Dockerfile.release.glibc228"
IMAGE_TAG="lightai-release-glibc228:latest"
SUFFIX="glibc2.28"

# Collect all arguments to forward (override suffix to glibc2.28, skip build
# since the container already ran cargo build + web build).
FORWARD_ARGS=("--suffix" "${SUFFIX}" "--skip-build")
HAS_FROM="false"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --suffix) shift 2 ;;  # ignore caller's suffix, always use glibc2.28
        --from-release) FORWARD_ARGS+=("$1" "${2:-}"); HAS_FROM="true"; shift 2 ;;
        *) FORWARD_ARGS+=("$1"); shift ;;
    esac
done

if [ "${HAS_FROM}" != "true" ]; then
    echo "ERROR: --from-release is required" >&2; exit 1
fi

echo "=== Docker 工具链累积更新包构建 ==="
echo "  产物: Linux 二进制累积更新包 (tar.gz，非 Docker 镜像)"
echo "  所有核心逻辑由 scripts/package-patch.sh 实现"
echo ""

# ── 1. Build toolchain container ──
echo "[1/3] 构建 glibc 2.28 工具链容器镜像..."
docker build -t "${IMAGE_TAG}" -f "${DOCKERFILE}" "${PROJECT_ROOT}"

# ── 2. Compile + generate update inside container ──
echo "[2/3] 在容器内编译并调用 scripts/package-patch.sh..."

# Use a quoted heredoc so the host shell does NOT expand anything inside.
# Pass forwarding args as positional parameters via -- "$@".
INNER_SCRIPT=$(cat <<'INNEREOF'
set -euo pipefail
echo '=== Build environment ==='
gcc --version | head -1
rustc --version
node --version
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
echo '=== cumulative update package ==='
bash scripts/package-patch.sh "$@"
INNEREOF
)

docker run --rm \
    -v "${PROJECT_ROOT}:/build" \
    -v "${CARGO_HOME:-${HOME}/.cargo}/registry:/usr/local/cargo/registry" \
    "${IMAGE_TAG}" \
    bash -c "${INNER_SCRIPT}" -- "${FORWARD_ARGS[@]}"

# ── 3. Done ──
echo "[3/3] Done."
echo ""
echo "=== Docker 工具链构建的累积更新包 ==="
echo "  (产物由 scripts/package-patch.sh 输出，见上方日志)"
