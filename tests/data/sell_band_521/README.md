# tests/data/sell_band_521 — решение 521 (коридор продажи на ручных кнопках)

Вырезано из записи бота HTX 12.12.2026 (`/home/claude/untrusted/htx_polo/htx_polo_2026-12-12/`, недоверенные файлы —
взяты только нужные строки, без изменений тела ответа):

| Файл | Откуда | Что |
|---|---|---|
| `htx_market_symbols.json` | raw_htx.jsonl, первый ответ `GET /v1/settings/common/market-symbols` с 4stockusdt и mcrtusdt (2026-12-11 19:17:14 UTC) | slmgt, msormlt пар |
| `htx_sell_reject_mcrt.json` | raw_htx.jsonl, ответ `POST /v1/order/orders/place` 2026-12-12 02:24:56 UTC | «Sell price cannot be lower than 0.0000615 USDT» (сделка 20261212022431538MCRT; в журнале бота у той же сделки биржа bid 0.000082 — 0.000082 × slmgt 0.75 = 0.0000615) |
| `htx_sell_reject_4stock.json` | raw_htx.jsonl, первый отказ «0.00116» (2026-12-12 04:50:37 UTC) | граница продажи 4STOCK |
| `htx_depth_4stock.json` | depth_htx.jsonl, `GET /market/depth` 4stockusdt | стакан для прохода кнопки |
| `trade_path_sha256.txt` | `git show b9027b521:<файл> \| sha256sum` (шаг 0а переноса, 8b99b8d35); строки 528 — объекты вершины шага «Перенос 528», строки 561 — «Перенос 561» | хэши 51 файла пути сделки (правило — шапка tests/sell_band_guard_521.rs; с релизом 528 — 55) на базе линии 1218: сторож tests/sell_band_guard_521.rs — они не меняются |

Перенос в линию 1218: база списка — b9027b521 (шаг 0а); строки хэшей меняются только в коммитах «Перенос 528» и «Перенос 561» (план переноса, раздел 10; Н8). Решение 561, Р8 — `costs_source.rs` и `precheck_dex_sell.rs` (объём «впереди» докупки в единицах B, `ride_quote::sell_ahead` стал `Result`). Решение 666 (разрешение владельца 25.12.2026) — `costs_source.rs`, только `Live::fillable`. Решение 738 (разрешение владельца
28.12.2026) — `costs_source.rs`, только `Live::ret`, и `costs_withdraw.rs`, `top_up_return`.

Тесты: tests/sell_band_521.rs, tests/sell_band_guard_521.rs.
