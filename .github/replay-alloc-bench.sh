#!/usr/bin/env bash
# Файл: .github/replay-alloc-bench.sh
# Что делает: замер распределителя памяти cycle_replay (14.12.2026) на папке данных tests/replay_alloc_bench.rs:
#   1) профиль ДО (прежняя сборка 2ac03451f, встроенный malloc musl): perf stat / perf record (доли символов), снимки
#      стека eu-stack (сколько потоков в __lock/__unlock), strace -c;
#   2) таблица «сборка × потоки → время, user, sys, доля sys, переключения добровольные/вынужденные, пик RSS»;
#   3) cmp итогового файла каждой сборки и числа потоков с файлом прежней сборки на 1 потоке (BYTE-IDENTICAL);
#   4) --resume (обрыв kill -9 и досчёт) и --mem-limit с новым распределителем — тот же файл;
#   5) профиль и снимки стека ПОСЛЕ.
# Аргументы: папка данных, папка сборок (old, new-mi, new-sys, gnu-mi, gnu-sys, new-je — какие есть), список потоков.
# Суммы не выводятся: только время, счётчики и результат cmp.
# Кто вызывает: .github/workflows/replay-alloc-bench.yml.
set -uo pipefail
D=$1; B=$2; THREADS=${3:-"1 4 16 32 64 90"}
W=$(mktemp -d); REF="$W/ref.jsonl"
echo "ядер (nproc): $(nproc); lscpu:"; lscpu | grep -E 'Model name|^CPU\(s\)|Thread|Core|Socket' || true

# Один прогон. Аргументы: сборка, потоки, файл результата, доп. флаги. Печатает строку таблицы.
run() {
  local bin=$1 t=$2 out=$3; shift 3
  rm -f "$out"
  /usr/bin/time -v "$B/$bin" run --data "$D" --out "$out" --threads "$t" --part-points 64 "$@" \
    2> "$W/err" > /dev/null
  local rc=$?
  local el us sy vol inv rss
  el=$(sed -nE 's/.*Elapsed \(wall clock\) time.*: (.*)/\1/p' "$W/err")
  us=$(sed -nE 's/.*User time \(seconds\): (.*)/\1/p' "$W/err")
  sy=$(sed -nE 's/.*System time \(seconds\): (.*)/\1/p' "$W/err")
  vol=$(sed -nE 's/.*Voluntary context switches: (.*)/\1/p' "$W/err")
  inv=$(sed -nE 's/.*Involuntary context switches: (.*)/\1/p' "$W/err")
  rss=$(sed -nE 's/.*Maximum resident set size \(kbytes\): (.*)/\1/p' "$W/err")
  local pct; pct=$(awk -v u="$us" -v s="$sy" 'BEGIN{ if (u+s>0) printf "%.1f", 100*s/(u+s); else print "?" }')
  local same="нет эталона"
  if [ -f "$REF" ] && [ "$out" != "$REF" ]; then
    cmp -s "$REF" "$out" && same="BYTE-IDENTICAL" || same="ОТЛИЧАЕТСЯ"
  fi
  printf 'ROW | %-8s | %3s | %10s | %9s | %9s | %5s%% | %10s | %9s | %8s МБ | %s | rc=%s\n' \
    "$bin" "$t" "$el" "$us" "$sy" "$pct" "$vol" "$inv" "$((rss / 1024))" "$same" "$rc"
  grep -a "строк:" "$W/err" | tail -1 | sed 's/^/  итог: /' || true
}

# Профиль одной сборки на 16 потоках: perf stat, perf record (доли по символам), strace -c, снимки стека.
profile() {
  local bin=$1
  echo "=== ПРОФИЛЬ $bin, 16 потоков ==="
  if command -v perf > /dev/null; then
    perf stat -e task-clock,context-switches,cpu-migrations,page-faults,cycles:u,cycles:k \
      "$B/$bin" run --data "$D" --out "$W/p.jsonl" --threads 16 --part-points 64 2>&1 >/dev/null | grep -vE 'строк|прошло|^$' | tail -14
    perf record -q -F 499 -g -o "$W/perf.data" "$B/$bin" run --data "$D" --out "$W/p.jsonl" --threads 16 \
      --part-points 64 > /dev/null 2>&1
    echo "--- perf: самые горячие символы (self, без детей) ---"
    perf report -i "$W/perf.data" --no-children --sort sym --stdio 2> /dev/null | grep -E '^ +[0-9]' | head -25 || true
    echo "--- perf: доля ядра ([k]) и замка musl ---"
    perf report -i "$W/perf.data" --no-children --sort sym --stdio 2> /dev/null | grep -E '^ +[0-9]' |
      awk '{p=$1; sub("%","",p); if ($0 ~ /\[k\]/) k+=p; if ($0 ~ /__lock|__unlock|__wait|__wake/) l+=p}
           END{printf "ядро [k]: %.1f%%; __lock/__unlock/__wait/__wake: %.1f%%\n", k, l}'
    echo "--- perf (DWARF): кто вызывает memmove/memcpy и выделение памяти ---"
    perf record -q -F 199 --call-graph dwarf,16384 -o "$W/perf2.data" "$B/$bin" run --data "$D" \
      --out "$W/p.jsonl" --threads 4 --part-points 64 > /dev/null 2>&1
    perf report -i "$W/perf2.data" --no-children --sort sym -S memmove,memcpy,__libc_malloc_impl,__lock \
      -G --stdio 2> /dev/null | grep -vE '^$|^#' | cut -c1-200 | head -120 || true
  else
    echo "perf недоступен"
  fi
  if command -v strace > /dev/null; then
    echo "--- strace -c -f (системные вызовы) ---"
    strace -c -f -o "$W/strace" "$B/$bin" run --data "$D" --out "$W/p.jsonl" --threads 16 --part-points 64 \
      > /dev/null 2>&1
    head -14 "$W/strace"
  fi
  echo "--- снимки стека eu-stack (2 снимка, пауза 3 с) ---"
  "$B/$bin" run --data "$D" --out "$W/p.jsonl" --threads 16 --part-points 64 > /dev/null 2>&1 &
  local pid=$!
  sleep 4
  for k in 1 2; do
    if sudo eu-stack -p "$pid" > "$W/st$k" 2> "$W/st$k.err"; then
      local all lk
      all=$(grep -c '^TID' "$W/st$k")
      lk=$(awk '/^TID/{if (t) print f; t=1; f=0} /__lock|__unlock/{f=1} END{print f}' "$W/st$k" | grep -c 1)
      echo "снимок $k: потоков $all, из них в __lock/__unlock: $lk"
      awk '/^TID/{n=0; print; next} {n++; if (n<=4) print}' "$W/st$k" | head -60
    else
      echo "снимок $k: не снят: $(head -c 300 "$W/st$k.err")"
    fi
    sleep 3
  done
  wait "$pid"
}

echo "=== ЭТАЛОН: прежняя сборка (old), 1 поток ==="
run old 1 "$REF"
test -s "$REF" || { echo "::error::эталон не получен"; exit 1; }
profile old

echo "ROW | сборка   | пот | время      | user, с   | sys, с    | sys%   | добровол.  | вынужд.   | пик RSS     | cmp с эталоном"
for bin in old new-sys new-mi gnu-sys gnu-mi new-je; do
  [ -x "$B/$bin" ] || { echo "сборки $bin нет"; continue; }
  for t in $THREADS; do
    run "$bin" "$t" "$W/o.jsonl"
  done
done

profile new-mi

echo "=== --resume: обрыв kill -9 через 2 с и досчёт (new-mi, 16 потоков) ==="
CK="$W/ck"; rm -rf "$CK"
timeout -s KILL 2 "$B/new-mi" run --data "$D" --out "$W/r.jsonl" --threads 16 --part-points 64 \
  --checkpoint-dir "$CK" > /dev/null 2>&1
echo "частей записано до обрыва: $(ls "$CK" 2>/dev/null | grep -c '\.jsonl$')"
run new-mi 16 "$W/r.jsonl" --checkpoint-dir "$CK" --resume
for t in 4 90; do
  CK2="$W/ck$t"; rm -rf "$CK2"
  timeout -s KILL 3 "$B/new-mi" run --data "$D" --out "$W/r$t.jsonl" --threads "$t" --part-points 64 \
    --checkpoint-dir "$CK2" > /dev/null 2>&1
  run new-mi "$t" "$W/r$t.jsonl" --checkpoint-dir "$CK2" --resume
done

echo "=== --mem-limit 0.05 ГБ с mimalloc (16 потоков): прогон замедляется, не падает, файл тот же ==="
run new-mi 16 "$W/m.jsonl" --mem-limit 0.05
echo "=== без лимита, MIMALLOC_PURGE_DELAY=0 (возврат памяти ОС сразу) ==="
MIMALLOC_PURGE_DELAY=0 run new-mi 16 "$W/m2.jsonl"
true
