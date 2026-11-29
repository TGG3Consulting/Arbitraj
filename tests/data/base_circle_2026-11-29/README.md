# Круг Base — живые записи бирж 28–29.11.2026 (обрезаны до нужного)

Источник: сырые ответы живого бота (raw, сборка cb03daa5e), выгрузка «base-exchange-raw-20261129» серверного ИИ,
переданная арбитром. Ключей и подписей нет (проверено выгрузкой; query-строки в «c» убраны). Формат записи:
`{c: путь запроса, t: мс UTC запроса, m: ответ}`; в файлах с «m»-массивом ответ разобран и обрезан до нужных записей,
в файлах с «m»-строкой — как есть.

| Файл | Что | Обрезка |
|---|---|---|
| mexc_capital_withdraw_moew.json | POST /api/v3/capital/withdraw — создание вывода MOEW (id b41f46c9…) | как есть |
| mexc_withdraw_history_moew.json | GET /api/v3/capital/withdraw/history — запись этого вывода, по одной на статус 3, 5, 7 | из 611 записей ответа — одна |
| mexc_deposit_address_usdc_base.json | GET /api/v3/capital/deposit/address — USDC / BASE | как есть |
| mexc_deposit_hisrec_usdc_base_pending.json | GET /api/v3/capital/deposit/hisrec — депозит USDC-BASE сделки MOEW, статусы 4 и 9 (статус 5 — tests/data/mexc_2026-11-29) | по одной на статус |
| bybit_withdraw_create_131002.json | POST /v5/asset/withdraw/create — отказ 131002 по KOR | как есть |
| gate_withdraw_status_usdc.json | GET /wallet/withdraw_status — запись USDC (комиссии по сетям, BASEEVM) | из 1974 монет — USDC |
| gate_deposit_address_baseevm.json | GET /wallet/deposit_address — адреса по сетям, есть BASEEVM | первая запись |

По binance, bitget, htx, kucoin, poloniex, xt операций в сети Base за 28–29.11 не было (записей нет).
Используется: src/venues/mexc/base_circle_tests.rs, src/venues/bybit/withdraw_address.rs (тест 131002),
tests/base_circle_gate_2026_11_29.rs.
