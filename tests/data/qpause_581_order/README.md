# Запись решения 581 (Б1) — чтения загрузчиков на двух блоках (Ethereum)

Фоновый блок N и блок перед сделкой H = N + 4, только чтение. Скрипт — `rec_order.py` (+ `node.py`, `order_kinds.py`; `rpc.py`,
`croc.py`, `croc_census.py` — из соседних папок). Записано 23.12.2026, sha256 — `sha256.txt`.

- `order_live_26693769_26693773.json.gz` — https://ethereum-rpc.publicnode.com: YieldBasis cryptopool v2.1.0d (рынок 3), v3.0.0
  (рынок 7), VirtualPool (рынок 3); LLAMMA v1 (0x8eed…f0c8), 0.3.7 (0x136e…a696), V2 (0xbf6f…7442); Ambient ETH/USDC 420.
- `order_fluid_25928915_25928919.json.gz` — архивный узел https://eth-mainnet.public.blastapi.io: обе пары Fluid DEX Lite.

В файле: `cases` — пулы; `blocks` — по номеру блока заголовок, `calls` (контракт → данные → ответ, null — откат; вызовы из
Multicall3 записаны по одному, раскладка по пачкам — дело теста) и `storage`; `code` — код контрактов (на N и H один).
Суммы лесенок — dex.pmm_ladder_usd из config/first_run_dex.json в расчётной монете, продажа — по выходам покупки.

Тест — tests/qpause_581_order.rs.
