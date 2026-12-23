# Комиссия обмена Algebra Integral: fee() против beforeSwap (23.12.2026, решение 593, R-B)

Снято с публичных узлов (bsc-rpc.publicnode.com, base-rpc.publicnode.com), только чтение: `eth_call`, `eth_getCode`,
`eth_getStorageAt`, `eth_simulateV1`. Внутри блока все чтения — по его хешу; блоки одного файла разнесены не меньше чем
на 10 минут, пулы те же. Склейки разных блоков нет.

| Файл | Что | Блоки |
| --- | --- | --- |
| `bsc.json` | THENA V3, 10 пулов | 141034491, 141035969, 141037445 |
| `base.json` | Hydrex 10, Treble V4 6, QuickSwap V4 10, Thirdfy 3, Henjin 2, Kim 1 | 74215821, 74219191, 74222554 |
| `base_treble_spot.json` | Treble Spot, 10 пулов | 74216209, 74219537, 74222861 |
| `base_simulated.json` | Thirdfy 3, Henjin 2, Kim 1 — симуляция [beforeSwap, globalState] для всех 3 отправителей × 2 сумм × 2 сторон | 74220082, 74223408, 74226732 |
| `base_thirdfy_reads.json` | Thirdfy 3 — точные запросы чтения пула `pools/base_plugin_v1.rs` с ответами узла и котировка VirtualQuoter | 74221884 |
| `base_fee_events.json` | Последние события Fee(uint16) Thirdfy и Henjin (eth_getLogs) | в самих событиях |

Первые четыре — `scripts/record_algebra_plugin_fee.py` (сырые ответы — `*.raw.json.gz`), два последних —
`scripts/record_plugin_swap_fee.py` (ответы внутри файлов). Пулы — списки DEX у GeckoTerminal: до 10 на DEX, вместе с
простаивающими. DexSwap (BSC) — пулов не найдено. Квотер — `contracts/out/VirtualQuoter.bin-runtime` подменой кода.

- В `base.json` симуляция у Thirdfy — 2 сочетания из 12, у Henjin и Kim (Integral 1.0: ответ — один селектор, `error`
  хранит его) её нет: недостающее снято в `base_simulated.json`.
- Итог: fee() = beforeSwap у 49 пулов семи DEX и у двух пулов Thirdfy. Расходится один —
  0xb1467649433e83a83d94982840d70e83a2847716 (fee() меняется от блока к блоку, обмен — 14902, квотер до единицы = 14902).
- Проверка: `tests/plugin_swap_fee_593.rs`, `src/venues/bsc_dex/pools/plugin_swap_fee_tests.rs`; суммы — `SHA256SUMS`.
