#!/bin/bash
# cargo sob o cadeado e o teto de 8G (a regra da casa): o primeiro cadeado livre entre os dois de
# kalango-cargo-test (/tmp/kalango-cargo.lock e /tmp/kalango-cargo-2.lock), com sccache e destino persistente.
# Uso: scripts/cargo-limitado.sh build -p know-app   (qualquer argumento do cargo)
set -u
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/kalango-targets/kalango-mind-app}"
export RUSTC_WRAPPER="${RUSTC_WRAPPER:-sccache}"
lock=/tmp/kalango-cargo.lock
flock -n "$lock" true 2>/dev/null || lock=/tmp/kalango-cargo-2.lock
exec flock -o "$lock" "$HOME/.local/bin/kalango-limitado" --max 8G nice -n 10 cargo "$@"
