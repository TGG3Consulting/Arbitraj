# Записи инцидента 04.12.2026 22:40 UTC (BSC, сторона DEX) — фикстуры решения 496

Вырезки из выгрузки живого бота (собрана 04.12.2026 ~23:35 UTC, только чтение). Денежных итогов сделок нет.

| Файл | Что это | Источник |
|---|---|---|
| `channels.txt` | все записи журнала `send.*` за 22:38–22:50 (id записи, время, уровень, вид, текст) | выгрузка crash2/channels.txt, целиком |
| `txs.jsonl` | 69 хешей из записей журнала и ответы узла по каждому (`eth_getTransactionByHash`, `eth_getTransactionReceipt`) | выгрузка crash2/txs.jsonl, целиком |
| `send_settings.json` | значения `send.*` площадки bsc_dex и `channel.min_gas_price_gwei` каналов на момент инцидента | вырезка из crash2/settings.json («текущие_значения») |
| `channel_rejects.jsonl` | 11 записей `send.channel_rejected` (id, вид, текст): crash1 id 26403523, 26403226, 26470048, 26444957, 26445064, 26366481, 26374276, 26442667, 26400626; crash2/journal_before id 24605533, 23485467 | вырезка из crash1/journal.jsonl и crash2/journal_before.jsonl (spec-K-v8 К-8) |
| `core_op_errors.jsonl` | восемь записей журнала `core.op_error` (id 26405201, 26406171, 26406173, 26453770, 26463282, 26465278, 26544894, 26441904 — approve покупки NotIncluded, добавлена в проходе 2): ошибка шлюза целиком — код, факт транзакции, «чем найти» | вырезка из выгрузки crash1/journal.jsonl по id |
| `bingx_100410.jsonl` | три записи журнала с текстом ответа BingX 100410 (id 26428040 и 26546103 — с меткой разблокировки, 26462316 — «rate limited» без метки); сырые тела ответов не записаны | вырезка из выгрузки crash1/journal.jsonl по id |
| `f5_ladder.out.txt` | расчёт лестницы цены отмены финального аудита F-5 (раздел 3 — правило решения 496: ступени сверху вниз с округлением вниз) | scripts/audit5/f5_ladder.out.txt, целиком |

Кто читает: `src/venues/bsc_dex/send/ladder_tests.rs`, `src/venues/bsc_dex/wallet/auto_release_hashes_tests.rs`, `tests/bsc_dex_queue.rs`, `tests/core_wallet_pause.rs`.
| `router_graph.jsonl` | 600 записей `dex.router_graph` (id, площадка, тикер, текст) — первые по порядку в crash1/journal.jsonl с текстом не длиннее 600 символов (длинные пропущены ради размера) | вырезка из crash1/journal.jsonl (решение 497 Q9) |
| `eth_morning_refusals.jsonl` | 12 записей `core.op_error` сделки 20261204070008581ETH (QuoteMismatch, граница 1547.43781834) | вырезка из crash2/journal_before.jsonl (решение 497 Q4) |
| `our_txs_5497.jsonl` | транзакция 0x1c4c90bb…, занявшая nonce 5497 кошелька w1 в блоке 137465618 | вырезка из crash3/our_txs.jsonl (решение 497 Q1) |
| `base_txs_nonce70_51.json` | Base, кошелёк w2, nonce 70 (сделка 20261205172234826IMO): исходная и отмены 1–2 узлу неизвестны, отмена 3 — транзакция и квитанция (блок 66505216); nonce latest = 71 (README выгрузки) | копия regress/r1/regress/base_txs_nonce70_51.json (решение 497, VERIFY-gpt-imo.md) |
| `ladder_v8.out.txt`, `final_term.out.txt` | вывод расчётов спецификации spec-Q-v12 §2.1.3 / §5 (scripts/v8q/ladder_v8.out, final_term.out): таблица сроков лестницы с финальной отменой; записанные времена шагов трекера 5497 и 7851 | копии scripts/v8q/*.out (решение 497 R1) |
