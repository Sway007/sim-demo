#!/usr/bin/env bash
# Build rust/assets/fonts/NotoSansSC-UI.ttf: Noto Sans SC (SIL OFL 1.1) at weight 500, subset to
# printable ASCII + every non-ASCII character in rust/src/bin/ocean-aces.rs (the game UI).
# Re-run after adding new Chinese UI text.  Requires: pip install fonttools
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC_FONT="${1:-}"
if [[ -z "$SRC_FONT" ]]; then
  SRC_FONT="$(mktemp -d)/NotoSansSC.ttf"
  curl -fsSL -o "$SRC_FONT" "https://raw.githubusercontent.com/google/fonts/main/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf"
fi
TMP="$(mktemp -d)"
python3 - "$TMP/text.txt" "$ROOT/rust/src/bin/ocean-aces.rs" <<'PY'
import sys
src = "".join(open(f, encoding="utf-8").read() for f in sys.argv[2:])
chars = {c for c in src if ord(c) > 0x7e} | {chr(c) for c in range(0x20, 0x7f)}
open(sys.argv[1], "w", encoding="utf-8").write("".join(sorted(chars)))
PY
fonttools varLib.instancer "$SRC_FONT" wght=500 -o "$TMP/static.ttf" -q
pyftsubset "$TMP/static.ttf" --text-file="$TMP/text.txt" --layout-features='*' \
  --no-hinting --output-file="$ROOT/rust/assets/fonts/NotoSansSC-UI.ttf"
ls -l "$ROOT/rust/assets/fonts/NotoSansSC-UI.ttf"
