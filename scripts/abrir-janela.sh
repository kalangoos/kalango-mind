#!/usr/bin/env bash
# Abre o Kalango Mind na tela da pessoa, com um serviço de teste e o corpus INVENTADO (nunca o home real).
# Uso: scripts/abrir-janela.sh [vazio|dados]   (padrão: dados)   Fecha o serviço ao fechar a janela.
set -u
ALVO="${CARGO_TARGET_DIR:-$HOME/.cache/kalango-targets/kalango-mind-app-v2}/debug"
AQUI="$(cd "$(dirname "$0")/.." && pwd)"
BASE="$HOME/.cache/kalango-mind-demo"; rm -rf "$BASE"; mkdir -p "$BASE/r" "$BASE/d" "$BASE/s"; chmod 700 "$BASE" "$BASE/r"
export HOME_REAL="$HOME" XDG_RUNTIME_DIR="$BASE/r" XDG_DATA_HOME="$BASE/d" XDG_STATE_HOME="$BASE/s" \
  KALANGO_KNOWD_WATCH=0 KALANGO_KNOWD_IDLE_SECS=3600 KALANGO_MIND_KNOWD="$ALVO/kalango-knowd" LANG=pt_BR.UTF-8 LANGUAGE=pt_BR
"$ALVO/kalango-mind" init --vault "$BASE/cofre" >/dev/null
[ "${1:-dados}" = dados ] && "$ALVO/kalango-mind" vault import "$AQUI/testes/corpus-cofre" >/dev/null
"$ALVO/kalango-knowd" >/dev/null 2>&1 & KP=$!
for _ in $(seq 1 50); do [ -S "$BASE/r/kalango/know.sock" ] && break; sleep 0.1; done
"$ALVO/kalango-mind-app"; kill $KP 2>/dev/null; echo "Mind fechado; serviço de teste parado."
