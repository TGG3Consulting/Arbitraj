# Памятка развёртывания: сервер и сети (шаг 11 плана сетей, 15.12.2026)

Основа — решения 516, 517 (CLAUDE.md:15-28; docs/DECISIONS.md:1109-1135) и сделанные шаги 5–10 (решения 529–536,
docs/DECISIONS.md:1140-1212). Новых правил памятка не вводит — только сводит, что делать при выкладке.
Два режима одним кодом (DECISIONS.md:1112): один сервер = один процесс = одна сеть; или несколько сетей в одном процессе.

## 0. Что приходит в сборке и как запускать

Артефакт «Linux build» `arb-linux` (.github/workflows/linux.yml:68-100): `arb`, `ui/` (собранный интерфейс),
`start.sh`, `README.md` и утилиты `uncapped_recompute`, `usdt_sent_backfill`, `deal_replay`, `cycle_replay`,
`raw_replay`. Хеш запускаемого файла — `arb.sha256` в артефакте `arb-linux-debug-<sha>` (linux.yml:81, 102-107):
версию на сервере сверять по SHA-256 `arb`.

Аргументы запуска — только эти (src/cli.rs:10, 46-75; другой аргумент — отказ «Неизвестный аргумент», cli.rs:74; разбор — main.rs:54):

| Аргумент | Обязателен | Что значит |
| --- | --- | --- |
| `--data-dir <папка>` | да | папка данных: `arb.sqlite` (main.rs:34, 57), `ledger.sqlite` (storage/ledger_db.rs), файл секретов `secrets.enc` (secrets/file.rs:24-26), сырой журнал (main.rs:110). Нет папки — создаётся (main.rs:55) |
| `--listen <адрес:порт>` | да | адрес веб-сервера интерфейса; занят — процесс не стартует «Не удалось занять адрес» (main.rs:451-453) |
| `--live-buffer <N>` | да | буфер живых потоков интерфейса, > 0 (cli.rs:55-62) |
| `--allow-origin <http://адрес:порт>` | нет, можно несколько | доп. адреса страниц браузера; адрес `--listen` разрешён всегда (cli.rs:27-29) |
| `--ui-dir <папка>` | нет | раздавать собранный интерфейс; без `index.html` — отказ (cli.rs:65-72) |

`start.sh` (dist-linux/start.sh): `--data-dir data` рядом с файлом, `--listen 127.0.0.1:8787`, `--live-buffer 1000`,
`--ui-dir ui`. Папку данных и адрес можно задать переменными `ARB_DATA_DIR` / `ARB_LISTEN` (не заданы — прежние
значения) — так второй процесс на одном сервере не теряет свой порт при распаковке новой сборки поверх (linux.yml:95
кладёт `start.sh` заново). Интерфейс наружу не открывать — SSH-туннель или VPN (start.sh:4).

**Новая или старая база.** Файла `arb.sqlite` в `--data-dir` не было — процесс ставит метку новой базы
(main.rs:58-62, storage/base_mark.rs; решение 531 п. 1, DECISIONS.md:1191). Живая база BSC метки не получает никогда —
это «старая база»: записи без сети = bsc, все шаги 5–10 в ней — байт в байт как раньше (DECISIONS.md:1151, 1146, 1180).
Отсюда два запрета:
- новый сервер — только пустая `--data-dir`; не копировать туда `arb.sqlite` / `ledger.sqlite` живого бота (станет
  старой базой: bsc_dex всегда в процессе, venues/bsc_dex/dex_venues.rs:6-9, 106-115);
- два процесса — никогда одна `--data-dir`.

## 1. Режим (а): живой сервер BSC — старая база, ничего не менять

Задавать ничего не нужно: «на живом боте ничего не задавать (старая база)» — шаги 6–10 (docs/TASKS.md:28, 26, 23, 21, 19).
`dex.default_chain = bsc` и состав «bsc_dex + dex.venues сверх неё» остаются (SETTINGS_CASES.md:1589, 1688).
Если в живом процессе есть площадки сверх bsc_dex (dex.venues) — работают как раньше: изоляция сетей (534) и
выключение сети (536) в старой базе не действуют (DECISIONS.md:1151, 1146).

Что проверить после выкладки новой сборки:

| Что | Где смотреть | Ожидание | Источник |
| --- | --- | --- | --- |
| Валюта сети записана миграцией | журнал `core.net_cash` | «bsc_dex: валюта сети USDT записана в dex.net_currency (бот уже торговал; из venue.quote_asset)»; в истории настроек автор «миграция валюты сети (решение 530)». Warn «venue.quote_asset не прочитана» — задать `dex.net_currency = USDT` у bsc_dex вручную. Уведомлений `net.currency_unset` нет | core/net_cash_migrate.rs:21, 40-69; DECISIONS.md:1204; TASKS.md:17 |
| Монета газа сети | настройка `dex.gas_ticker` у bsc_dex | `BNB`; в диалоге «Перевести» (интерфейс и Telegram) — сеть «BSC» и газ «BNB», как раньше | SETTINGS_CASES.md:1568-1574; DECISIONS.md:1166 |
| Состав площадок DEX | журнал `venue.dex_venues` | новых отказов нет (старая база — прежнее правило) | dex_venues.rs:124-140; DECISIONS.md:1192 |
| Gate: минимум депозита | журнал `venue.deposit_info` | «Сведения депозита Gate: получены по N монетам …»; план BSC прежний; если у Gate задано имя другой сети (`venue.base_network` …) — её монеты без сети BSC теперь тоже спрашиваются; «имя сети монеты у Gate не задано — K» — монеты сетей без имени | venues/gate/deposit_round.rs:89-120; DECISIONS.md:1174-1175 |
| Gate: запрос ядра | журнал `core.deposit_min` | «Минимум депозита X на gate получен запросом по монете …»; отказов «минимум депозита неизвестен» — единицы | core/deposit_min_ask.rs:171-175; TASKS.md:24 |
| Старые сделки денежного круга | журнал `core.ledger` | открытая сделка круга не возобновляется, её бронь держится (решение по данным — за владельцем) | DECISIONS.md:1211 |

## 2. Режим (б): новый сервер одной сети (пример — только Base)

**Что своё у сервера** (DECISIONS.md:1124, 1130; CLAUDE.md:25, 27):
- своя папка (распакованный `arb-linux`) и пустая `--data-dir`; свой `--listen` (если на машине есть другой процесс —
  другой порт);
- свой файл секретов в своей `--data-dir`, свой пароль. Импорт настроек с `?secrets=true` (полный бэкап живого бота)
  НЕ делать — он ставит зашифрованное хранилище живого бота: его токены Telegram и ключи бирж (api/settings_io.rs:11-15);
- свой Telegram-бот: свои токены ролей `telegram.bot_token`, `telegram.control_token`, `telegram.deals_token`,
  `telegram.failures_token`, `telegram.accounts_token` и чаты `notify.telegram_chat`, `notify.control_chat`,
  `notify.deals_chat`, `notify.failures_chat`, `notify.accounts_chat` (notify/roles.rs:14-16). Один токен в двух
  процессах нельзя: два опроса getUpdates на один токен — 409 Conflict (notify/client.rs:59-60);
- свой аккаунт / субаккаунт каждой биржи: ключи в секретах `<биржа>.api_key`, `<биржа>.api_secret`
  (например venues/bingx/ctx.rs:23-25). Один процесс держит один адаптер биржи — один набор ключей (DECISIONS.md:1156);
- свои кошельки DEX (517 п. 7): экран «Маппинг кошельков» — кошельки сети, их исполнители ArbExecutor в этой сети,
  строки бирж, `dex_dex`, `probe` (settings/accounts/mod.rs:1-6; core/executor_deploy.rs).

**Порядок первого запуска.**
1. `start.sh` (или `arb` с аргументами) на пустой `--data-dir` → в интерфейсе создать файл секретов, ввести секреты.
2. Площадка DEX сети. Base / Ethereum: вкладка `base_dex` / `eth_dex` видна в «Настройках» до регистрации
   (ui/src/components/SettingCard.svelte:53-57); без идентичности `dex.chain`, `dex.evm_chain_id`, `dex.gas_mode`
   площадка не регистрируется (settings/evm_profiles.rs:29-48, 152-160; причина — журнал `venue.dex_venues`).
   BSC: у `bsc_dex` профиля нет (evm_profiles.rs:29) — её вкладка появляется после шага 3 и перезапуска.
3. `dex.venues` (вся система): `["base_dex"]` (только Base), `["bsc_dex"]` (только BSC). Читается только при запуске —
   перезапустить процесс (dex_venues.rs:10-11; SETTINGS_CASES.md:1688). Не задана — площадок DEX нет.
4. Настройки сети и бирж — таблица ниже; затем общие советы первого запуска (docs/FIRST_RUN.md; Base/Ethereum —
   docs/BASE_ETHEREUM_SETTINGS.md:35-63, 55 — узлы `bsc.node_*` в области площадки, `index.network`, натив, каналы).
5. «Проверить подключение» у площадок; журналы `venue.dex_venues`, `core.subscribe`, `core.net_cash` — без отказов.

**Обязательно задать в новой базе (итоги шагов 5–10).** Значения — пример Base / BSC.

| Настройка | Область | Base / BSC | Без неё | Источник |
| --- | --- | --- | --- | --- |
| `dex.venues` | вся система | `["base_dex"]` / `["bsc_dex"]` | площадок DEX нет | SETTINGS_CASES.md:1688; DECISIONS.md:1192 |
| `dex.chain`, `dex.evm_chain_id`, `dex.gas_mode` | площадка DEX | `base`, `8453`, `op_stack_eip1559` / `bsc`, `56`, `legacy` | Base не регистрируется; BSC — нет подписки и подписи | evm_profiles.rs:29-48, 152-160; SETTINGS_CASES.md:1230-1238, 1556, 1594; FIRST_RUN.md:149-150, 156; BASE_ETHEREUM_SETTINGS.md:42-49 |
| `dex.gas_ticker` | площадка DEX | `ETH` / `BNB` | нет котировок и газа; подписи перевода | SETTINGS_CASES.md:1568-1575; DECISIONS.md:1166 |
| `dex.net_currency` | площадка DEX (вкладка сети) | `USDC` / `USDT` | сеть не торгует + `net.currency_unset` | SETTINGS_CASES.md:8509-8513; DECISIONS.md:1201-1202 |
| `venue.quote_asset` | каждая биржа сети и площадка DEX | = валюта сети: `USDC` / `USDT` | отказ направления «валюта площадок ≠ валюте сети» / «разные валюты площадок» | core/dirctx.rs:191-204; core/net_cash.rs:88-110; core/cex_net.rs:93-108; SETTINGS.md:224 |
| `dex.block_interval_ms` | площадка DEX | `200` / любое 1…999 | Base: пулы с временем блока не котируются; BSC новой базы — то же (прежнее поведение — только в старой) | SETTINGS_CASES.md:2420; DECISIONS.md:1193; TASKS.md:28 |
| `dex.presell_warm` | площадка DEX | не задавать, пока применимость к Base не проверена фактом / `да` | выключен (предпроверка читает слот сама) | SETTINGS_CASES.md:2431-2432; DECISIONS.md:1128, 1193; TASKS.md:28 |
| `channel.chain` | каждый используемый канал | `base` (канал `base_public`) / `bsc` (каналы BSC) | канал не обслуживает ни одну площадку — отправки нет | SETTINGS_CASES.md:1700; DECISIONS.md:1182; BASE_ETHEREUM_SETTINGS.md:61 |
| ключи области «DEX» | DEX | только «id@сеть»: `…@base` / `…@bsc` | ключ без «@» — отказ с причиной; в новой базе не читается; импорт живой базы пишет «id@<dex.chain bsc_dex>» (и «coin:0x…@…») или отказывает с причиной (решение 537) | settings/dex_key.rs:96-104; api/settings_io_apply.rs; DECISIONS.md:1182; SETTINGS_CASES.md:1590; TASKS.md:26 |
| `venue.<сеть>_network` | каждая биржа | `venue.base_network` (Gate `BASEEVM`) / `venue.bsc_network` | у биржи нет своей сети — NotConfigured, справочник сетей не строится | SETTINGS_CASES.md:8517-8521, 6867; DECISIONS.md:1165, 1174; TASKS.md:23, 24 |
| `venue.<сеть>_contract_chain` | CoinEx | имя сети в /v2/assets/info | пара CoinEx неполная | SETTINGS_CASES.md:6874, 8520 |
| лимиты сети `money.min_profit_usd`, `money.min_profit_pct`, `money.max_per_trade_usd`, `money.max_per_coin_usd`, `money.max_in_transit_usd`, `risk.max_daily_loss_usd`, `risk.drawdown_pct`, `risk.drawdown_max_usd`, `risk.max_daily_loss_total_usd` | вкладка сети (или вся система) | в валюте сети, решает Тигран | направление не включается: «не задана … ни на вкладке сети, ни у всей системы» | SETTINGS_CASES.md:8536-8541, 4381; DECISIONS.md:1152, 1154 |
| `venue.enabled` | площадка DEX | `да` | выключенная сеть = её бота нет | SETTINGS.md:189; DECISIONS.md:1141 |
| Telegram, ключи бирж, кошельки | секреты / «Маппинг кошельков» | свои у сервера | — | см. выше |

Не задавать: `dex.default_chain` (в новой базе не читается, SETTINGS_CASES.md:1590), `venue.account_chain` (сеть в
процессе одна, SETTINGS_CASES.md:8530), `venue.bsc_network` в процессе без BSC (SETTINGS_CASES.md:8519).
После выкладки на Base: журналы Gate `venue.deposit_info` / `core.deposit_min` по монетам Base (TASKS.md:24 —
проверено только тестами).

## 3. Режим (в): несколько сетей в одном процессе

Что задать сверх (б):
- `dex.venues` — все площадки, например `["bsc_dex","base_dex"]` (SETTINGS_CASES.md:1688); у каждой — своя
  таблица из (б) на её вкладке (валюта, время блока, прогрев, газ, узлы, каналы с `channel.chain`).
- Лимиты — на вкладке каждой сети, в её валюте; значение «вся система» каждая сеть применяет к себе отдельно; итоги
  сетей не складываются, превышение лимита дня ставит на стоп только эту сеть (DECISIONS.md:1152, 1154).
- `venue.account_chain` — у биржи, чей аккаунт отдан одной сети (значение — `dex.chain` этой сети): биржа работает
  только в ней, перевод без сделки — по её сети (DECISIONS.md:1156; SETTINGS_CASES.md:8525-8533).
- Выключить сеть — `venue.enabled` её площадки DEX, без перезапуска; убрать совсем — `dex.venues` и перезапуск
  (DECISIONS.md:1141, 1143). Идущие сделки сети доводятся до конца (DECISIONS.md:1144).

Ограничения (по коду):
- **Одна валюта у биржи на процесс.** `venue.quote_asset` — область «площадка» (settings/catalog/base.rs:137);
  направление идёт, только если валюта обеих сторон = валюте сети (dirctx.rs:191-204, net_cash.rs:93-108). Биржа с
  USDT торгует только в сетях USDT; для Base в том же процессе нужна биржа с `USDC`.
- **Второй аккаунт той же биржи в одном процессе — нельзя**: адаптер биржи один, ключи — имена секретов адаптера
  (DECISIONS.md:1156; вопрос TASKS.md:21 №1). Нужен второй аккаунт — схема (б).
- **Две сети одной валюты** (Base и Ethereum в USDC): каждое направление биржа ↔ биржа — сеть своей монеты; перевод
  без сделки («Перевести», перегон «отдельно») без `venue.account_chain` — отказ с причиной (DECISIONS.md:1167, 1156).
- **Кошельки DEX по сети не делятся в одном процессе:** строка маппинга → один кошелёк на все сети, по сети своё —
  только исполнитель и очередь nonce (settings/accounts/mod.rs:10-11, 69; settings/accounts/chain_exec.rs:1-8). Свои
  кошельки у сети получаются только через биржи одной сети (`venue.account_chain`); строка `dex_dex` (циклы DEX ↔ DEX)
  и биржа без привязки — общий кошелёк всех сетей. Полностью раздельные кошельки (517 п. 7) — схема (б).
- **Общее на процесс:** один Telegram-бот (DECISIONS.md:1124, 1158); общая пауза/«Стоп» процесса, очередь расчётов
  кандидатов и `profit.calc_concurrency` (DECISIONS.md:1158); «стоп всё» от ошибки биржи — общий стоп процесса
  (DECISIONS.md:1145; вопрос TASKS.md:19); запросы интерфейса по кнопке к площадке выключенной сети идут (DECISIONS.md:1147).

## 4. Пробелы (не задать / не описано)

1. ~~Перенос настроек живого бота в новую базу BSC: ключи «DEX» без «@» и настройки монет «coin:0x…»~~ — закрыто
   решением 537: импорт в новой базе пишет их «…@<dex.chain bsc_dex>» (dex.chain — из файла или базы), сети нет —
   отказ ключа с причиной в отчёте (api/settings_io_apply.rs). `dex.venues` файла живой базы (без метки `new_base`)
   импорт дополняет bsc_dex в начало («dex.venues: добавлена bsc_dex (файл старой базы)»); нет записи dex.venues в
   файле — создаётся `["bsc_dex"]` (заданная не перетирается). После импорта задать `channel.chain` каналов.
2. Раздельные кошельки DEX сетей в ОДНОМ процессе (517 п. 7) — не сделаны для `dex_dex` и общей биржи (раздел 3).
3. ~~`venue.quote_asset` — записи нет, описание «(USDT)»~~ — закрыто решением 537 (SETTINGS_CASES.md, catalog/base.rs).
4. ~~Устаревшие строки BASE_ETHEREUM_SETTINGS.md:37, FIRST_RUN.md:152-153~~ — закрыто решением 537 (раздельно «старая
   база / новая база»).
5. Gate по монетам только с сетью Base и `dex.presell_warm` для Base — не проверены фактом (TASKS.md:24; DECISIONS.md:1128).
