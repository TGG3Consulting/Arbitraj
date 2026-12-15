# План: боты-сети, валюта сети, удаление денежного круга (03.12.2026)

Основа — решение владельца 03.12.2026 (CLAUDE.md, «Сети, боты и валюта»; DECISIONS.md, запись 03.12.2026).
Ветка: `claude/decisions-1203` (= `codex/dec3-stability` 49fd72651 + коммит решений). Код — только после «да» владельца на план.

Аудиты (только чтение, проверены выборочно по коду):
- валюта экземпляра (HEAD 49fd72651);
- два режима и любой набор сетей (49fd72651);
- удаление круга A — граф вызовов; B — проход по деньгам (0e167a7d7), независимые.

## Главные факты

- `LEDGER_QUOTE = "USDT"` (`settings/evm_profiles.rs:180`) — валюта учёта и «валюта прямого пути» сразу; 38–40 файлов. Заменяется валютой сети.
- Круг включает только `settlement_market::mixed` (`:29`); для площадки без `dex.settlement_contract` — сразу `false` (`:34`). У bsc_dex по `FIRST_RUN` не задан; **на живом боте не проверено**.
- BSC сегодня реально получает значения из кода круга: `proceeds_ledger::add` (`fills.rs:138`, `manual_halted.rs:289` → `proceeds += raw`), `ledger_rate` курс 1 (`ledger_rate.rs:32`; без `venue.quote_asset` — ошибка `:31`), `usdt_return_circle::prior` (чтение SQLite на каждой попытке возврата), `cash_order` на каждой покупке. Удалять — только заменой тем же значением.
- Опасное место базы: частичный индекс `cex_funds_held_deals` (`storage/cex_funds.rs:15-18`) + `INDEXED BY` (`cex_funds_watch.rs:92`). Сменить условие без `DROP INDEX` → в живой базе запрос падает.
- Привязки к BSC: `bsc_dex` в любом процессе (`dex_venues.rs:88`, `main.rs:324`); `dex.default_chain` только `bsc` (`store.rs:299`); монета сети по умолчанию — `chain: None` (`core/chain.rs:5`); CEX↔CEX всегда по BSC (`usdt_chain.rs:36`); имя сети у биржи для None — `venue.bsc_network` (`gateway/own_nets.rs:19`); ещё ~12 особых веток BSC (например `ctx_block.rs:29`). **Шаг 6 (решение 531):** `bsc_dex` в любом процессе, `dex.default_chain` только bsc и особые ветки BSC сняты (старая база — прежнее поведение через `Ctx::legacy_records`); `usdt_chain.rs:36`, `own_nets.rs:19` — шаг 8 (**сделано, решение 533**); `chain: None` — шаг 7 (**сделано, решение 532**: в новой базе сети по умолчанию нет; CEX ↔ CEX без сети — шаг 8).
- Инструмента прогона «все записанные сделки до/после» в репозитории нет.

## Шаги (от безопасного к крупному)

| # | Шаг | Объём | Риск для BSC |
|---|---|---|---|
| 0 | Инструмент прогона «до/после» по записанным сделкам + эталон BSC на текущем коде; составы процесса «только BSC», «только Base», «BSC+Base» | 5–10 файлов (tests/, bin/) | нет — код бота не трогается |
| 1 | Сверка живого бота (только чтение): `dex.settlement_contract` у bsc_dex; открытые сделки с `plan.settlement_cycle` / `usdt_convert_miss` / `cash_parts`; строки `core_state` круга — в обеих базах | промпт серверному ИИ | нет |
| 2 | Комиссия стакана из `venue.quote_asset` у 6 бирж (bingx, bybit, bitget, gate, mexc, kucoin `book.rs`) | 6 | нет |
| 3 | Bitget: минимум ордера пар к USDC из `minOrderAmount` (`symbols_parse.rs:156`) | 1–2 + тест на записанном ответе | нет |
| 4 | Удаление круга, по слоям (каждый слой — сборка зелёная, прогон шага 0 «один в один»): UI/API → «Ручное управление» конверсии → возврат кругом → курс (`proceeds_ledger`, `ledger_rate`, `cycle_ledger`) → модель/исполнение `settlement_*` → шлюз и адаптеры (`settlement_intent`, `settle*.rs`, `quote_stage::settlement`) → бронь денег (`cash_order`, `cex_funds`, с `DROP INDEX`) → `settlement_market` | ~75 удалить, ~90 изменить | средний; контроль — прогон шага 0 после каждого слоя |
| 5 | **Сделано (решение 530, claude/step5-currency).** «Валюта сети» вместо `LEDGER_QUOTE`: настройка на вкладке сети; не задана — бот сети не торгует + Telegram; все места A (`settlement.rs:31`, `registry_build.rs:68`, `cash_same`, `usdt_sources`, `reconcile.rs:184`, `cash_holds.rs:75`, `profit.rs:359`, чаевые, цикл DEX↔DEX) | ~40 + UI + доки | низкий при USDT; прогон шага 0 |
| 6 | **Сделано (решение 531, claude/step6-nets).** Состав процесса из настроек: обязательной `bsc_dex` нет (dex_venues.rs compose; новая база — dex.venues целиком), метка новой базы (storage/base_mark.rs), `dex.default_chain` только bsc — лишь в старой базе, особые ветки BSC → `Ctx::legacy_records` / dex.presell_warm / ur_tip::PINNED_CHAIN | ~25 + тест | низкий: старая база — прежние ветки |
| 7 | **Сделано (решение 532, claude/step7-netrec).** Явная сеть записи в новой базе (старая: «без сети = bsc» байт в байт): правило базы core/chain_rec.rs; chain.rs tag/tag_of_dex — Some в новой базе; ключи DEX «id@сеть» (dex_key suffix_in) → события, проверки, подписка, каналы площадки DEX с явной сетью; net_chain — venue.bsc_network как любое имя; native_nets; quote_net; replay — метка копии | ~25 + 2 теста | низкий для живой базы (все ветки — за legacy); прогон шага 0 отдельно |
| 8 | **Сделано (решение 533, claude/step8-cexnet).** CEX↔CEX по сети своего бота: core/cex_net.rs (старая база — сеть по умолчанию байт в байт; новая — сеть монеты направления и его сделки, перевод без сделки — сеть с валютой бирж, иначе отказ); имя сети у биржи — запись справочника сетей биржи (transfers::network), в новой базе без «сети по умолчанию»; venue.bsc_network в новой базе не обязательна (own_nets, CoinEx); запросы без монеты — gateway/own_money.rs; подписи перевода — сеть и монета газа сети | ~30 + 2 теста | низкий: старая база — прежние значения |
| 9 | **Сделано (решение 534, claude/step9-isolate).** Изоляция сетей в одном процессе (новая база; старая — байт в байт): лимиты сети `money.*`/`risk.*` — вкладка сети перед «всей системой» (settings/net_read.rs, core/net_limits.rs); «в пути» по сети; итог и лимит дня по сетям в валюте сети, стоп только своей сети (core/daily_net.rs); «биржа → биржа» — пара своей сети; аккаунт биржи сети venue.account_chain (core/cex_account.rs); пауза сети — chain_off (решение 432); экраны — Telegram «Лимит дня», плашка «Управление» по сетям | ~40 + 2 теста | низкий: старая база — прежнее чтение |
| 10 | **Сделано (решение 536, claude/step10-netoff).** «Выключенная сеть = бота нет»: выключатель venue.enabled площадки DEX сети без перезапуска — подписка, задачи и соединения узла сети снимаются, биржа только этой сети (venue.account_chain) в фоне не работает (core/net_off.rs), плашка «выключена», лимит дня без стопа и уведомлений; идущие сделки доводятся (517 п. 4); «стоп всё» от площадки DEX — стоп только её сети (core/rules_stop_net.rs) | ~15 + тест | низкий: старая база — прежнее поведение |
| 11 | **Сделано (ветка claude/step11-deploy, docs/notes/deploy-networks.md).** Памятка развёртывания: режимы (а) живой сервер BSC — старая база, что проверить; (б) новый сервер одной сети — `--data-dir`, `--listen`, start.sh (ARB_DATA_DIR / ARB_LISTEN), свой Telegram-бот, свой аккаунт/субаккаунт биржи, обязательные настройки новой базы; (в) несколько сетей в одном процессе — ограничения | 1–2 | нет |
| 12 | Переименования `usdt_*` (по ответу владельца) | ~70 | низкий |

Проверка готовности: прогоны (а) только BSC — один в один с эталоном; (б) только Base; (в) BSC + Base в одном процессе.

## Что сейчас правит Codex (коммиты с 01.12 в codex/dec3-stability)

`bsc_dex/exec/variant_send.rs`, `exec/txs.rs`, `send/tip_variants*`, `send/matrix_plan.rs`, `send/mod.rs`, `core/transfers.rs`, `core/settlement_convert_manual.rs`, `core/channel_cost_worker.rs`, `ui/src/pages/Tips.svelte`. Пересечения с планом: шаг 4 (`settlement_convert_manual.rs`, `txs.rs`, `transfers.rs`), шаг 5 (чаевые: `channel_cost_*`, `exec/`). Перед каждым шагом — fetch и сверка.
