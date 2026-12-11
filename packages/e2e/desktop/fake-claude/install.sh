#!/usr/bin/env bash
# 가짜 claude 를 <bin 폴더>/claude 로 깐다 — 시험 전용(CI 의 데스크톱 E2E).
# 러너는 오퍼레이터의 로그인 셸 PATH 에서 claude 를 찾고 하네스 env 를 허용 목록으로 거른다(turn_env.rs).
# 그래서 node 와 스크립트를 절대 경로로 박은 심을 로그인 PATH 에 있는 폴더(/usr/local/bin 등)에 둔다.
set -euo pipefail
bin_dir="${1:?usage: install.sh <bin dir>}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
node_bin="$(command -v node)"
mkdir -p "$bin_dir"
cat > "$bin_dir/claude" <<SHIM
#!/bin/sh
# harkroom E2E fake claude — not the real Claude Code. See packages/e2e/desktop/fake-claude/.
exec "$node_bin" "$here/fake-claude.mjs" "\$@"
SHIM
chmod 755 "$bin_dir/claude"
"$bin_dir/claude" --version
