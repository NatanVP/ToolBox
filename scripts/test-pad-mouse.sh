#!/usr/bin/env bash
# Exercita o controle-mouse com uinput e um leitor exclusivo da saída. Sem compositor ou Handy.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
export CARGO_PROFILE_DEV_DEBUG=${CARGO_PROFILE_DEV_DEBUG:-line-tables-only}
bash scripts/check-input-fixture-guard.sh
cargo build -p toolbox-linux --example pad_mouse_live
bash scripts/check-input-fixture-guard.sh
export TOOLBOX_PAD_MOUSE_TEST_NAME="ToolBox Pad Mouse Test $$-$RANDOM"
export TOOLBOX_PAD_ONLY_NAME="$TOOLBOX_PAD_MOUSE_TEST_NAME"
ulimit -c 0
timeout --kill-after=2 25 "${CARGO_TARGET_DIR:-target}/debug/examples/pad_mouse_live"
