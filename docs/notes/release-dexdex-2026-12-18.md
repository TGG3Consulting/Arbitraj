# Памятка релиза 1223: что сделать владельцу после выкладки

Ветка claude/release-1223. В сборке: решения 563–576, 579 (этапы 1–4), 580–612, Arbitrum целиком (585 ч. 1–9). Порядок владельца: одна сборка → Тигран
ставит на сервер → настройки через интерфейс → Тигран запускает. Сумм прибыли нет. «Решение N» — docs/DECISIONS.md. Что стоит на
живых ботах сейчас, из репозитория не видно: экран «Первый запуск» показывает рядом «сейчас» и «советуем» (решение 604).

Сети: **8792** — бот Ethereum с биржами (`eth_dex`); **BSC** — живой бот (`bsc_dex`); **Base** (`base_dex`); **Arbitrum**
(`arb_dex`) — код готов, узла пока нет. Рыночной подписки у сети без бирж нет — работает режим П (решение 579).

## 1. Порядок действий

### Шаг 0. До выкладки
1. Разобрать записи, где одна сделка стоит и в «Остановленных», и в «Беру на себя»: при запуске бот вернёт такой сделке шаг «Беру на
   себя» (решение 587).
2. Сервер (только чтение): длительность поиска циклов `scan_ms` из core.cycle_scan и прохода из core.signal_hold — порог сторожа
   расчётов должен быть больше (решение 582).

### Шаг 1. Каждый бот, сразу после старта (вся система)
1. Задать `manual.sold_max_over_pct`, `manual.market_loss_slack_pp`, `profit.calc_stall_alert_s`; на экране «Уведомления» включить
   core.calc_stalled и core.calc_resumed.
2. Проверить, что заданы usdt_return.balance_wait_ms, usdt_return.balance_poll_ms, usdt.return_retry_s, usdt.return_retries_max,
   usdt.return_tolerance_usd: без первых двух у части с вводом человека одна проверка баланса (решение 587).
3. По желанию — запись верха прибыли: `size.bound_mode` = `record` и три числа при ней (раздел 2).
4. Открыть «Разрешения кошелька» (решение 586) — посмотреть, отзывать только при желании.
5. «Купить газ»: этап «покупка» или «вывод», записанный прежней сборкой, после старта станет «исход неизвестен» и попросит проверки. Посмотреть на
   бирже ордер и историю выводов, затем «Проверено, снять»; до этого покупка газа этому кошельку закрыта (решение 611).
6. Посмотреть на живом боте значения `usdt_return.mode` и `exec.via_kyber`. `separate`: перевод USDT с неизвестным исходом держит получателя до
   «Проверено, снять» (экран «Ручное управление», таблица «Переводы USDT — исход неизвестен»), сам бот ему пока не шлёт. `exec.via_kyber` = да: нет
   ясного ответа узла — «исход неизвестен» с хешем, второго свопа нет (решение 611).
7. **Кнопки в старых сообщениях Telegram (до выкладки) не нажимать.** «Перегнать N USDT снова» — перевод, о котором новой записи нет: если прежний
   ушёл, уйдёт второй (кнопка гаснет сама через notify.dialog_ttl_s). Перегонять — с экрана «Ручное управление».

8. «Развернуть исполнитель», «Развернуть заёмщик» или «Оценить размещение» ответили «не принят» или «исход неизвестен» — второй раз не нажимать. Адрес контракта — в
   тексте: проверить его в обозревателе сети; исполнитель — записать адрес у кошелька и нажать «Проверить подключение», модуль — «Записать после проверки».

### Шаг 2. 8792 (Ethereum)
1. `dex.quoter_favour_max_pct`, `check.progress_log_s`, `check.facts_max_age_s`, `check.probe_parallel`, `check.recheck_reserve_k`,
   `dex.load_batch`; проверить, что `dex.tick_words` задана.
2. `ledger.reconcile_confirm_rounds` = 2.
3. Проверить через час: журнал dex.check_progress (ход проб), node.queue_load (wakes_ps и Trade wait_max_ms), dex.quoter_favour.
4. Вселенная DEX ↔ DEX — блок «У» ниже.
5. Нативный Uniswap V4: сервер сверяет хеш блока записи tests/data/v4_native_ur_ethereum_2026-12-23 → `dex.v4_native_exec` = да у
   DEX `uniswap-v4-ethereum`. Universal Router торгует такими пулами сразу после первой пробы пула. Проверить: у пулов измерен газ, сторона в
   графе не «плохая».
6. База 8792 — копия базы BSC: в ней закрытая сделка MOVR с возвратом USDT (kucoin_return_funding). Возможна тревога по ней —
   **кнопки тревог по сделкам BSC не нажимать**.
7. DEX `baseline-ethereum` (решение 605) начнёт торговать, если у неё dex.pool_enabled = да и задана dex.pmm_ladder_usd (раздел 2). `angstrom-ethereum`
   ещё не торгует (раздел 3).
8. Займ — последним, блок «З» ниже.
9. Ambient в Ethereum: обмены остановила сама площадка, пулы покажут причину — это не поломка бота (решение 581).

### Шаг 3. BSC
1. `dex.quoter_favour_max_pct`, `check.progress_log_s`. Настройки 583 `check.facts_max_age_s`, `check.probe_parallel`,
   `check.recheck_reserve_k` здесь **не задавать**.
2. WooFi начнёт торговать сам (раздел 4). Не нужно — `dex.pool_enabled` = нет у DEX вида woofi_v2.
3. Якорь циклов: venue.quote_asset = USDT, контракт `0x55d398326f99059fF775485246999027B3197955`, совпадает с dex.net_currency
   (src/venues/bsc_dex/venue_scan.rs:96). Профиль dex_dex.bridged_usdt ради якоря не задавать.
4. Вселенная — блок «У»; займ — блок «З».
5. **Устарело 25.12.2026: владелец контракта сменил реализацию ещё раз. Новые значения — решение 663 в docs/DECISIONS.md, вписывать после слова
   владельца; эти площадку не откроют.** LunarBase (решение 628, принято владельцем 24.12.2026): у DEX `lunarbase-bsc` вписать две настройки, сами они не сменятся:
   - `dex.pool_implementation` = `0x2758d49432714c2adfefb1af91c64cda1fe48b19`;
   - `dex.pmm_runtime_hashes` = `0x9510e68e70b5471ac9c213e4e52af03d0057af324ec362fe00932a1b80ab4715`,
     `0x61e4d9186e8c621c6ab0c5ca0cace0133472a2eaa0701551e685d23b51190546` (первый — прокси, прежний; второй — новый).
   До этого LunarBase закрыт, а в Telegram придёт «Реализация DEX сменилась — площадка закрыта». Торгует он только через модуль PmmExecutor
   (docs/TASKS.md T511-02).

### Шаг 4. Base
1. `dex.quoter_favour_max_pct`, `check.progress_log_s`, `check.recheck_reserve_k`.
2. DEX `thirdfy`: `dex.kind` → `algebra_integral_base_plugin_v1_2`. До смены вид котируется как раньше, с комиссией fee() (решение 593).
3. WooFi (`woofi-swap`) начнёт торговать сам — как на BSC, с исполнителем `v5`, `v6` и `v7`; включателя нет, выключить — dex.pool_enabled = нет.
4. Виды запусков (решение 605) — раздел 4: проверить dex.pool_enabled у `umia-base`, `bankr`, `o1-launchpad`, `o1-launchpad-wrapped`,
   `baseline-base`; не нужны — «нет».
5. Исполнитель `v7` принят (решение 617): V4, Infinity CL и Bin без крючка, Balancer V3 — без включателя; то же с нативным ETH — только при
   `dex.v4_native_exec` = да у DEX. `dex.executor_deploy_version` и `dex.v4_native_exec` по умолчанию НЕ задавать — решение владельца. Пул с крючком —
   только после своей пробы. Universal Router PancakeSwap Infinity: нативный CL принят, **Bin остаётся закрыт** — ни один из 54 пулов Bin не держит вход
   0,1 ETH (блок 74562373); Bin с нативным ETH идёт только исполнителем `v7`. Займ с `v7` открыт (записи вшиты) — блок «З».
   Balancer V3 (Ethereum, Base, Arbitrum) сейчас на паузе. Снимут — придёт событие dex.balancer_unpaused и **торговля начнётся сама**, если код
   хранилища тот же; код другой — вид закрыт до новой записи. Причину паузы мы не знаем: не нужно — `dex.pool_enabled` = нет у DEX вида balancer_v3.
6. Вселенная — блок «У»; займ — блок «З».
7. **Устарело 25.12.2026, как в шаге 3, п. 5.** LunarBase (решение 628, принято владельцем 24.12.2026): у DEX `lunarbase` вписать две настройки, сами они не сменятся:
   - `dex.pool_implementation` = `0x10fb1fb9b2958f61f42c426bc63853f1c69c8274`;
   - `dex.pmm_runtime_hashes` = `0x0281e85a65fd03a885a66dadaf6d9dbeacad82e3e3f98a8106a678d5d4299936`,
     `0xba3c7a332d404627bcca8b677128646a90fc7faa24d9617bf3e58bd3eaec0953` (первый — прокси, прежний; второй — новый).
   До этого LunarBase закрыт, и о нём придёт то же сообщение. BaiBai тоже сменил реализации, его настройки не менять: не принят (T628-03).

### Шаг 5. Arbitrum — когда появится свой узел
Код, профиль сети и справочник (117 строк DEX) в сборке; проверено записями публичного узла, своего узла не было.
1. Площадка: `dex.venues` = `["arb_dex"]` (новый экземпляр) и перезапуск; строки области arb_dex — экран «Первый запуск» и docs/FIRST_RUN.md;
   DEX — docs/notes/arbitrum/dex-settings-arbitrum.md. Числа «по своему узлу» (feed.max_block_age_ms, send.drop_wait_ms, dex_dex.universe_*) — после замера.
2. DEX с пометкой «требует проверки узлом» (23 строки) не включать; таблица — docs/notes/arbitrum/verify46.md. KewlSwap (пометки нет): 0,3 %
   подтверждено обменами, исходника нет, неизменность не доказана.
3. Исполнитель — приняты `v5`, `v6` и `v7`. `dex.executor_deploy_version` по умолчанию НЕ задавать: тогда ставится `v5`. Balancer V3 принят у
   всех трёх (617; сейчас на паузе — шаг 4, п. 5). `v7` принят для V4 без крючка и V4 с нативным ETH. Нативные пулы (исполнитель `v7` и Universal Router) закрыты, пока
   не задана `dex.v4_native_exec`; её тоже по умолчанию НЕ задавать — решение владельца. V4 с крючком — только после своей пробы. Займ — блок «З»:
   записи вшиты для `v5`, `v6` и `v7`.
4. Новые виды в справочнике с dex.pool_enabled = нет: `alphix`, `nabla`, `brownfi-v2`, `brownfi-v3`, книги `clober-v1`, `clober-v1-0`, `lighter-v1`,
   `mangrove`. Всем, кроме `alphix`, нужен свой модуль: «Площадки» → DEX → «Адреса и настройки DEX» → «Модуль рынка» → кошелёк → «Оценить
   размещение» → подтвердить; адрес и хеш бот запишет сам (решение 610). У `clober-v1` и `clober-v1-0` модули разные. Так же — `o1-launchpad-wrapped`
   в Base. После размещения ещё нужны: dex.pool_enabled = да; у BrownFi и Nabla — dex.pmm_ladder_usd и dex.oracle_fresh_margin_s, у BrownFi —
   и dex.oracle_amm_search_steps. `brownfi-v2`, `brownfi-v3`, `lighter-v1` — нет официального источника адреса: и с модулем не подключатся. `alphix` тоже не подключится: строка
   справочника помечена «требует проверки узлом».
   «Исход неизвестен» — не размещать заново: адрес модуля в ошибке, «Записать после проверки». У Nabla торгуемых пар сейчас нет, у BrownFi V2 цена оракула устарела.
5. Swaap, Renegade, Tristero — выключены, раздел 3.

### Блок «У». Вселенная DEX ↔ DEX (сеть за сетью, в этом порядке)
1. `dex_dex.enum_max_branches`, `dex_dex.enum_max_ms`, `dex_dex.max_cycles_memory` — первыми: без них вселенная не готова считать
   (src/venues/bsc_dex/universe_ready.rs:37) и циклы идут прежним путём по рынку, сигналы не пропадают.
2. `cpu.threads_max`, `dex_dex.universe_batch`, `dex_dex.universe_rps`, `dex_dex.follow_wait_max_ms` — без любой служба не стартует
   (src/venues/bsc_dex/pools/universe.rs:44), причина — «Площадки» → «DEX ↔ DEX: вселенная пулов». `dex_dex.pairs_blocks_per_pass`.
3. Бот с биржами: `dex.graph_background` = да (src/venues/bsc_dex/universe_link.rs:100). Без бирж не нужна.
   Старые пулы (решение 616): `dex.position_manager` у DEX — значения docs/FIRST_RUN.md; обход идёт фоном часами (Base ≈ 9 ч, BSC ≈ 5 ч при
   `dex_dex.universe_rps` = 1000), ход — экран вселенной. **Не находит:** пулы без NFT-позиций, Infinity Bin, Balancer V2, DEX без адреса менеджера —
   сколько найдено, сверить на экране после первого обхода.
4. На кошельках «DEX ↔ DEX» держать базы, по которым нужны сигналы: режим кошелька берёт базу, только если она есть на кошельке.
5. `dex_dex.proceeds_token`, `dex_dex.convert_gas_max_pct`, `dex_dex.size_step_usd`. Мелкая выручка копится, пока обмен не окупится: при газе
   $0,10 и 5 % — от $2. Обмен идёт только в проходе без цикла.
6. `dex.verify_retry_s` у площадки DEX задать: упавший сеанс вселенной поднимается сам через эту паузу. Не задана — ждёт любого изменения
   настроек, до него циклы идут прежним путём (решение 620; src/venues/bsc_dex/pools/universe_old.rs `pause`).
7. Экземпляр только DEX ↔ DEX и несколько кошельков — разделы docs/FIRST_RUN.md «Экземпляр только DEX ↔ DEX» и «X кошельков DEX ↔ DEX».

### Блок «З». Займ (FlashCycle) — первый раз одна сеть и малая сумма
1. `risk.max_daily_loss_usd` пары dex_dex — обязательна (src/core/day_reserve.rs:91).
2. `dex_dex.lenders` → «Проверить подключение»: у строки «код есть» и «запись живой симуляции: принят».
3. `dex.executor_deploy_version` — версия с записью займа (src/venues/bsc_dex/exec/flash/records.rs:38): Ethereum и Base — `v5` или `v7`,
   BSC и Arbitrum — `v5`, `v6` или `v7`. Чаевые внутри займа — только у v6 и v7. Morpho в BSC не принят ни одной
   записью — займов не даёт. Balancer V3 стоит на паузе в Ethereum, Base и Arbitrum (23.12): займ у него проходит, обмен через его пулы — нет.
   В Arbitrum Balancer V3 как кредитор закрыт: остаток мал (371 USDC и 0,43 WETH), записью не принят; открыты Aave V3, Balancer V2, Uniswap V4, Morpho.
4. Газ сети — на кошельке строки «DEX ↔ DEX» (кошелёк, привязанный к бирже, заёмщика не получит), не ниже risk.min_bnb_balance.
5. **Только Тигран:** «Маппинг кошельков» → строка «DEX ↔ DEX» → кошелёк → «Развернуть заёмщик» → сверить газ, цену, будущий адрес и
   SHA-256 → «Подтвердить и отправить». Бот сам сверит код и владельца и запишет адрес; не сверился — адрес не записан, причина
   в журнале dex.borrower.
6. Проверить: «Проверить подключение» заёмщика — «Подключено». У каждого кошелька списка — свой заёмщик и газ (решение 573);
   кошельку с заёмщиком идут только сигналы займа.
7. Записями **не доказано**: прибыльный круг, настоящие развёртывание, отправка и квитанция, прибыль после газа, пулы кроме V2 и V3, круги от трёх
   шагов, чаевые внутри займа (проба в симуляции есть только для `v7`; для `v6` её нет ни в одной сети), уход цены между пробой и блоком. В Arbitrum — ещё базы кроме USDC
   и WETH; все записанные там круги убыточны (около −46 USDC на 1000). Поэтому — малая сумма (money.max_per_trade_usd) и одна сеть.
8. Arbitrum до включения займа — задать: `dex_dex.lenders` у arb_dex (docs/FIRST_RUN.md:372), сверенный заёмщик у каждого кошелька списка (п. 5–6),
   `dex_dex.execute`, порог прибыли `dex_dex.min_profit_usd`, `dex.gas_mode` = `eip1559_l1` и `dex.node_interface` (docs/FIRST_RUN.md:175, 180): без последних двух
   L1-часть газа перед отправкой не считается. Первый запуск — малая сумма в одной сети. Запись сама по себе торговлю не включает.

## 2. Настройки

«Обязательна»: да — без неё названное не работает; нет — остаётся прежнее поведение. Имена и области сверены с
src/settings/catalog, значения — с config/first_run.toml и docs/FIRST_RUN.md.

| Настройка | Где | Значение | Зачем | Обязательна | Источник |
| --- | --- | --- | --- | --- | --- |
| manual.sold_max_over_pct | вся система | `20` | проверка ввода «Продано вручную» | да: без неё сам везёт только ввод не больше вложенного в остаток | 587, src/core/manual_own/sold_check.rs:38 |
| manual.market_loss_slack_pp | вся система | `5` | «Да, продать по рынку» | да: без неё ордер не уходит, причина на экране | 521, src/core/sell_band_cmd.rs:34 |
| profit.calc_stall_alert_s | вся система | `60` (max(60, 4 × profit.calc_timeout_ms в секундах)) | сторож «расчёты встали» | нет: сторожа нет | 582, src/core/calc_pulse.rs:40 |
| size.bound_mode | вся система | `record` | сверка верха прибыли после ответа, фоном; решений не меняет | нет | 602, src/core/size_mode.rs:19 |
| size.bound_gap_usd / size.bound_extra_evals / size.bound_min_tight | вся система | `0.05` / `8` / `300` | допуск, число расчётов и сверок для size.bound_mode | первые две — при size.bound_mode; третья — для search | 602, src/settings/catalog/sizing.rs:23 |
| dex.exact_out_fit_max_iters | площадка DEX | `64`, не меньше `32`; на 8792 стоит 64 — не менять | покупка через пулы без обратной формулы; при 16 и меньше бывают ложные «входа нет» | нет: такой хоп при покупке отпадает | 620, src/venues/bsc_dex/quote/exact_out_fit.rs |
| size.early_check_steps | вся система | `8`, вместе с size.early_exit_margin_usd (`0.5`) | ранний выход не теряет узкий пик | нет | 600, src/core/size_early.rs:29 |
| cpu.threads_max, cpu.reserve_deal | вся система | сервер на 96 потоков: `80`, `8`; иначе — по своему серверу | вселенная, size.bound_mode | да для вселенной | docs/FIRST_RUN.md:99 |
| ledger.reconcile_confirm_rounds | 8792, вся система | `2` | автоснятие паузы кошелька после чистых кругов сверки | нет | src/core/reconcile_wallet.rs:136 |
| dex.quoter_favour_max_pct | bsc_dex, base_dex, eth_dex | `50` | квотер выше нашего расчёта до +50 % — без паузы | нет: правило выключено | 581, src/venues/bsc_dex/check/quoter_favour.rs:39 |
| check.progress_log_s | bsc_dex, base_dex, eth_dex | `60` | строка хода проб в минуту | нет | 583, src/venues/bsc_dex/check/tax_progress.rs:26 |
| check.facts_max_age_s | только eth_dex | `3600` | газ и налоги пула после перезапуска — с диска, не старше часа | нет | 583, src/venues/bsc_dex/check/facts_use.rs:33 |
| check.probe_parallel | только eth_dex | `3` | первый проход проб быстрее (расчёт, на узле не мерено) | нет: по одной монете | 583, src/venues/bsc_dex/check/probe_parallel.rs:23 |
| check.recheck_reserve_k | base_dex, eth_dex | `1` | перемер монеты до истечения tax.max_age_s | нет | 583, src/venues/bsc_dex/check/tax_age_due.rs:36 |
| dex.load_batch | eth_dex | `150`; bsc_dex — прежнее | формулы LLAMMA (нужно 121), YieldBasis (22), Fluid DEX Lite (10) перед сделкой | да; меньше — расчёт по лесенке, причина у пула | 581, src/venues/bsc_dex/pools/load_batch.rs:298 |
| dex.tick_words | eth_dex | как у V3 этой сети | окно формулы Ambient | да для V3 / CL | 581 |
| dex.v4_native_exec | DEX uniswap-v4-ethereum | `да` после сверки блока | пулы V4 с нативным ETH | нет: закрыты | 584, src/venues/bsc_dex/pools/v4_native_gate.rs:41 |
| dex.kind | DEX thirdfy (Base) | `algebra_integral_base_plugin_v1_2` | комиссия обмена — от плагина | нет: как раньше | 593, src/venues/bsc_dex/pools/family_variant_of.rs:37 |
| dex.pmm_ladder_usd | DEX umia-base, bankr, o1-launchpad, o1-launchpad-wrapped, baseline-base, baseline-ethereum, alphix | строка «Первого запуска» этой DEX | лесенка вида запусков; без неё пулов нет, причина у DEX | да для этих DEX | 605, src/venues/bsc_dex/quote/ladder_only.rs |
| dex.pmm_ladder_counter | те же DEX, пары не с расчётной монетой | `да`; встречная монета — в dex.intermediate_tokens | лесенка пар с VVV, cbBTC, WETH | да для таких пар | 605 |
| guard.exit_gap_pct | вся система | решает владелец, ориентир `0.5`: SMARS закроется только при значении ниже 1.254, PIG — ниже 0.52 | закрыть монету для входа при скрытом налоге: продажа откатилась «мало на выходе», и налог измерила та же проба | нет: авто-закрытия нет | 248, 607, 609, src/core/exit_gap.rs |
| dex_dex.enum_max_branches | площадка DEX | раздел 2а | предел перебора кругов | да для вселенной | src/venues/bsc_dex/universe_ready.rs:37 |
| dex_dex.enum_max_ms | площадка DEX | раздел 2а | срок перебора | да для вселенной | там же |
| dex_dex.max_cycles_memory | площадка DEX | раздел 2а | память лучших кругов на базу | да для вселенной | src/venues/bsc_dex/quote/cycle_wait.rs:193 |
| dex_dex.universe_batch | площадка DEX | BSC с биржами — `50`; BSC без бирж, Ethereum, Base — `100` | пачка чтения пулов | да для вселенной | docs/FIRST_RUN.md:363 |
| dex_dex.universe_rps | площадка DEX | с биржами (BSC, 8792) — `100`; без бирж на своём узле — `1000`; платный узел — не задавать | темп службы | да для вселенной | docs/FIRST_RUN.md:365 |
| dex_dex.follow_wait_max_ms | площадка DEX | раздел 2а | срок ожидания рынка | да для вселенной | docs/FIRST_RUN.md:366 |
| dex_dex.pairs_blocks_per_pass | площадка DEX | `10` | проход всех пар видов без перечисления | нет: прохода всех пар нет | 579, docs/FIRST_RUN.md:364 |
| dex.graph_background | площадка DEX бота с биржами | `да` | путь циклов по вселенной | да для вселенной с биржами | src/venues/bsc_dex/pools/graph_read.rs:41 |
| dex_dex.proceeds_token | площадка DEX | BSC — `USDT 0x55d398326f99059fF775485246999027B3197955`; Base — `USDC 0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`; Ethereum — `USDT 0xdAC17F958D2ee523a2206206994597C13D831ec7` | валюта обмена выручки | нет: выручка остаётся в базе | 571, docs/FIRST_RUN.md:370 |
| dex_dex.convert_gas_max_pct | площадка DEX | `5` | доля газа в обмене выручки | да для обмена | 571, src/core/proceeds_cfg.rs:54 |
| dex_dex.size_step_usd | площадка DEX | `1` | шаг объёма цикла | да для циклов | src/core/cycle_plan_flash.rs:66 |
| risk.max_daily_loss_usd | пара dex_dex сети | раздел 2а | дневной предел убытка циклов | да при займе и при двух и больше кошельках | src/core/day_reserve.rs:91 |
| dex_dex.lenders | площадка DEX | адреса сети — docs/FIRST_RUN.md:361; Balancer V2 на BSC не ставить | режим займа | нет: только режим кошелька | решение 566 |
| dex.executor_deploy_version | площадка DEX | Ethereum — `v5` или `v7`; Base — `v5` или `v7`; BSC и Arbitrum — `v5`, `v6` или `v7`. `v7` нужна кругам через пулы V4 / Infinity с нативной монетой | версия исполнителя в заёмщике | нет: не задана — ставится `v5` | src/venues/bsc_dex/exec/executor/code.rs:100 |
| venue.withdraw_ready_wait_ms | площадка KuCoin | раздел 2а | ждать готовности вывода | нет | 574, src/core/withdraw_wait.rs:63 |
| send.deposit_head_lift | площадка DEX | не задавать (включено) | подъём головы по зачислению; «нет» — выключить | нет | 576, src/venues/bsc_dex/wallet/events_lift.rs:23 |

### 2а. Числа, которые решает владелец (после выкладки)

| Настройка | Чем подобрать | Совет |
| --- | --- | --- |
| risk.max_daily_loss_usd [пара dex_dex сети] | сколько в день готовы потерять на газе откатов и комиссиях займа, по всем кошелькам пары вместе; потом — по строкам газа циклов в журнале | своего для циклов нет; общий совет «вся система» — `15` (docs/FIRST_RUN.md:1368) |
| dex_dex.enum_max_branches | счётчик «отрезано пределами перебора ветвей» в строке прохода core.cycle_scan: растёт — поднять; следить за временем прохода | числа нет: на записи шести пулов хватило 25 ветвей, полная вселенная не мерена (docs/FIRST_RUN.md:367; раздел 7, п. 4) |
| dex_dex.enum_max_ms | время блока сети — верхняя граница; данные enum.timed_out той же строки: срок вышел — остаток идёт в следующий проход, не теряется | не больше времени блока сети (docs/FIRST_RUN.md:368) |
| dex_dex.max_cycles_memory | память процесса и число кругов «kept» в данных прохода | 10 × dex_dex.max_cycles: `200` при `20`; меньше dex_dex.max_cycles нельзя (docs/FIRST_RUN.md:369) |
| dex_dex.follow_wait_max_ms | замер «рынок не медленнее» (раздел 7) | не меньше времени блока сети (docs/FIRST_RUN.md:366) |
| venue.withdraw_ready_wait_ms [KuCoin] | журнал: сколько после покупки проходит до первого принятого вывода | для KuCoin числа нет; у Binance — `3000` (docs/FIRST_RUN.md:725, 805) |

## 3. Не включать до …

| Что | До чего | Источник |
| --- | --- | --- |
| exec.dex_buy_bound_max_pct (все площадки DEX) | ответа сервера: планы и квитанции покупок DEX за 14 дней. Потом: verify.max_price_drift_pct — не меньше этого числа, exec.dex_buy_replan_max — не меньше 1, dex.quoter_max_diff_pct ради него не поднимать | 591, src/core/buy_bound.rs:24 |
| size.bound_mode = `search` | записи сервера и суток в record: нарушений 0, тесных сверок не меньше size.bound_min_tight на пару; раньше код сам не пустит | 602, src/core/size_ready.rs |
| SashimiSwap: dex.pool_enabled = да | записи R1 и теста Т9 (docs/TASKS.md, 580-R1). Потом: «Разместить RouterLedgerAdapter в Ethereum» → «Сохранить адрес модуля», dex.kind = `v2_router_ledger_v5`. Частые строки журнала dex.router_ledger — оставить один кошелёк DEX ↔ DEX или выключить DEX. При пустой кассе стороны выхода круг не ищется | 580 |
| Займ шире одной сети и малой суммы | первой настоящей сделки займа с квитанцией | блок «З», п. 7 |
| Займ у Balancer V3 в Arbitrum | новой записи, когда остаток хранилища станет больше пробы (24.12 — 371 USDC и 0,43 WETH). Остальной займ в Arbitrum и займ v7 на Base открыты записями 24.12; исполнитель v7 и шаг WOO с v7 приняты в обеих сетях | 579 этап 4, 584 п. 9, 585 ч. 8, 596, src/venues/bsc_dex/exec/flash/records.rs:38, exec/executor/woo_proof.rs |
| dex.executor_deploy_version = `v7` и dex.v4_native_exec на Arbitrum и Base | решения владельца: записи приняты, по умолчанию не задавать | 585 ч. 8, 584 п. 9, tests/bsc_dex_executor_v7_arbitrum.rs, bsc_dex_executor_v7_base.rs |
| dex.v4_native_exec на BSC (V4 и Infinity) | сверки хеша блока записи BSC и решения владельца; Infinity на Base — записи CL в сборке (617), роутер Bin закрыт | 584, 617 |
| bankr-index-base (launch_index) | квотер откатил все 9 пулов справочника (блок Base 74339516, откат крючка) — нужен пул, который квотер считает | 605, docs/DECISIONS.md |
| angstrom-ethereum | приёмки на живом потоке подписей узла Angstrom: проба и сделка без подписи блока не идут | 605, src/venues/bsc_dex/exec/angstrom_plan.rs |
| tristero.trading (Arbitrum) | живой котировки и первого ордера владельца: подпись закрыта в коде, «да» ничего не откроет — причина на экране | 585 ч. 4, src/venues/bsc_dex/tristero/accepted.json |
| swaap.trading, renegade.trading (Arbitrum) | ключа API, ролей контрактов (*.roles), бюджетов и разрешения кошелька контракту; по умолчанию «нет» | 585 ч. 4, src/settings/catalog/dex_rfq_api.rs:19 |
| Arbitrum целиком | своего узла, замеров и шага 5 | 585 |

## 4. Изменится само после выкладки

| Что | Где | Как выключить | Источник |
| --- | --- | --- | --- |
| WooFi торгует, а не только сигналит: кошелёк с исполнителем v5 или v6 (в BSC, Arbitrum и Base — и v7) и dex.pool_implementation из записи | BSC, Base | dex.pool_enabled = нет у DEX | 596 |
| Смена dex.router на лету пересобирает подписку (исключение Т8) | все сети | — | 270 п. 1, src/venues/bsc_dex/resubscribe_rule.rs, resubscribe.rs:212 |
| Пул V4 / Infinity с крючком через исполнитель: «проходит» действует два цикла проб (не меньше двух hooks.recheck_interval_s) и только на том же коде крючка; сменился код — пул закрыт до новой пробы (и для Universal Router) | все сети, **BSC тоже** | — | 617, src/venues/bsc_dex/check/pass_clock.rs |
| Крючок-прокси не берётся продажей пути «биржа → DEX» (в кругах и покупке — берётся); сигналов через такие пулы станет меньше | все сети, **BSC тоже** | — | 617, src/venues/bsc_dex/quote/hook_code_gate.rs |
| Узел не ответил при подписке на рынок — тревога, а не тишина (исключение Т8) | все сети | событие dex.node_stalled | 282 п. 1, src/venues/bsc_dex/pools/market.rs:66 |
| Очередь узла без стада и срок пересчёта монеты | все сети | — | 582 |
| «Перепроверить» и перепроверка после отката продажи не теряются при пересподписке. На BSC-рынке меняется порядок этих заявок и отбрасывается опоздавший итог отменяемого цикла; сторож Т8 этого не видит | все сети | — | 631, src/venues/bsc_dex/check/recheck_queue.rs |
| Газ и налоги пулов DEX ↔ DEX после перезапуска — с диска, а не заново 10–21 минуту | где задана check.facts_max_age_s (eth_dex) | стереть check.facts_max_age_s | 631, src/venues/bsc_dex/check/facts_restore.rs |
| dex.pool_enabled = нет действует на лету: DEX уходит из графа и проб | все сети | — | 583, src/venues/bsc_dex/pools/dex_off.rs |
| Круги через снятую, выключенную или вечно откатывающуюся сторону не занимают мест | DEX ↔ DEX, все сети | — | 583, 597, 606, src/venues/bsc_dex/quote/cycle_uni_grade.rs:45 |
| Bancor 2.1, LLAMMA, YieldBasis, Ambient, Fluid DEX Lite — по формуле, доказанной на блоке; фоновых чтений больше | Ethereum | — | 581, docs/notes/order-requests-1223.md |
| Пауза сверки, известная до перезапуска, заново не шлётся | все сети | — | 581 |
| Сеть без живых бирж: Площадка работает сама; все уведомления проверок вселенной идут ядру | такие экземпляры | notify.event.enabled = нет для pool.quoter_paused, pool.quoter_resumed | 579 |
| Продажа на DEX учитывает свои идущие продажи других монет | все сети | — | 594, src/core/ride_cross.rs:150 |
| Разрешение Permit2, которое истечёт до продажи, продлевается заранее: до одного approve на сделку «биржа → DEX» | все сети | — | 595, src/venues/bsc_dex/wallet/approve_ahead.rs:57 |
| Treble Spot: проба налога у WETH, DEGEN, AERO проходит | Base | — | Т1, src/venues/bsc_dex/pools/treble_spot.rs:154 |
| Отсев не трогает продажу на DEX при идущей докупке; подбор входа цикла считает комиссию займа | все сети | — | 598, 599 |
| «Продано вручную» — бот сам возвращает всю сумму; кнопки у ждущей частичной покупки; отчёт скачивается с экрана «Упущено» | все сети | — | 587–590 |
| Пере-замер продажи выхода («мало на выходе») работает и на Ethereum, Base; при заданной guard.exit_gap_pct — и авто-закрытие монеты для входа. Нативная монета и обёртка не закрываются | Ethereum, Base | стереть guard.exit_gap_pct | 607, src/venues/bsc_dex/exec/exit_gap.rs |
| Монета закрывается только по налогу, измеренному на той же пробе; движение цены — строка журнала core.exit_gap. Закрытые раньше сами не откроются: в заметке «налог сейчас X% — проверьте», снять на «Монетах» | все сети | стереть guard.exit_gap_pct | 609, src/core/exit_gap_open.rs |
| Вышедший срок и отказ Permit2 на Ethereum и Base — своей причиной, а не «нет маршрута» | Ethereum, Base | — | 608, src/venues/bsc_dex/check/revert_data.rs |
| Виды запусков (umia, doppler, o1, baseline) больше не «пустой пул»: при dex.pool_enabled = да и заданной лесенке торгуют после проб | Base, Ethereum | dex.pool_enabled = нет у DEX | 605, src/venues/bsc_dex/quote/ladder_only.rs |
| Разрешение Permit2, которое токен даёт сам, в пробе через Universal Router не повторяется | все сети | — | 605, src/venues/bsc_dex/wallet/approve_sim.rs |
| Перевод USDT мог уйти: «Не ушёл — перегнать» с двумя подтверждениями вместо готовой кнопки; перевод вне сделки с неизвестным исходом ждёт «Проверено, снять» | все сети | — | 611, src/core/cash_transfer/record.rs |
| KyberSwap: своп или перевод без ясного ответа узла — «исход неизвестен» с хешем, повтора нет; Phemex: принятый вывод не повторяется | где включены | — | 611, src/venues/kyberswap/errors.rs, src/venues/phemex/transfers.rs |
| Развёртывание исполнителя, заёмщика, модуля и отзыв разрешения доводятся до конца и при закрытой вкладке; неизвестный исход — адрес контракта и «не размещайте заново» в ошибке, журнале, уведомлении | все сети | — | 610, src/api/detached.rs, src/venues/bsc_dex/exec/module/unknown.rs |
| Фоном идёт поиск пар, принимающих обмен только от своего роутера: класс Background, перед ордером запросов нет. На живом BSC тоже: пробы одной DEX — по одной симуляции, у DEX с закрытой парой — по одной на пару | все сети, и BSC | выключателя нет | 625, src/venues/bsc_dex/check/router_scan.rs, запуск — check/pass_cycle.rs |

## 5. Что смотреть первые сутки

- node.queue_load (Trade wait_max_ms, wakes_ps), core.calc_stalled, core.signal_timeout — очередь и расчёты (582).
- dex.check_progress и dex.check — ход проб; dex.quoter_favour — стороны «в нашу сторону».
- core.cycle_scan — отобранные и плохие круги, «Обмен выручки составных баз: проверок … за … мс» (579, этап 3).
- core.exit_gap — «движение цены» или закрытие по налогу (609); «Переводы USDT — исход неизвестен» и этапы «Купить газ» (611).
- dex.order_ladder — пул перед сделкой посчитан лесенкой, а не формулой; у пула — «формула не помещается в пачку: нужно N».
- При size.bound_mode = record: поле size_bound записи dex.quote_count (идёт при заданной log.quote_count_s) — тесные сверки; core.sieve_violation — нарушения, должно быть 0 (602).
- send.deposit_head_lift: сервер сверяет журнал dex.balance_event_timing (поле lifted) с balanceOf на блоке зачисления. Расхождение —
  «нет» у этой сети. На 8792 send.deposit_confirmations = 2 (ответ сервера 18.12) — подъём не действует.

## 6. Откат

- **До отката сборки, кошельки на `v7`:** прежняя сборка исполнителя и заёмщика `v7` не знает — вернуть кошельку прежние адреса исполнителя и
  заёмщика и прежнее значение `dex.executor_deploy_version`.
- **До отката сборки:** «Проверено, снять» у переводов USDT и «Купить газ» — прежняя сборка записей 611 не знает; закрыть «USDT не вернулись» и «ждёт повтора» у сделок «Продано вручную» — прежняя сборка срежет сумму до
  продаж бота (587); если sashimiswap переведён на `v2_router_ledger…` — вернуть dex.kind = `v2_fork_router_create2` (580); у `thirdfy` —
  прежний dex.kind (593).
- **8792, факты пробы на диске (631):** точка отката — 2eb9826af; она строк pool_facts не читает, перед откатом делать ничего не нужно.
- **Без сборки:** стереть настройку — check.facts_max_age_s, check.probe_parallel, check.recheck_reserve_k, check.progress_log_s,
  dex.quoter_favour_max_pct, exec.dex_buy_bound_max_pct, size.bound_mode; dex.v4_native_exec = нет. 583 по частям-коммитам не
  откатывать — только целиком.

## 7. Приложение: записи и замер на сервере (не действия владельца)

Ключи бирж серверному ИИ не нужны. Бот 8792 не останавливать, «Старт» не нажимать.

1. Узел Ethereum: `python3 tools/bsc_record/balances_skip.py --rpc http://127.0.0.1:8545` (ветка dexdex/4-balances) →
   tests/data/balances_skip/record.json; плюс настоящие ответы узла на ошибки (несуществующий блок → header not found;
   превышение диапазона eth_getLogs → −32005/иной код; 400; 429) — заменить синтетические в тесте.
2. `python3 tools/dexdex_record/cycle_stream.py --data <папка данных бота 8792> --hours 24` — тест X = 1 на потоке.
3. Строка попыток nonce с id сделки цикла + квитанция цикла (restart_cycle, оба режима).
4. `python3 tools/bsc_record/dexdex_universe.py --rpc <узел> --net bsc|base|ethereum --factory <V2> --multicall <multicall3> --hub <USDT> --hub <обёртка>` — числа enum_* (раздел 2, строки enum_*) и тест enum_on_recorded_node_answers.
5. BSC: что отдаёт eth_getLogs на диапазоне старше окна индекса (пусто или ошибка).
6. Котировка и своп обмена выручки (proceeds_convert, restart_convert) — после первых обменов.
7. dexdex_universe.py `--created "balancer_v2 <Vault> TokensRegistered(bytes32,address[],address[])" --created "uniswap_v4 <PoolManager> Initialize(bytes32,address,address,uint24,int24,address,uint160,int24)" --created "thena_fusion <фабрика Algebra> Pool(address,address,address)"`.
8. dexdex_universe.py `--net bsc --registry "curve-bsc <фабрика>" --registry "traderjoe-v2-1 <фабрика LB>" --registry "maverick-v2 <фабрика>" --registry "kyberswap_classic <фабрика>" --state "uniswap_v4 <StateView> getSlot0(bytes32) <PoolId>" --state "pancakeswap_infinity_bin <BinPoolManager> getSlot0(bytes32) <PoolId>" --state "balancer_v2 <Vault> getPoolTokens(bytes32) <poolId>" --created "balancer_v3 <Vault> PoolRegistered(...)" --created "maverick_v2 <фабрика> PoolCreated(...)"`.
9. dexdex_universe.py `--net bsc|ethereum --created "pancake_stableswap <фабрика> NewStableSwapPair(address,address,address,address,address)" --created "lista_stableswap <фабрика> NewStableSwapPair(address,address,address,address)" --created "fluid_t1 <DexFactory> LogDexDeployed(address,uint256)" --created "ring_few_v2 <фабрика Ring> PairCreated(address,address,address,uint256)"`.
10. Кредиторы для «Проверить подключение» (venues/bsc_dex/venue_lenders.rs; суд С-7-2): по BSC, Ethereum и Base, на
    одном блоке своего узла, только чтение — для каждой строки dex_dex.lenders из FIRST_RUN: eth_getCode (размер и
    keccak), вызов-признак вида (aave_v3 `FLASHLOAN_PREMIUM_TOTAL()`; balancer_v2 `getProtocolFeesCollector()`;
    balancer_v3 `getReservesOf(<якорь>)`; uniswap_v4 `protocolFeeController()`; morpho_blue `feeRecipient()`;
    pancake_infinity `getUnsettledDeltasCount()`) и чтения книги займа по якорю; плюс один отрицательный ответ на сеть:
    вызов-признак aave_v3 по адресу PoolManager Uniswap V4 (откат). Инструмент:
    `python3 tools/flash_record/flash_sim.py --rpc http://127.0.0.1:8545 --net <сеть> --token <якорь сети> --amount <единиц> --wallet <кошелёк DEX↔DEX> --wnative <обёртка> --version <v5|v6> --lender "<вид адрес>" … --out tests/data/lenders_check_<сеть>_<дата>`
    — признаки и отрицательный ответ пишет tools/flash_record/lender_probe.py в lenders.json.
11. Если блок состояния пула в плане сделки снова старше головы (случай WOO 20261219130305143: 26664579 при голове 26664581) — только
    чтение журнала и узла за 60 с до плана: записи dex.pool_refresh этого пула (при log.pool_refresh_timing = да), node.queue_load,
    core.precheck сделки (блок симуляции, выход и выручка плана); с узла — события пула и его состояние на блоке плана и на голове. Само
    по себе это не ошибка: у пула без обменов последний блок законно старый. Ошибка — если между блоком плана и головой у пула были события.

Записи займа для другой версии исполнителя — `scripts/record_flash_sim.py` (все строки dex_dex.lenders, базы dex.settlement_contract и
dex.native_wrapped, `--version` = dex.executor_deploy_version, `--rps 5`); вшиваются в tests/data и records.rs одним коммитом.

**Замер «рынок не медленнее» — только с разрешения Тиграна** (меняет настройки живого бота): dex_dex.universe_rps задана / снята, окна
по 10–15 минут, время получения логов рынком и расчёта кандидатов. По итогу — dex_dex.follow_wait_max_ms.

**Решение 624 (возврат USDT).** Настройки transfer.max_time_s [получатель] и ledger.reconcile_interval_s должны быть заданы. Первой нет —
срок тревоги «возврат USDT идёт дольше срока» и поиска после перезапуска — risk.outcome_max_s; нет обеих — тревоги не будет. Второй нет — после срока
бот дальше не ищет, запись закрывает человек.

## 8. Вопрос Тиграну

WooFi: завести настройку адреса официального IntegrationHelper (getSupportTokens — полный список базовых монет во вселенной) или
оставить как есть (только монеты, уже известные вселенной)?

Вне релиза: ветка origin/dexdex/2-universe-diag не удалена — удалить вручную, если не нужна.
