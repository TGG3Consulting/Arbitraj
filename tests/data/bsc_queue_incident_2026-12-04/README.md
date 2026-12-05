# Записи инцидента 04.12.2026 22:40 UTC (BSC, сторона DEX) — фикстуры решения 496

Вырезки из выгрузки живого бота (собрана 04.12.2026 ~23:35 UTC, только чтение). Сумм прибыли нет.

| Файл | Что это | Источник |
|---|---|---|
| `channels.txt` | все записи журнала `send.*` за 22:38–22:50 (id записи, время, уровень, вид, текст) | выгрузка crash2/channels.txt, целиком |
| `txs.jsonl` | 69 хешей из записей журнала и ответы узла по каждому (`eth_getTransactionByHash`, `eth_getTransactionReceipt`) | выгрузка crash2/txs.jsonl, целиком |
| `send_settings.json` | значения `send.*` площадки bsc_dex и `channel.min_gas_price_gwei` каналов на момент инцидента | вырезка из crash2/settings.json («текущие_значения») |
| `f5_ladder.out.txt` | расчёт лестницы цены отмены финального аудита F-5 (раздел 3 — правило решения 496: ступени сверху вниз с округлением вниз) | scripts/audit5/f5_ladder.out.txt, целиком |

Кто читает: `src/venues/bsc_dex/send/ladder.rs` (тесты), `src/venues/bsc_dex/wallet/auto_release_hashes.rs` (тесты).
