# Памятка релиза DEX ↔ DEX для всех сетей (решения 563–573), 18.12.2026

Ветки dexdex/0…7 (этап 8 — релизная ветка: слияние 1–7, регресс сделок и регресс сигналов DEX ↔ DEX «до/после», сборка
linux.yml). Здесь — что настроить и включить ПОСЛЕ выкладки, по порядку; источник каждого пункта — проект DEX↔DEX
(ревизия 14), решения судьи и код (file:line). Порядок релиза владельца: одна сборка → Тигран ставит на сервер →
настройки выставляются через интерфейс → Тигран запускает. Сумм прибыли нет. Копия этой памятки — документ проекта
claude/release-dex-all-checklist.md (обновляет владелец системы: из ветки он недоступен).

## 1. Профиль dex_dex.bridged_usdt у живого BSC — проверить первым

- Проект 4.1.5 требовал первым пунктом задать профиль якоря. **Факт этапа 5:** якорь USD-монеты сети для циклов
  вселенной — НЕ профиль dex_dex.bridged_usdt, а расчётная монета площадки: venue.quote_asset + закреплённый контракт
  (без бирж — dex.settlement_contract) — quote/usd_anchor.rs:4-7, :26-36; критик принял (review-5 §3). Профиль остаётся
  прежним механизмом физического USDT (касса Base, pools/cycle_cash.rs).
- Что сделать на живом BSC: профиль dex_dex.bridged_usdt **не задавать ради якоря**; проверить на экране «Настройки»,
  что venue.quote_asset [bsc_dex] = USDT и её контракт `0x55d398326f99059fF775485246999027B3197955` заданы и совпадают с
  dex.net_currency — при расхождении бот пишет предупреждение в журнал dex.universe при старте задачи циклов
  (venue_scan.rs:64-79). Якоря нет — циклы только сигналами с причиной «не задан якорь USD-монеты сети».

## 2. Кредиторы — dex_dex.lenders (режим займа)

Значения — docs/FIRST_RUN.md, раздел «DEX ↔ DEX без бирж» (адреса по официальным источникам, проект 4.4):
- BSC: aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB; uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df;
  morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a; pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4.
  Balancer V2 на BSC не ставить — Vault практически пуст (факт узла 17.12).
- Ethereum и Base — строки FIRST_RUN; Arbitrum — сеть не включается (решение владельца), строки на будущее.
- Не задана — режима займа нет, циклы только «с кошелька» (как раньше).
- После записи — «Площадки» → «DEX ↔ DEX: вселенная пулов» → «Проверить подключение» кредиторов: по строке код по
  адресу, вид отвечает своему вызову, комиссия, доступно по якорю (только чтение, суд С-7-1).

## 3. Заёмщик FlashCycle — развёртывание только Тигран, кнопкой

1. До развёртывания — запись живой симуляции по кредиторам сети (п. 10, команда 6): без неё развёртывание в сети
   запрещено (exec/flash/deploy_gate.rs); summary.json записи вшивается в RECORDS deploy_gate.rs (коммит разработчика).
2. «Маппинг кошельков» → кошелёк строки DEX ↔ DEX → «Заёмщик FlashCycle» → оценка → **«Развернуть заёмщик» нажимает
   Тигран** (подтверждение SHA-256 и адреса обёртки) → «Проверить подключение» → «Записать после проверки».
3. У каждого кошелька списка DEX ↔ DEX — свой заёмщик и газ (решение 573). Кошелёк с заёмщиком нельзя привязать к
   бирже (Б3), ему — только сигналы займа (З3).

## 4. risk.max_daily_loss_usd пары dex_dex

- Обязательна в режиме займа и при двух и больше кошельках в списке: не задана — циклы не открываются с причиной
  «не задан risk.max_daily_loss_usd пары …» в журнале сигналов и на экране (суд Р4; core/day_reserve.rs required).
- Значение — решает Тигран: дневной убыток циклов (газ откатов + комиссии займа, резерв худшего убытка до отправки).

## 5. dex_dex.enum_max_branches, dex_dex.enum_max_ms, dex_dex.max_cycles_memory — по замерам, РАНЬШЕ службы вселенной (п. 6)

- Путь циклов по вселенной включается, только когда она готова считать (universe_link::live → universe_ready.rs
  why_not, суды С-7-1, С-7-2, С-8-2, С-8-4, С-8-5): служба вселенной работает (Universe.running); заданы
  enum_max_branches, enum_max_ms, money.max_per_trade_usd; есть якорь; **dex_dex.max_cycles_memory задана и не меньше
  dex_dex.max_cycles** (cycle_wait.rs memory_cap; ориентир — 10 × max_cycles, решает Тигран; без неё вселенная не
  включится); балансы баз прочитаны хотя бы у одного кошелька «DEX ↔ DEX» (cycle_held.rs; кошельков нет — не
  проверяется); при фоновом графе — его снимок опубликован, на текущем якоре, не отстал. Не готова — циклы идут
  прежним путём по рынку, переход пишется в журнал dex.universe одной записью; на время первой сборки графа, после
  смены якоря и после остановки службы на ходу (снимок снимается, С-8-4) — тоже прежний путь. Поэтому порядок
  пп. 5 → 6 → 8 не теряет сигналов DEX ↔ DEX живого BSC ни на одном шаге; enum_* и max_cycles_memory задаются первыми,
  чтобы путь вселенной заработал сразу после п. 8.
- **Режим кошелька — база с кошелька (суд С-8-1):** на пути вселенной сигнал режима кошелька только с базой из
  dex_dex.base_tokens, которая есть (balanceOf > 0) хотя бы у одного кошелька «DEX ↔ DEX» (cycle_bases.rs:95).
  Прежний путь давал сигналы по всем base_tokens независимо от баланса. После п. 8 круги с базами, которых нет ни на
  одном кошельке, сигналом режима кошелька не показываются — держать на кошельке базы, по которым нужны сигналы.
- Предел кругов (суд С-8-5): к расчёту — dex_dex.max_cycles на каждую базу (как у прежнего пути), в памяти — до
  dex_dex.max_cycles_memory лучших на базу: вытесненный круг с неизменёнными пулами не теряется; режим займа —
  max_cycles на каждую базу base_tokens и один общий на прочие базы займа.
- Тесты на записях (CI): tests/dexdex_bases.rs — кошелёк только с USDT → все сигналы режима кошелька с базой USDT;
  USD-прибыль при одном верхе входа: есть сигнал у прежнего пути → есть у вселенной и не ниже; тикер базы из symbol();
  сделка цикла по пулам рынка одинакова при Ctx::universe = нет/да. tests/dexdex_wallets_bases.rs — сбой пары
  «кошелёк, база» пропускает только пару; не прочитан ни один кошелёк → не готова; X > 1 — первый свободный кошелёк с
  базой. tests/dexdex_memory_cap.rs — по каждой базе k-й лучший круг вселенной не хуже k-го прежнего пути при
  max_cycles = 1 и 2; вытесненный круг считается во втором проходе; займ; без max_cycles_memory — не готова.
  tests/dexdex_universe_stop.rs — остановка службы → прежний путь, снимок снят, задачи сеанса погашены; повторный
  старт — один комплект задач. tests/dexdex_signals_before_after.rs — регресс «до/после» (этап 8).
- Замер этапа 5 (tests/dexdex_enum.rs, запись routes_2026-10-29, шесть пулов BSC): 25 раскрытых ветвей на 6 изменённых
  рёбер, до 3 кругов на ребро, 0,5 мс на проход. Для вселенной BSC (миллионы пар, хабы) числа нет — нужна запись
  dexdex_universe.py с сервера (п. 10, команда 4); до неё значение решает Тигран, enum_max_ms — не больше времени блока
  сети. Отрезанное пределами видно: экран вселенной (итог прохода) и журнал core.cycle_scan.

## 6. cpu.threads_max, dex_dex.universe_rps, dex_dex.universe_batch, dex_dex.follow_wait_max_ms — служба вселенной

После п. 5. Без любой из четырёх служба вселенной не стартует, причина — на «Площадки» → «DEX ↔ DEX: вселенная пулов» (Д2;
follow_wait_max_ms обязательна с С-2б-5 — сняли на ходу, служба останавливается).

| Настройка | BSC с биржами (живой бот) | BSC без бирж | Ethereum | Base |
| --- | --- | --- | --- | --- |
| dex_dex.universe_batch | `50` (пачка 4,6 мс на узле) | `100` (6,2 мс) | `100` (1,1 мс) | `100` (1,1 мс) |
| dex_dex.universe_rps | `100` (уступка рынку почти всё время, граф — засев, решение 572) | `1000` | `1000` | `1000` |
| cpu.threads_max | по разделу «Счёт процессора» FIRST_RUN — по потокам своего сервера | то же | то же | то же |
| dex_dex.follow_wait_max_ms | не меньше времени блока сети; точное — по замеру п. 11 | то же | то же | то же |

Платный узел — universe_rps не задавать. Замер Multicall3 — node-facts 17.12 (медиана 20 замеров).

## 7. ledger.reconcile_confirm_rounds = 2 на боте 8792

Автоснятие паузы кошелька (в том числе «N откатов циклов подряд» — core/cycle_errors.rs) — после стольких чистых
кругов сверки (reconcile_wallet.rs maybe_lift; проект 4.6). Выставить `2` через интерфейс («Настройки» → «Переводы и
контроль»).

## 8. dex.graph_background = да — путь вселенной в экземпляре с биржами

Путь циклов по вселенной в экземпляре с биржами — только при фоновом графе (dex.graph_background = да и запущен
владелец графа вселенной; universe_link.rs:96-103, суд С-5-2) и готовой вселенной (п. 5); иначе — прежний путь по рынку.
Что стоит на живом BSC сейчас — не проверял (FIRST_RUN советует «да» при dex.router_mode = graph); если уже «да», путь
вселенной включится сразу после п. 6, сигналы не пропадают (п. 5). Экземпляр без бирж — свой сеанс, настройка не нужна.

## 9. Остальное после выкладки

- dex_dex.proceeds_token: BSC — `USDT 0x55d398326f99059fF775485246999027B3197955`; Base — `USDC 0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`;
  Ethereum — USDT `0xdAC17F958D2ee523a2206206994597C13D831ec7` (бот Ethereum торгует в USDT — решение владельца 17.12)
  или USDC по выбору Тиграна. dex_dex.convert_gas_max_pct — `5`. Не заданы — выручка остаётся в базе (причина на
  блоке «Копилка выручки»).
- **Сообщить Тиграну (проект 4.7):** мелкая выручка копится, пока обмен не окупится: газ обмена $0,10 при 5 % — обмен
  пойдёт, когда в копилке наберётся от $2. Обмен — только в проходе без цикла (цикл приоритетнее).
- dex_dex.size_step_usd — `1`.
- Экземпляр только DEX ↔ DEX — обязательные money.* / risk.*, X кошельков (газ, исполнитель, заёмщик у каждого) —
  docs/FIRST_RUN.md, разделы «Экземпляр только DEX ↔ DEX» и «X кошельков DEX ↔ DEX».
- Временная ветка origin/dexdex/2-universe-diag не удалена (среда: прокси/403) — удалить вручную.

## 10. Запись серверным ИИ (общий промпт судьи, judge.md, пп. 1–11; отдать один раз)

1. Узел Ethereum: `python3 tools/bsc_record/balances_skip.py --rpc http://127.0.0.1:8545` (ветка dexdex/4-balances) →
   tests/data/balances_skip/record.json; плюс настоящие ответы узла на ошибки (несуществующий блок → header not found;
   превышение диапазона eth_getLogs → −32005/иной код; 400; 429) — заменить синтетические в тесте.
2. `python3 tools/dexdex_record/cycle_stream.py --data <папка данных бота 8792> --hours 24` — тест X = 1 на потоке.
3. Строка попыток nonce с id сделки цикла + квитанция цикла (restart_cycle, оба режима).
4. `python3 tools/bsc_record/dexdex_universe.py --rpc <узел> --net bsc|base|ethereum --factory <V2> --multicall <multicall3> --hub <USDT> --hub <обёртка>` — числа enum_* (п. 6) и тест enum_on_recorded_node_answers.
5. BSC: что отдаёт eth_getLogs на диапазоне старше окна индекса (пусто или ошибка).
6. `python3 tools/flash_record/flash_sim.py --rpc http://127.0.0.1:8545 --net bsc --token <база> --amount <единиц> --wallet <кошелёк DEX↔DEX> --wnative <WBNB> --version v6 --lender "aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB" --lender "uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df" --lender "morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a" --lender "pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4"`, затем Ethereum и Base со своими кредиторами → tests/data/flash_v1_<сеть>_live_<дата>/ (п. 3).
7. Котировка и своп обмена выручки (proceeds_convert, restart_convert) — после первых обменов.
8. dexdex_universe.py `--created "balancer_v2 <Vault> TokensRegistered(bytes32,address[],address[])" --created "uniswap_v4 <PoolManager> Initialize(bytes32,address,address,uint24,int24,address,uint160,int24)" --created "thena_fusion <фабрика Algebra> Pool(address,address,address)"`.
9. dexdex_universe.py `--net bsc --registry "curve-bsc <фабрика>" --registry "traderjoe-v2-1 <фабрика LB>" --registry "maverick-v2 <фабрика>" --registry "kyberswap_classic <фабрика>" --state "uniswap_v4 <StateView> getSlot0(bytes32) <PoolId>" --state "pancakeswap_infinity_bin <BinPoolManager> getSlot0(bytes32) <PoolId>" --state "balancer_v2 <Vault> getPoolTokens(bytes32) <poolId>" --created "balancer_v3 <Vault> PoolRegistered(...)" --created "maverick_v2 <фабрика> PoolCreated(...)"`.
10. dexdex_universe.py `--net bsc|ethereum --created "pancake_stableswap <фабрика> NewStableSwapPair(address,address,address,address,address)" --created "lista_stableswap <фабрика> NewStableSwapPair(address,address,address,address)" --created "fluid_t1 <DexFactory> LogDexDeployed(address,uint256)" --created "ring_few_v2 <фабрика Ring> PairCreated(address,address,address,uint256)"`.

11. Кредиторы для «Проверить подключение» (venues/bsc_dex/venue_lenders.rs; суд С-7-2): по BSC, Ethereum и Base, на
    одном блоке своего узла, только чтение — для каждой строки dex_dex.lenders из FIRST_RUN: eth_getCode (размер и
    keccak), вызов-признак вида (aave_v3 `FLASHLOAN_PREMIUM_TOTAL()`; balancer_v2 `getProtocolFeesCollector()`;
    balancer_v3 `getReservesOf(<якорь>)`; uniswap_v4 `protocolFeeController()`; morpho_blue `feeRecipient()`;
    pancake_infinity `getUnsettledDeltasCount()`) и чтения книги займа по якорю; плюс один отрицательный ответ на сеть:
    вызов-признак aave_v3 по адресу PoolManager Uniswap V4 (откат). Тот же инструмент, что команда 6 (второго прохода
    нет): `python3 tools/flash_record/flash_sim.py <аргументы команды 6, --token <якорь сети>> --out tests/data/lenders_check_<сеть>_<дата>`
    — признаки и отрицательный ответ пишет tools/flash_record/lender_probe.py в lenders.json.

Ключи бирж серверному ИИ не нужны (только узел и папка данных). Бот 8792 не останавливать, «Старт» не нажимать.

## 11. Замер «рынок не медленнее» на сервере — ТОЛЬКО с разрешения Тиграна

Суд С-2б-4: при выкладке — служба вселенной вкл/выкл (dex_dex.universe_rps задана / снята), окна по 10–15 минут,
переключения потока arb-universe-follow; сравнить время получения логов рынком и время расчёта кандидатов. Настройки
живого бота меняет владелец — без разрешения Тиграна не начинать. По итогу — значение dex_dex.follow_wait_max_ms.

## 12. Открыто — вопрос Тиграну

- WooFi: официальный IntegrationHelper.getSupportTokens() дал бы полный список базовых монет WooFi во вселенной; для
  него нужна новая настройка адреса помощника. Сейчас базовые WooFi — только монеты, уже известные вселенной (2г).
  Варианты: (а) завести настройку адреса помощника (+ полный список базовых); (б) оставить как есть.

## 13. Перенос release-1216 (ветка claude/release-1218-port) — настройки цепочки B

- manual.market_loss_slack_pp — **задать явно** `5` (совет Тиграна 13.12, решение 521; вкладка «Настройки», группа «Застрявшие монеты»). Значения по умолчанию нет (судья 18.12, Н7): не задана — ручная «Да, продать по рынку» ордер не шлёт и отвечает причиной. Сообщить владельцу.
- venue.withdraw_ready_wait_ms [kucoin] — после релиза включить (решение 574, бывш. 529 release-1216; docs/TASKS.md 574-г), значение — решает Тигран.
- Тесты М/Д цепочки B (проверено только тестами, теоретически): 575 тест 7 (withdraw_test_venue.rs), 521 Н7 (sell_band_cmd_tests.rs), 528 разбор withdraw_ready Bybit/OKX и Т2 (route_funds_chain_528.rs), 574 (пример документации).
