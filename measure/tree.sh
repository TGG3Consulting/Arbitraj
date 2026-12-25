# Готовит дерево замера: new — ветка как есть; nopat — без правки patience_scope.rs; base — 69688df71; live — 6966b1d9f. Файлы замера одни.
set -euo pipefail
keep="$RUNNER_TEMP/keep"
mkdir -p "$keep" out
cp -r measure "$keep/"
cp src/core/stack_depth.rs src/core/closed_test_venue.rs src/core/sale_depth_tests.rs tests/private_stack_670.rs "$keep/"
mods() { printf '\n#[cfg(test)]\nmod %s;\n' "$1" >> src/core/mod.rs; }
case "$TREE" in
  nopat) git checkout -q 69688df71 -- src/core/patience_scope.rs ;;
  base)
    git checkout -q -f 69688df71
    cp "$keep/stack_depth.rs" "$keep/closed_test_venue.rs" "$keep/sale_depth_tests.rs" src/core/
    cp "$keep/private_stack_670.rs" tests/
    mods stack_depth; mods sale_depth_tests ;;
  live)
    git checkout -q -f 6966b1d9f
    cp "$keep/stack_depth.rs" src/core/
    mods stack_depth ;;
esac
[ -d measure ] || cp -r "$keep/measure" .
cp measure/live_depth.rs src/core/live_depth.rs
mods live_depth
# Стек потока отправки — из ARB_V: подбор наименьшего (measure/least.sh).
v='std::env::var("ARB_V").ok().and_then(|s| s.parse().ok()).unwrap_or(2 * 1024 * 1024)'
sed -i "s/\.thread_stack_size(2 \* 1024 \* 1024)/.thread_stack_size($v)/" src/venues/bsc_dex/exec/variant_send_replay_tests.rs
sed -i "s/\.thread_stack_size(stack_size)/.thread_stack_size(std::env::var(\"ARB_V\").ok().and_then(|s| s.parse().ok()).unwrap_or(stack_size))/" src/venues/bsc_dex/venue_stack_tests.rs
grep -c ARB_V src/venues/bsc_dex/exec/variant_send_replay_tests.rs src/venues/bsc_dex/venue_stack_tests.rs
git log --oneline -1
git status --short | head -30
