#!/usr/bin/env bash
# Rebuild the compact PlayStation title-name map from andshrew/PlayStation-Titles.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$ROOT/src-tauri/resources/playstation-titles"
PIN="${1:-}"

if [[ -z "$PIN" ]]; then
  PIN="$(gh api repos/andshrew/PlayStation-Titles/commits/main --jq .sha)"
fi

mkdir -p "$OUT_DIR"
curl -fsSL "https://raw.githubusercontent.com/andshrew/PlayStation-Titles/${PIN}/LICENSE" \
  -o "$OUT_DIR/LICENSE"

python3 - "$PIN" "$OUT_DIR" <<'PY'
import json
import sys
import urllib.request
from pathlib import Path

pin = sys.argv[1]
out_dir = Path(sys.argv[2])
prefer = {"UP": 0, "EP": 1, "JP": 2, "HP": 3, "IP": 4}
prefixes = ("PPSA", "CUSA", "PCSA", "CUSB", "CUSS", "PCSB", "PCSE")
best = {}

for name in ("PS5_Titles.json", "PS4_Titles.json"):
    url = f"https://raw.githubusercontent.com/andshrew/PlayStation-Titles/{pin}/Json/{name}"
    print(f"fetch {name}", flush=True)
    with urllib.request.urlopen(url) as resp:
        rows = json.load(resp)
    for row in rows:
        tid = (row.get("titleId") or "").strip()
        title = (row.get("name") or "").strip()
        if not tid or not title:
            continue
        base = tid.split("_", 1)[0].upper()
        if not base.startswith(prefixes):
            continue
        region = row.get("region") or "ZZ"
        score = prefer.get(region, 9)
        current = best.get(base)
        if current is None or score < current[0]:
            best[base] = (score, title)

payload = {
    "source": "https://github.com/andshrew/PlayStation-Titles",
    "commit": pin,
    "license": "MIT",
    "titles": {key: value[1] for key, value in sorted(best.items())},
}
path = out_dir / "title-names.json"
path.write_text(
    json.dumps(payload, ensure_ascii=False, separators=(",", ":")),
    encoding="utf-8",
)
(out_dir / "NOTICE.txt").write_text(
    "\n".join(
        [
            "PlayStation title names in title-names.json are derived from",
            "https://github.com/andshrew/PlayStation-Titles",
            f"pinned commit {pin}.",
            "",
            "That project is MIT licensed. See LICENSE in this folder.",
            "Copyright (c) 2022 andshrew",
            "",
            "Velocity keeps a compact title-id to display-name map for offline lookup.",
            "Game artwork is not included.",
            "",
        ]
    ),
    encoding="utf-8",
)
print(f"wrote {path} titles={len(payload['titles'])} bytes={path.stat().st_size}")
PY

echo "Pinned PlayStation-Titles @ ${PIN}"
