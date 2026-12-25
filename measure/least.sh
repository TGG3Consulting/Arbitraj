# Наименьший стек рабочего потока (шаг 16 КиБ), при котором проходит тест отправки: повтор записанного обмена до отправки и ранние отказы.
set -uo pipefail
bin=$1
{ echo venues::bsc_dex::exec::variant_send::tests::replay::final_admission_to_channel_post; "$bin" --list venue_stack_tests | sed -n 's/: test$//p'; } |
while read -r t; do
  if ! timeout 120 "$bin" --exact "$t" < /dev/null > "out/least-last.txt" 2>&1; then echo "АДАПТЕР|$t|не проходит и на 2 МиБ" | tee -a "out/$TREE-adapter.txt"; tail -5 out/least-last.txt; continue; fi
  lo=0; hi=256
  while [ $((hi - lo)) -gt 1 ]; do
    mid=$(((lo + hi) / 2))
    if ARB_V=$((mid * 16384)) timeout 120 "$bin" --exact "$t" < /dev/null > /dev/null 2>&1; then hi=$mid; else lo=$mid; fi
  done
  echo "АДАПТЕР|$t|$((hi * 16)) КиБ" | tee -a "out/$TREE-adapter.txt"
done
exit 0
