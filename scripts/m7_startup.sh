#!/usr/bin/env bash
# M7 启动基线（可复跑）：跑 N 次截图模式，从应用日志抽「首帧 / 首图」并给中位数。
#
# 用法：scripts/m7_startup.sh [次数=5] [数据目录=.appdata]
#       BIN=./target/release/OpenPicasa scripts/m7_startup.sh 3
#
# 为什么用截图模式：warmup 帧后自动关窗，不用人工退出；
# 时间戳来自应用自身 OPENPICASA_PERF=1 打点，不依赖外部 profiler。
# 注意：每轮先跑一次热身，避免第一次的文件缓存/字体缓存污染。
set -euo pipefail
cd "$(dirname "$0")/.."

RUNS=${1:-5}
DATA=${2:-$PWD/.appdata}
BIN=${BIN:-./target/release/OpenPicasa}
LOG="$DATA/Logs/app.openpicasa/openpicasa.log"

[[ -x "$BIN" ]] || { echo "找不到可执行文件：$BIN" >&2; exit 1; }
[[ -d "$DATA" ]] || { echo "找不到数据目录：$DATA" >&2; exit 1; }
mkdir -p "$DATA/Logs/app.openpicasa"

FF=$(mktemp -t m7-ff); FP=$(mktemp -t m7-fp); trap 'rm -f "$FF" "$FP"' EXIT

: > "$LOG"
OPENPICASA_PERF=1 OPENPICASA_DATA_DIR="$DATA" \
  OPENPICASA_SCREENSHOT=/tmp/m7-startup-warm.png OPENPICASA_SCREENSHOT_WARMUP=120 \
  "$BIN" >/dev/null 2>&1 || true

printf 'run\tfirst_frame_ms\tfirst_photo_ms\n'
for i in $(seq 1 "$RUNS"); do
  : > "$LOG"
  OPENPICASA_PERF=1 OPENPICASA_DATA_DIR="$DATA" \
    OPENPICASA_SCREENSHOT="/tmp/m7-startup-$i.png" \
    OPENPICASA_SCREENSHOT_WARMUP=120 \
    "$BIN" >/dev/null 2>&1 || true
  ff=$(grep -o '首帧 ms=[0-9]*' "$LOG" | head -1 | cut -d= -f2 || true)
  fp=$(grep -o '首图上屏 ms=[0-9]*' "$LOG" | head -1 | cut -d= -f2 || true)
  printf '%s\t%s\t%s\n' "$i" "${ff:-NA}" "${fp:-NA}"
  [[ -n "$ff" ]] && echo "$ff" >> "$FF"
  [[ -n "$fp" ]] && echo "$fp" >> "$FP"
done

median() {
  local f=$1 n
  n=$(wc -l < "$f" | tr -d ' ')
  [[ "$n" -eq 0 ]] && { echo NA; return; }
  sort -n "$f" | awk -v n="$n" '{a[NR]=$1} END{if(n%2) printf "%.0f", a[(n+1)/2]; else printf "%.0f", (a[n/2]+a[n/2+1])/2}'
}

echo "---"
echo "中位 首帧 $(median "$FF") ms · 首图 $(median "$FP") ms"
