# credit_race_2026-12-11 — выгрузка сервера 11.12.2026 для решения 516 (в линии 1218 — решение 575)

Источник: сервер бота 11.12.2026 (выгрузка судьи; секретов нет — проверено grep). Обрезано до строк, которые читают
тесты (полная выгрузка — 2,2 МБ журнала — не в репозитории).

| Файл | Что | Формат | Кто читает |
|---|---|---|---|
| `journal.jsonl` | строки журнала бота: core.credit_event QNTB‑1 (id 36376395, 14:31:20.188) и QNTB‑2 (36376740, 14:31:36.867); core.transfer_sent QNTB‑1 (36376715); core.transfer_credited QNTB‑1 (36376716, «статус депозита») и QNTB‑2 (36376848, «по блокчейну») | запись журнала как в базе (id, at, level, kind, venue, message, data, repeats, last_at) | tests/core_credit_race.rs |
| `binance_withdraw_history.jsonl` | сырые ответы GET /sapi/v1/capital/withdraw/history (raw_log Binance, распакован) с записями QNTB, 14:31:06–14:32:06; очередь 6 с | c — канал, m — тело ответа (строка JSON), t — время получения (мс эпохи), t_utc | tests/core_credit_race.rs, src/core/transfer_chain_hash_tests.rs |
| `bsc_dex_receipts.jsonl` | квитанции BSC со своего узла (logs_raw убраны): приходы QNTB‑1 (0x0696…) и QNTB‑2 (0xb779…) на адрес вывода; 0xd6eb… — перевод 11.12 14:52:22 на другой адрес (тест 5: квитанция не подтверждает приход) | объект на строку | tests/credit_race_common (receipt, Replay deposit_status), src/core/transfer_chain_hash_tests.rs |
| `bingx_account.jsonl` | кадры ACCOUNT_UPDATE потока аккаунта BingX 14:52:03–14:52:04 (SHOPINX): m = ASSET_TRANSFER ×2, ORDER ×2, DEPOSIT нет (пинги убраны) | c, m (кадр), t, t_utc | tests/core_credit_seen_575.rs (было core_credit_seen_516.rs) |
| `settings.json` | значения настроек на 11.12: venue.withdraw_history_min_ms [binance] 6000, venue.status_poll_ms [binance] 2000, transfer.credit_by_chain [bsc_dex] да, transfer.credit_amount_tolerance_pct [bsc_dex] 1, transfer.max_time_s [bsc_dex] 1200 | name, scope, value, updated_at | все тесты 516 (575) |
