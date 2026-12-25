# Собирает тестовый бинарник: lib — библиотека, иначе набор tests/<имя>.rs. Путь — в $RUNNER_TEMP/bin.
set -euo pipefail
flags=(); [ "$MODE" = release ] && flags=(--release)
if [ "$1" = lib ]; then what=(--lib); kind=lib; name=arb; else what=(--test "$1"); kind=test; name=$1; fi
log="$RUNNER_TEMP/build.jsonl"
cargo --config "$RL" test --locked "${flags[@]}" "${what[@]}" --no-run -j 3 --message-format=json > "$log" || {
  jq -r 'select(.reason=="compiler-message" and .message.level=="error") | .message.rendered' "$log" | head -200
  exit 1
}
jq -r --arg k "$kind" --arg n "$name" 'select(.reason=="compiler-artifact" and .target.kind==[$k] and .target.name==$n and .profile.test) | .executable' "$log" | tail -1 > "$RUNNER_TEMP/bin"
test -x "$(cat "$RUNNER_TEMP/bin")"
cat "$RUNNER_TEMP/bin"
