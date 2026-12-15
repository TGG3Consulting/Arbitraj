#!/usr/bin/env bash
# Файл: .github/replay-hot-bench.sh
# Что делает: замер горячего пути cycle_replay (15.12.2026) на папке данных tests/replay_alloc_bench.rs:
#   1) эталон — base (651bc060c), 1 поток;
#   2) таблица «сборка × потоки → время, user, sys, пик RSS, cmp с эталоном»;
#   3) обрыв kill -9 и --resume с контрольной точкой внутри окна (--ckpt-minutes 0.01) на 1/4/16/90 потоках — cmp;
#   4) perf новой сборки (newdbg, line-tables-only): доли символов self и children; отдельно — доли кода бота
#      (Quote::clone, to_dec, Book::change/apply), serde_json, разбора кадра.
# Аргументы: папка данных, папка сборок (base, new, newdbg), список потоков. Суммы не выводятся.
# Кто вызывает: .github/workflows/replay-hot-bench.yml.
set -uo pipefail
D=$1; B=$2; THREADS=${3:-"1 4 16 90"}
W=$(mktemp -d); REF="$W/ref.jsonl"
echo "ядер (nproc): $(nproc)"

run() {
  local bin=$1 t=$2 out=$3; shift 3
  rm -f "$out"
  /usr/bin/time -v "$B/$bin" run --data "$D" --out "$out" --threads "$t" --part-points 64 "$@" \
    2> "$W/err" > /dev/null
  local rc=$? el us sy rss same="нет эталона"
  el=$(sed -nE 's/.*Elapsed \(wall clock\) time.*: (.*)/\1/p' "$W/err")
  us=$(sed -nE 's/.*User time \(seconds\): (.*)/\1/p' "$W/err")
  sy=$(sed -nE 's/.*System time \(seconds\): (.*)/\1/p' "$W/err")
  rss=$(sed -nE 's/.*Maximum resident set size \(kbytes\): (.*)/\1/p' "$W/err")
  if [ -f "$REF" ] && [ "$out" != "$REF" ]; then
    cmp -s "$REF" "$out" && same="BYTE-IDENTICAL" || same="ОТЛИЧАЕТСЯ"
  fi
  printf 'ROW | %-6s | %3s | %10s | %9s | %9s | %8s МБ | %s | rc=%s %s\n' \
    "$bin" "$t" "$el" "$us" "$sy" "$((rss / 1024))" "$same" "$rc" "$*"
  grep -a "пересборок" "$W/err" | tail -1 | cut -c1-400 | sed 's/^/  прогресс: /' || true
}

echo "=== ЭТАЛОН: base 651bc060c, 1 поток ==="
run base 1 "$REF"
test -s "$REF" || { echo "::error::эталон не получен"; exit 1; }
echo "ROW | сборка | пот | время      | user, с   | sys, с    | пик RSS     | cmp с эталоном"
for bin in base new; do
  for t in $THREADS; do run "$bin" "$t" "$W/o.jsonl"; done
done

echo "=== обрыв kill -9 и --resume, контрольная точка внутри окна каждые 0.6 с ==="
for t in $THREADS; do
  CK="$W/ck$t"; rm -rf "$CK"
  timeout -s KILL 4 "$B/new" run --data "$D" --out "$W/r$t.jsonl" --threads "$t" --part-points 64 \
    --checkpoint-dir "$CK" --ckpt-minutes 0.01 > /dev/null 2>&1
  echo "потоков $t: частей до обрыва $(ls "$CK" | grep -c '\.jsonl$'), снимков окна $(ls "$CK" | grep -c '\.walk\.json$'), \
готово источников $(ls "$CK" | grep -c '\.done$')"
  for f in "$CK"/*.walk.json; do [ -f "$f" ] && echo "  снимок $(basename "$f"): следующая точка $(grep -o '"j":[0-9]*' "$f")"; done
  run new "$t" "$W/r$t.jsonl" --checkpoint-dir "$CK" --resume --ckpt-minutes 0.01
done

echo "=== perf новой сборки (newdbg), 16 потоков ==="
if command -v perf > /dev/null; then
  perf record -q -F 499 -g -o "$W/perf.data" "$B/newdbg" run --data "$D" --out "$W/p.jsonl" --threads 16 \
    --part-points 64 > /dev/null 2>&1
  echo "--- self (без детей), верх 30 ---"
  perf report -i "$W/perf.data" --no-children --sort sym --stdio 2> /dev/null | grep -E '^ +[0-9]' | head -30
  echo "--- children (с вызванными): код бота и разбор ---"
  perf report -i "$W/perf.data" --children --sort sym --stdio 2> /dev/null | grep -E '^ +[0-9]' |
    grep -E 'Quote.*clone|to_dec|window_book.*Book.*(change|apply|put)|serde_json|tap_fast|window_at|win_walk|win_ck|eval::one|decode|prost|book_state|book_walk' | head -40
else
  echo "perf недоступен"
fi
true
