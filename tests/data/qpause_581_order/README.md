# Запись решения 581 (Б1) — чтения загрузчиков на двух блоках (Ethereum)

Фоновый блок N и блок перед сделкой H = N + 4, только чтение. Скрипт — `rec_order.py` (+ `node.py`, `order_kinds.py`; `rpc.py`,
`croc.py`, `croc_census.py` — из соседних папок). Записано 23.12.2026, sha256 — `sha256.txt`.

Узел всех записей — архивный https://eth-mainnet.public.blastapi.io.

- `order_live_26693769_26693773.json.gz` — YieldBasis cryptopool v2.1.0d (рынок 3), v3.0.0
  (рынок 7), VirtualPool (рынок 3); LLAMMA v1 (0x8eed…f0c8), 0.3.7 (0x136e…a696), V2 (0xbf6f…7442).
- `order_ambient_26584860_26584864.json.gz` — Ambient ETH/USDC, poolIdx 420: обмен ещё идёт. В том же файле `stops` — только
  чтения привязки рынка на 26 584 873 (включён безопасный режим) и 26 588 797 (безопасный режим снят, обработчики обмена сняты раньше, на 26 588 706).
- `order_fluid_25928915_25928919.json.gz` — обе пары Fluid DEX Lite.

В файле: `cases` — пулы; `blocks` — по номеру блока заголовок, `calls` (контракт → данные → ответ, null — откат; вызовы из
Multicall3 записаны по одному, раскладка по пачкам — дело теста) и `storage`; `code` — код контрактов (на N и H один).
Суммы лесенок — dex.pmm_ladder_usd из config/first_run_dex.json в расчётной монете, продажа — по выходам покупки.

`stat_order.py` — как часто формула фона не собирается перед сделкой (архивный узел, итог — DECISIONS 581 п. 9).

Тесты — tests/qpause_581_order.rs, tests/qpause_581_fit.rs.
