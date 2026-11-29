# Разбор журнала Base 29.11.2026 — справочник пулов, история синглтонов, WooFi, dex.router

Ветка `claude/settle-base-discovery` от `claude/settle-all` (сборка 087153750). Журнал живого бота Base 10:41–11:08 UTC.

## 1. Индексатор: «спрошено монет 0, ошибок 57 / 48 … код поставщика 10006, исчерпан лимит 10000 вызовов»

**Факт журнала.** 10:42:11 — «Список DEX: … HTTP 429 (/networks/base/dexes?page=1): код поставщика 10006, исчерпан лимит
10000 вызовов»; 10:52:12 — «спрошено монет 0, ошибок 57»; 10:59:08 — «спрошено монет 0, ошибок 48». Ни одного успешного
ответа за сессию.

**Факт документации CoinGecko.**
- «Each successful request (HTTP 200) deducts 1 credit from your monthly quota» —
  https://docs.coingecko.com/demo/reference/authentication.
- Demo — «100 calls/min»; «All requests count toward your per-minute rate limit — including 4xx and 5xx errors»; 429 —
  «Rate limit exceeded» — https://docs.coingecko.com/docs/errors-and-rate-limits.
- Кода 10006, заголовков Retry-After / x-ratelimit и времени сброса месячного счёта в официальной документации нет.
  Эндпоинт остатка счёта `/key` — только Basic и выше (https://docs.coingecko.com/reference/api-usage).

Значит, отказ «You've reached 10,000 calls limit» — не частота (лимит Demo в минуту — 100), а исчерпанный счёт вызовов.
Темпом и повтором через секунды его не обойти: пока счёт не восстановлен (сброс / тариф / другой ключ), любой запрос
получит тот же отказ.

**Что было в коде (до правки).**
- Монета с ошибкой: прежний ответ (из SQLite) не стирается, `error` у монеты, повтор через `index.error_retry_s`
  (не задана — `index.refresh_s`) — `directory/refresh.rs` (pass, ветка `Err(e)`), `due.rs` next_due. Монета не
  выпадает навсегда.
- Но проход шёл по всем монетам подряд: каждая получала 429, на каждой — повторы правила шлюза (`limit.rs`), все
  отказы — в лимит в минуту.
- Неудачный список DEX (`fetch.rs` dexes — ошибка в журнал, `Ok(())`) повторялся только через `index.refresh_s`
  (`dexes_tried` = попытка).
- Ключ `index.api_key` — один секрет на все площадки DEX (`secrets/mod.rs` KNOWN, `gt_http.rs` SECRET_KEY): месячный
  счёт и лимит в минуту делят BSC, Base, Ethereum; темп `index.requests_per_min` — у каждой площадки своя очередь.

**Исправлено (общее правило, все сети).**
- `gt_parse.rs` calls_limit, `due.rs` calls_spent — 429 с «You've reached N calls limit» (поля, уже разбираемые
  quota_detail).
- `limit.rs` — на такой отказ повтора по правилу шлюза нет.
- `refresh.rs` — проход останавливается на первом таком отказе (монеты или списка DEX); остальные монеты не
  спрашиваются, их срок не трогается — следующий проход начинает с них (сортировка по давности), повтор через
  `index.error_retry_s`. В журнале — «счёт вызовов индексатора исчерпан: проход остановлен, не спрошено монет N…».
- Неудачный список DEX — повтор через `index.error_retry_s` (`Snap.dexes_failed`).
- Отказ по частоте (429 без этого текста) — как раньше (правило шлюза, проход продолжается). Успешный путь не менялся.

**Чем закрыты пулы, пока индексатор недоступен.** Прежние ответы из SQLite, поиск по фабрикам (`index.factory_scan`:
V2, V3, Solidly, Algebra, DODO V2, WooFi-оракул, Metric, StableSwap из списка), события создания (created.rs). Синглтоны
— см. п. 2: без индексатора и истории пулы, созданные до запуска, не находятся.

**Вопрос владельцу.** Счёт Demo (10 000 вызовов) исчерпан, его делят все сети. Варианты: (а) тариф Basic и выше
(больше счёт, есть `/key` для остатка); (б) реже обновлять (`index.refresh_s`) и меньше страниц (`index.pages_per_token`)
под 10 000 в месяц на все сети: расход ≈ Σ по сетям (монет × страниц) × (30 сут / index.refresh_s); (в) отдельный ключ
на сеть — сейчас кодом не поддержан (секрет один), это доработка.

## 2. История Initialize синглтонов выключена (dex.history_scan = нет на всех площадках)

**Факт журнала.** 17 DEX Base и Aqua — «история Initialize: чтение истории на паузе — выключено (dex.history_scan)».

**Откуда пулы синглтонов без истории (факт кода).**
1. Справочник индексатора: PoolId → проверка ключа на узле (`pools/verify_v4.rs`: Infinity — poolIdToPoolKey менеджера,
   Uniswap V4 — poolKeys PositionManager; Ekubo — PoolKeyIndex, `verify_ekubo.rs`).
2. События создания после запуска — `pools/created.rs` / `created_log.rs` (Initialize менеджеров, PoolInitialized Ekubo).
3. История из SQLite, если её когда-то читали (`history_start.rs` start).
4. Ключи из настроек у части видов (`dex.infinity_pool_keys` — `infinity_seeds.rs`, ключи площадок запуска —
   `umia_seeds.rs`, `basestonk_directory.rs`, `launch_keys.rs`).
Поиск по фабрикам синглтоны не перебирает (реестра пар у менеджера нет).

**Вывод (факт кода).** Пул синглтона, созданный до запуска, которого индексатор не отдал (не знает; у Uniswap V4 — нет
позиций через PositionManager; счёт индексатора исчерпан, как сейчас на Base), и которого нет в ключах настроек, — не
находится. Для BSC и Base одинаково. Описание `dex.history_scan` («нужна только для пулов Uniswap V4 без позиций») было
неполным — исправлено в каталоге и docs/SETTINGS.md.

**Разовый догон в фоне уже есть** — это и есть `dex.history_scan` = да: чтение от блока развёртывания менеджера кусками
`dex.logs_block_batch`, место — в SQLite, дальше новые пулы событиями; выключение — пауза с сохранённым местом
(`history_v4.rs`, `history_gate.rs`). Условие: узлу нужны логи с блока развёртывания и состояние на старых блоках
(`deploy_block.rs` — бинарный поиск eth_getCode, «архивный узел»).

**Вопрос владельцу (нагрузка на узел), варианты:**
- (а) Включить `dex.history_scan` = да на Base, если узел Base архивный и хранит все логи (запрос серверу ниже). Расход:
  на каждый синглтон ⌈(текущий блок − блок развёртывания) / dex.logs_block_batch⌉ вызовов eth_getLogs, один раз; Base —
  блок раз в 2 с (43 200 блоков в сутки). Точные числа — по ответу сервера.
- (б) BSC: свой узел запущен с `--history.logs=600000` (заметки по серверу, не проверено в этой ветке) — логов старше
  ~600 000 блоков у него нет, и состояние старых блоков обрезано; догон с блока развёртывания на своём узле BSC
  невозможен. Нужен архивный провайдер на разовый догон — отдельная настройка адреса узла истории (доработка) — или
  оставить как есть (индексатор + события).
- (в) Оставить как есть и восстановить индексатор (п. 1) — тогда теряются только пулы, которых индексатор не знает.

## 3. WooFi Base: «котируемая монета WooPPV2 USDC ≠ встречный токен WETH»

**Факт.** 10:58:22 — пул из справочника `woofi-swap@base` 0x5520385b… (WooPPV2), монета 0xcbB7C000… (cbBTC), встречный
WETH: отклонён — quoteToken() контракта = USDC (0x833589fc…).

**Отклонение верное.** WooPPV2 — один контракт, пара — (монета, quoteToken() контракта); `verify_woo.rs` woo принимает
пару только при quote = встречный токен (IWooPPV2.sol L67 quoteToken). Пара cbBTC/WETH у индексатора — обмен через два
плеча (cbBTC→USDC→WETH) внутри контракта, ребром «монета — USDC» она не является.

**Пары «монета — USDC» находятся** поиском по фабрикам (оракул `dex.oracle`, state(монета)) — `factory_calls.rs`
(WooFi: «реестр» — оракул), при `index.factory_scan` = да и USDC среди встречных токенов подписки Base.

**Найдено рядом (не правил — решает Тигран).** В `config/first_run_dex.json` у `woofi-swap@base` нет `dex.multi_pair`.
Без него (решение 305) все пары WooFi одного контракта — одна строка справочника: проход берёт ОДНУ пару на весь контракт
(`multi_pair.rs` dir_key / woo_pairs). В SETTINGS_CASES у dex.multi_pair — «совета нет, решает Тигран» (влияет на
торговлю). Вопрос: поставить `dex.multi_pair` = да у woofi-swap@base (и у WooFi BSC, если не стоит)?

## 4. «WETH() роутера не прочитан: Не задана настройка dex.router» — eulerswap-v1/v2-base, omni-exchange-v2-base

**Факт кода.** Запись даёт `pools/mids.rs` router_weths — спрашивает WETH() у dex.router каждого вида с Proto::V2 и
tradable; обёртка берётся из dex.native_wrapped (задана на Base). Исполнение этих DEX dex.router не использует:
- eulerswap_v1 / eulerswap_v2: прямой путь — EulerSwapPeriphery по `dex.quoter` (`exec/stabull_plan.rs`,
  `exec/euler_wallet.rs` checked: ветка dex.router — только у видов с модулем-исполнителем ExecKind::Balancer, т. е.
  `*_module`); исполнитель — шаг UniV4 крючка через PoolManager (`exec/executor/entry.rs`, `pools/exec_kind.rs`).
- v2_omni_universal: Universal Router `dex.universal_router` + Permit2 (`exec/chain.rs` routed_command → `pools/omni_ur.rs`).

**Вывод.** dex.router этим DEX не нужен, исполнение не теряется; значения в config не добавлялись. Запись Info —
шум (у этих видов нет классического роутера V2 с WETH()).

## Запросы к серверному ИИ

1. Настройки по площадкам bsc_dex, base_dex, eth_dex: `index.requests_per_min`, `index.refresh_s`, `index.error_retry_s`,
   `index.pages_per_token`, `index.factory_scan`, `index.key_header`; число монет справочника по каждой площадке.
2. Узел Base (127.0.0.1:8547): клиент и режим (архив / полный, хранение логов, флаги запуска); `eth_blockNumber`;
   `eth_getCode 0x498581ff718922c3f8e6a244956af099b2652b2b` на блоке 25 000 000; `eth_getLogs` по этому адресу на
   диапазоне в 1000 блоков около блока 25 000 000 — ответ или ошибка.
3. Узел BSC: подтвердить флаг `--history.logs` и режим состояния.
4. База бота: `dex.multi_pair` у woofi-swap@base и у WooFi BSC; в справочнике пулов base_dex — строки woofi-swap@base со
   статусом «взят» (сколько пар).
