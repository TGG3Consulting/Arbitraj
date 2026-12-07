# Повторное взятие замков — разбор класса (ветка claude/settle-lock-audit, 29.11.2026)

Повод — живой бот, сборка 8e2672253, зависание 29.11.2026 14:17:26 UTC: DirCtx::build_with (src/core/dirctx.rs) держал
`rd(&core.inner.coins)` до конца сборки, а `usdt_chain::return_net → transfers::network` брал чтение той же блокировки
ещё раз; std RwLock на Linux при ждущем писателе (`core::rebuild`, `*wr(&inner.coins) = …`) повторное чтение не даёт —
взаимная блокировка всех рабочих потоков. Исправлено в e8fe375c5 (`drop(coins)` после копий a и b).

## Что проверено (весь src/, 3380 файлов)

Сканер по исходникам (эвристический, вне репозитория): все взятия `rd/wr/lk(…)`, `.read()/.write()/.lock()` (std и
tokio), помощники, возвращающие guard (`fn lock(&self) -> MutexGuard`, `Registry::read`, `memo()` …); область удержания
guard — `let g = …;` до конца блока или `drop(g)`, `match`/`if let`/`for`/`while let` — до конца их блока, условие
`if`/`while` — до `{`, иначе — до конца оператора; аргументы `spawn(…)` исключены (другая задача). Внутри области —
прямые повторные взятия и вызовы, транзитивно (функции по пути `m::f`, `Type::f`, реэкспорт `pub use`, методы `self.f`,
методы полей по типу поля структуры, единственные по имени методы). Ключ замка — поле (`inner.coins` → `coins`, у
`self.x` — `Тип.x`). Проверка сканера — на исходнике до e8fe375c5: находит ровно цепочку
`dirctx.rs:175 rd(coins) → строка 323 usdt_chain::return_net → transfers::network`.

Итог (после e8fe375c5):
- **Повторное взятие той же блокировки (RwLock/Mutex), прямо или через вызовы — не найдено ни одного места.** Все
  срабатывания сканера разобраны вручную и оказались ложными: `reqwest .post(url)` принят за `Ready::post`
  (chain_seen.rs verify_http), универсальный помощник `lock(&x)` с разными аргументами (core/withdraw_limit.rs reserve:
  `windows`, затем `next` — разные замки), `HashMap::clear`/`Run::close`, принятые за одноимённые методы.
- **std-guard через `.await` — не найдено** (два срабатывания — замок внутри `tokio::spawn(async move { … })`:
  hashflow/availability.rs Cache::get, pools/depth_log.rs after).
- **Разный порядок двух замков (A→B и B→A) — циклов нет** (342 ребра «под A берётся B»). Задокументированные порядки
  соблюдены: `active → manual_waits` (coin_ride::take_settlement → manual_wait_pause::claim), `active → rides`,
  `coins → networks / tickers / kinds / market`, `deals → kinds`, `Registry.inner → graph_changes` (отметка под
  замком записи реестра, решение 308).

Особое внимание (вручную):
- `core.inner.coins / networks / kinds / deals` — все области удержания (около 90) и вызовы в них: повторов нет.
  `transfers::network` держит `coins` до конца (ticker_on, rd(networks), own_name) — повторного чтения нет.
- Реестр пулов `Registry` (pools/registry.rs): `update` выполняет функцию вызывающего под замком записи — все вызовы
  (около 40) передают функции только над `&mut Entry` (events::apply, set_fee, put, set — без реестра); `set_verified`
  (pools/quoter_marks.rs) снимает замок карты отметок до `update`; `put_observed`, `retain`, `touch` — замок графа
  `changes` под замком реестра, обратного порядка нет.
- `check/state.rs` Checks: `update_pool(_if)` → PoolFactsStore::update (Mutex писателя, функция вызывающего под ним) —
  функции вызывающих только правят `PoolFacts`; чтения фактов без замка (ArcSwap).
- Хранилище настроек `Store`: чтение — снимок ArcSwap без замка (решение 409); `Snapshot::update` и `mark_now` — функция
  под Mutex писателя, внутри нет повторного `update`/`mark_now`; `CoinAliases.map` — короткие чтения.
- `depth_book.rs` (rate_memo): `match self.read().get(r)` держит чтение только на копии полей; запись — отдельным
  блоком, `depth_log::after` — после него.
- `secrets/vault.rs`: короткие чтения `keys`, писатель — `tokio::Mutex` + короткая запись.

## Что сделано

- Сторож `tests/core_lock_reentry_guard.rs` (+ `tests/lock_scan/`): для всех полей Inner под `RwLock`/`Mutex`
  (src/core/inner.rs, без списка в тесте) — под удерживаемым guard функция ядра и вызываемые по пути функции ядра
  не берут замок того же поля. Второй тест берёт настоящий исходник ядра без `drop(coins)` в dirctx.rs и требует
  найти цепочку `dirctx.rs → usdt_chain::return_net → transfers::network` — сторож не пустой.
- Правок кода нет: других мест класса не найдено.

## Чего сторож не видит

Вызовы методов (`x.f(`), замыкания, объявленные до guard, трейт-объекты (шлюз → адаптер), код вне src/core. Их
проверил разовый разбор выше; при новом коде такого вида — сокращать область guard (копия и `drop` до вызова).

## Наблюдение (не исправлялось)

В стеке зависания среди ждущих чтения назван `bsc_dex::ctx::Ctx::limits`. По коду Ctx::limits → global_int →
Store::integer → resolve → снимок ArcSwap (get_exact) — std RwLock не берёт и `core.inner.coins` не читает. Если в дампе
он действительно стоит на чтении RwLock — это другой замок (или кадр подписан неточно); проверить по адресу замка в дампе.
