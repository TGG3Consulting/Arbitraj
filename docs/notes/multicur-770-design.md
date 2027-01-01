# Решение 770 — проект: несколько основных валют у биржи

Этап 2, автор — архитектор. 28.12.2026, третья редакция: внесены 38 замечаний critique-1.md, 17 замечаний critique-2.md и решения judge-2.md (раздел 16). Ветка `claude/multicur-770`, код `867f8814e`; код и git не менялись. Обязательные входы: ROADMAP.md (С1–С11, Д1–Д13, К1–К34), judge-1.md, judge-2.md, opponent.md, research.md, critique-1.md, critique-2.md, cex-docs.md.

## Оглавление
1. Суть на одной странице
2. Модель данных
3. Настройки и K
4. Где K входит в сумму
5. Маршрут денег: выбор R, две пары одной монеты, случаи Д1–Д13 с числами, проход бота Base
6. Автомат обмена и возврата
7. Старая база, новая база, откат
8. Ошибка брони KuCoin у бота Base
9. Подписки, лимиты каналов, прогрев ставок, смена списка
10. Скорость
11. Экран, Telegram, API, отчёты
12. Пакеты П0–П9 и сторожа
13. WIRING: 185 мест
14. Соответствие: К1–К34, 46 замечаний, слова владельца
15. Что не проверено, риски, вопросы
16. Замечания критика, круги 1 и 2: где исправлено

**Обозначения.** Пути — от `src/`, если не сказано иное. База проверки — ветка `claude/multicur-770`, HEAD `867f8814e`.
V — валюта пары биржи, D — валюта сети (на DEX), R — валюта возврата, K — коэффициент. «Список» — основные валюты биржи.
«Основная» — валюта, которую означает запись без подписи валюты (раздел 2.2). «Гипотеза» — не доказано.
Бирж в решении — 13. CoinEx закрыта 22.12.2026 и из 770 исключена (слово владельца): в её файлах только правки, без которых не соберётся.

## 1. Суть

**Сейчас в коде.** Валюта биржи одна: `venue.quote_asset` (settings/catalog/base.rs:138). Направление её не знает (core/types/market.rs:97).
Разные валюты сторон — отказ (core/dirctx.rs:191), валюта биржи не равна валюте сети — отказ (core/net_cash.rs:91).

**Меняется.**
1. У биржи появляется список валют. Пары ко всем валютам списка — отдельные ситуации: свой стакан, свои правила, свой сигнал, свой баланс.
2. Валюта пары — часть направления, стакана, котировки, запроса ордера и записи исполнения.
3. Котировки и стаканы приводятся к валюте сети D через K **в одной обёртке** — `core/ask.rs`. Мимо неё ядро площадку о цене не спрашивает (раздел 4.2).
   Факт исполнения приводится при записи в учёт. Дальше формулы прежние. Цена и бюджет самого ордера остаются в валюте пары.
4. До сделки бот выбирает валюту возврата R. Нет R — направления нет, причина на экране.
5. После сделки, только если нужно, — обмен на сумму этой сделки: на бирже и/или на кошельке. Это отдельное состояние в базе. Резерв стоит на обеих
   валютах обмена. Свой ID ордера обмена записан в базу до отправки. После обрыва бот сам ищет ордер; обменивает заново только после перезапуска и по доказательству (6.6). Сделка «закрыта» только после обмена.
6. K у каждой биржи свой: бот обновляет его сам раз в 3 часа или человек вводит вручную по галочке.

**Остаётся.** `venue.quote_asset` DEX одна. На кошельке DEX лежит D; R на нём только проходом. DEX ↔ DEX не меняется.
Лимиты, пороги и итоги — в валюте сети. Автоперегонов и выравнивания нет.

**Главный выключатель — сам список.** Настройка `venue.quote_list` не задана ни у одной стороны — работает прежний код: те же проверки, те же
отказы, тот же JSON. Ни одна новая ветка не выполняется. Так держится «одна валюта — один в один» (К9, К18), в том числе для процесса с двумя сетями.

**Три опорных решения и почему.**
| Решение | Почему так |
|---|---|
| Перевод через K — в обёртке над вызовом площадки, а не внутри формул | costs_exit.rs, sieve.rs, size_market.rs, size_loss_judge.rs, bound_in.rs сравнивают `cx.quote[0]` и `cx.quote[1]`. Обёртка отдаёт им D, и ускорения работают (№35). Обойти её не даёт тип `Pair`: его создаёт только ask.rs |
| Валюта без подписи = основная, канонический вид | Так в проекте уже сделана сеть монеты: `chain = None` (core/types/market.rs, решение 430). Старые записи читаются и равны новым |
| Обмен — состояние части возврата, а не отдельная сделка | Одна карточка, один итог, резерв виден там же, где резерв возврата. Прежний круг ломался на двух карточках (505) и потерянном остатке (504) |

**Чего из прежнего круга не повторяем.** Котировок обмена по REST в расчёте (513). Сравнения цены обмена с ценой входа (506). Отдачи человеку
из-за нашего ценового допуска (508). Второй карточки (505). Остатка без возврата (504). Удаления записи своего ID до отправки (539).

## 2. Модель данных

### 2.1. Новые типы — `core/types/cash.rs`
```rust
/// Валюта пары на площадке. Читается ТОЛЬКО вместе с площадкой.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub enum Cash {
    #[default]
    Base,                      // основная валюта площадки; в JSON не пишется
    Named(Arc<str>),           // другая валюта списка биржи: "USDC"
    Token(Box<(Arc<str>, Address)>),  // только в вызове DEX: продать за эту монету сети; в коробке — Cash 24 байта (критик, М4)
}
impl Cash { pub fn is_base(&self) -> bool }

/// Монета и валюта пары для вызова площадки. Deref<Target = Asset>: тела адаптеров читают `pair.ticker` как раньше.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Pair { asset: Asset, cash: Cash }   // поля закрыты; Pair::new — pub(crate)
impl Pair { #[doc(hidden)] pub fn for_test(a: &Asset, cash: Cash) -> Pair }   // папка tests/ — отдельные программы, pub(crate) им не виден

// core/types/px.rs — цена пары и цена в D: РАЗНЫЕ типы, From и арифметики между ними нет
pub struct OwnPx(Decimal);      // цена в валюте пары. Уходит в ордер, бронь, сверку с правилами пары
pub struct UnitPx(Decimal);     // цена в D. Идёт в расчёт, лимиты, сравнения
pub struct Px { pub own: OwnPx, pub unit: UnitPx }
pub struct OwnBook<'a>(…);      // levels(), best(), deepest(), walk() → OwnPx
pub struct UnitBook<'a>(…);     // то же → UnitPx; одна валюта — ссылка на тот же стакан, без копии
```
`TradeRequest.worst_price`, `LocalSellOrder.{worst, best_bid}`, `Lot.price` (core/sell_split.rs) — `OwnPx`; `Calc.buy_worst` — `UnitPx`. Перепутать не даёт сборка. В JSON оба пишутся числом, как сейчас
(`#[serde(transparent)]`). `OwnPx::new` зовут только ask.rs, worst.rs, адаптеры и чтение записей; для tests/ есть `OwnPx::for_test`. Суммы денег (`spend_max`, выручка) остаются `Decimal`: их держит сторож 4.3.
Контракт площадки принимает `&Pair`, а не `&Asset`. Создавать `Pair` вправе только `core/ask.rs`, подписка и надзор потока (subscribe.rs, sub_state.rs, feed_hold.rs,
feed_watch_act.rs, feed_rest_book.rs) и сами адаптеры. Это держит сторож `tests/ask_door_guard_770.rs`; без `Pair` вызов площадки не соберётся.
`for_test` в `src` вне `#[cfg(test)]` — красный.
В телах адаптеров `asset.clone()` от `&Pair` даёт `Pair`, а не `Asset` (М4): такие места переписываются на `pair.asset().clone()`; их показывает сборка. Поиск даёт 16 в MEXC, KuCoin и BingX.
JSON: `Named` — строка `"USDC"`, `Token` — `"USDC 0x…"`. `Clone` у `Base` бесплатен, у остальных — счётчик ссылок: горячий путь не дорожает.

**Где подпись ставится.** Только функцией `settings/venue_quotes.rs::tag(store, venue, ticker) -> Cash`: тикер равен основной — `Base`, иначе
`Named`. Обратно — `name(store, venue, &Cash) -> String`. Строить `Cash::Named` в других файлах запрещает тест-сторож
`tests/cash_tag_guard_770.rs`. Это тот же вид ошибки, что нашёл аудит 28.11 у сети монеты (неканонический вид — «разные» монеты).

### 2.2. Что значит «основная» и почему она не сдвинется
- Основная валюта биржи = значение `venue.quote_asset` этой биржи. Это «валюта записей без подписи».
- Пока `venue.quote_list` у биржи ни разу не задавали, `venue.quote_asset` меняется как сейчас.
- Первая запись списка ставит отметку `venue.quote_base_fixed` («список был») — тикер основной валюты. После отката прежняя сборка отметки не знает; сменили или очистили там `venue.quote_asset` — новых сделок на бирже нет, причина на экране и в журнале, вернуть тикер отметки можно (`drift`, критик П1.1, О1). С ней `venue.quote_asset` биржи **не меняется больше никогда**, даже если
  список потом удалили: незавершённые возвраты без подписи валюты и старые записи читаются по ней. Проверка — в `settings/store.rs::set_checked` (:241), текст
  «валюты биржи меняются в списке; эта настройка хранит смысл старых записей». Порядок в списке ни на что не влияет.
- Отметка служебная: на экране её нет, руками и импортом не снимается.
- Основную валюту можно убрать из списка: пары к ней не торгуются, а смысл старых записей сохраняется.
- Порядок записи: `venue.quote_asset` (если пуста — первый элемент списка), отметка, список. Сбой между записями оставляет одну валюту — прежняя
  торговля.
- Удалили список — биржа торгует одной основной валютой. Нужна другая — задают список из неё одной.
- У площадки DEX `Base` — всегда её `venue.quote_asset`. Списка у неё нет.

### 2.3. Поля
Все новые поля: `#[serde(default, skip_serializing_if = …)]`, место — в конце структуры.

| Структура | Файл | Новое поле | Что значит |
|---|---|---|---|
| `Direction` | core/types/market.rs:97 | `buy_cash: Cash`, `sell_cash: Cash` | валюта покупки и продажи; у стороны DEX всегда `Base` |
| `OrderBook` | core/types/market.rs:114 | `cash: Cash` | чей стакан |
| `Quote` | core/types/trade.rs:32 | `cash: Cash`, `raw: Option<Box<RawQuote>>` | валюта цены; `raw` — цена до перевода через K (`cash`, `avg_price`) |
| `TradeRequest` | core/types/trade.rs:63 | `cash: Cash`, `client_id: Option<String>` | в какой паре торговать; свой ID, выданный до отправки (только обмен) |
| `TradeResult` | core/types/trade.rs | — | валюта внутри `request.cash` |
| `PendingRef` | gateway/pending.rs:28 | `cash: Cash` | чем найти ордер — с валютой |
| `SpotPairState` | gateway/events.rs:120 | `cash: Cash` | правила пары |
| `MarketEvent::Invalidated` | gateway/events.rs:58 | `cash: Cash` | сброс одной пары |
| `MarketEvent::SpotPairs` | gateway/events.rs:82 | `cut: Vec<(String, Cash, String)>` | пары без канала и причина; само событие — **один список сразу по всем валютам** |
| `Presence` | core/registry.rs | `more: Vec<PairSide>`, `base_off: Vec<Exclusion>` | остальные пары монеты на бирже: `{cash, can_buy, can_sell, excluded}`; почему закрыта основная пара, если работает другая (2.7) |
| `Calc` | core/costs_types.rs:46 | `cash: Option<Box<CashPlan>>` | план денег; `None` — обмена и K нет |
| `CashPlan.own` | там же | `buy_worst: OwnPx, spend_max, spend_fee, sell_worst: OwnPx` | те же границы **в валюте пары** — для ордера, брони и удержания (4.4). `Calc::own_*()` без плана отдают прежние поля |
| `Deal` | core/deal.rs:41 | `cash: Option<Box<DealCash>>` | снимок входа (2.4) |
| `Deal` | там же | `cash_net: Option<ChainId>` | сеть денег сделки биржа ↔ биржа на старой базе; нет поля — прежнее правило (5.1, шаг 0) |
| `CashPart` | core/proceeds_ledger.rs:22 | — | уже хранит `venue, quote, raw, ledger`; начинаем писать |
| `UsdtReturn::{Pending, Done, NotReturned, Retrying, Manual}` | core/cash_return_state.rs:38 | `cur: Option<String>`, `no: Option<u32>` — номер части, `None` = первая (6.8); у `Pending` ещё `unasked: bool` — вывод не запрашивался (6.2); у `Done` ещё `cost: Option<Decimal>`, `swaps: Vec<SwapDone>`, `rest: Option<(String, Decimal)>` | валюта части; `None` — основная валюта площадки-отправителя |
| `UsdtReturn::Converting` | там же | новое состояние | раздел 6 |
| `Accepted`, `Doubt` | core/cash_accepted.rs:35, cash_return_state/doubt.rs | `cur`, `no` | принятый вывод, сомнение — по номеру части |
| `DealGroup.wait`, `PiecesDone`, `GroupSum` | core/deal_group.rs:27, 51, 74 | `cur` рядом | валюта ожидания группы |
| `Ride` | core/coin_ride.rs:49 | `buy_cash`, `sell_cash`, `back: Option<String>` | валюты и R идущей сделки (только память) |
| `Part` | core/coin_group.rs:40 | `cur`, `back` | часть общего возврата (только память) |
| `HumanSale` | core/manual_own/human_sale.rs | `cur` | в какой валюте продал человек |

`Direction`, `Quote`, `TradeRequest`, `OrderBook`, `PendingRef` создаются литералами. Новое поле без `..Default` — ошибка сборки в каждом месте (№3).
Мест: `Direction` 46 в src и 194 в tests, `TradeRequest` 44 и 86, `Quote` 61 и 55, `OrderBook` 35 и 48 (подсчёт поиском `Имя {`, со строками
объявлений). В тестах правка механическая: `Cash::Base`.

### 2.4. Снимок сделки
```rust
pub struct DealCash {
    pub unit: String,                    // валюта сети D — единица учёта
    pub buy: String,                     // V покупки
    pub k: Vec<Rate>,                    // K входа: {venue, cur, k: Decimal, manual: bool, at}
    pub sell: String,                    // за что продаём по плану: V на бирже, D или R на DEX
    pub dex_out: Option<Asset>,          // продажа на DEX не за D: монета с адресом
    pub back: Option<Back>,              // план возврата; None — возврат не нужен
    pub main: Vec<(VenueId, String)>,    // основные валюты площадок сделки (П8.1): подпись Base читается без настроек; у DEX — D
    pub unpriced: Decimal,               // куплено, а K нет: ждёт, итогом сделка не закрывается (П8.1); ноль не пишется
    pub closing: Option<String>,         // закрывали без K: причина; закроет proceeds_wait.rs, когда K появится (П8.1)
}
pub struct Back {
    pub cur: String,                     // R
    pub asset: Asset,                    // R с адресом и сетью
    pub net: String,                     // имя сети у биржи
    pub before: Option<SwapPlan>,        // обмен до вывода: {at, give, take, base, buy: bool}
    pub after: Option<SwapPlan>,         // обмен после прихода
}
```
Пишется тем же сохранением, которым сделка открывается сейчас (`ledger::save` в core/executor.rs `run`): новой записи в базу перед ордером нет.
`None` — если обе стороны без списка. Возврат, повтор, ручная кнопка и восстановление берут валюту, адрес, сеть и K только отсюда (№29, К15).
Биржа, которой не было в плане (третья биржа, Д10), дописывает свой K в `k` один раз — когда выбрана целью.
**Уточнено в П8.1.** В `k` пишутся все валюты, для которых у биржи есть K (Д11: монета продаётся на A в другой паре). Строки биржи направления повторены под именем площадки DEX (4.1). Нет K валюты
пары — отказ до ордера. Комиссия, монету которой биржа не назвала, — в `Deal.uncounted`: итог в уведомлении и журнале назван неточным. Выручка, для которой K нет, ждёт в `CashPart.unpriced`, сделка
остановлена. K этой валюты появился (новый K, число человека, запуск бота) — бот закрывает её сам обычным путём, с прежней причиной (`DealCash.closing`, core/proceeds_wait.rs); таймера нет (судья, 29.12).

### 2.5. Ключи карт
| Карта | Было | Стало |
|---|---|---|
| очередь кадров `Key::Book` (gateway/core_out_item.rs:26) | площадка, тикер | + `Cash` |
| `books`, `book_marks`, `quiet` (core/market_state.rs:38, 41, 74) | площадка, тикер | + `Cash` |
| `spot`, `pairs` (core/market_state.rs:65, 69) | площадка → тикер | площадка → (тикер, `Cash`) |
| стакан ордера `Key` (core/exec_book.rs:61) | площадка, тикер, сторона | + `Cash` |
| память котировок DEX `Key` (core/quote_cache.rs:26) | площадка, адрес, сторона | + `Cash` |
| ряд σ `Key` (core/vol.rs:46) | площадка, монета, сторона, напарник | + `Cash` своей стороны |
| надзор `pairs` (core/feed_watch_logic.rs:108), `PairHealth`, `Cmd::Resub` (gateway/feed_health.rs:124) | соединение, тикер | + `Cash` |
| ожидание денег (core/route_funds.rs:42) | площадка | площадка, `Cash` |
| «мало денег» (core/inner.rs:196) | площадка | площадка, `Cash` |
| занятость части (core/cash_return_claim.rs:32) | `сделка@площадка` | + `#номер`, у первой части — прежний вид |
| адрес денег (core/inner.rs:61) | сеть | + новая карта (сеть, тикер) → адрес; прежняя остаётся для D |
| часть возврата (core/cash_return_parts.rs:57, 66, 95) | площадка | площадка, номер части; текст ключа `ID@биржа#2`, у первой — прежний |
| все карты с `Direction` | — | расходятся сами: signal.rs:99, inner.rs:81, signal_ripen.rs:27, episode.rs:60, window.rs:42, window_dex.rs:79, uncapped_state.rs:102, busy_calc.rs:74, size_bound_rec.rs:29, ticker_unit.rs:36, ride_cross_log.rs:26 |

### 2.6. Старая запись равна направлению основной валюты
1. `PartialEq` и `Hash` у `Direction` — вывод компилятора по всем полям: монета, две площадки, две `Cash`.
2. Старая запись не содержит `buy_cash` и `sell_cash`. Чтение ставит `Cash::default()` = `Base`.
3. Новое направление в основной валюте строится через `tag`: тикер равен `venue.quote_asset` → `Base`.
4. `venue.quote_asset` биржи после первой записи списка не меняется никогда, в том числе после удаления списка (2.2), а до неё `tag` возвращает только `Base`.
5. Значит, все пять полей совпадают: `==` — да, хэш считается по тем же байтам — равен. Пауза, группа, пара дня и «без потолка» старых сделок
   находят свои ключи.

**JSON байт в байт.** `Base`, `None` и пустые списки пропускаются (`skip_serializing_if`). Новые поля стоят в конце, порядок прежних не меняется.
При незаданном списке ничего, кроме `Base` и `None`, не появляется. У `Direction` вид для журнала `Debug` пишется вручную и `Base` не показывает —
тот же приём, что у `Asset` в решении 416, чтобы тексты с `{:?}` не изменились.

**Откат.** Прежняя сборка пропускает незнакомые поля, но не знает состояния `converting` — такую сделку она не прочтёт. Условия — в разделе 7.

**Тесты.** `core/types/cash_tests.rs`: `old_direction_equals_base_and_hashes_same`, `base_is_not_written`, `named_round_trip`,
`debug_hides_base`. `tests/multicur_json_770.rs`: `recorded_deals_and_signals_round_trip_byte_for_byte` — на записях `tests/data` с `Direction`.

### 2.7. Монета без пары к основной валюте торгуется
Сейчас `Presence.excluded` смешивает причины монеты и причины пары: нет стакана основной пары — `NoSpotBook` (core/presence.rs:53), и биржа для монеты пропадает.
По docs/DECISIONS.md:6309 так теряются 75 из 88 монет Base.

**Правило.**
- Причины монеты и сети — нет сети, нет контракта, справочник устарел — остаются в `excluded` и закрывают все пары.
- Причины пары — нет пары, не торгуется, нет API, нет стакана, тип ордера, нет канала — хранит сама пара. У основной они идут в `base_off`, у остальных — в `more[].excluded`.
- В `excluded` причина основной пары попадает, **только если не годна ни одна пара списка**. `can_buy`, `can_sell` = «хоть одна годная пара». `Presence::pair(&Cash)` отдаёт
  состояние одной пары.
- Одна валюта: годных пар, кроме основной, не бывает, `base_off` и `more` пусты — запись и JSON прежние.

**Все чтения `excluded`:**
| Кто читает | Что спрашивает | Правка |
|---|---|---|
| core/registry.rs:116 `venues`; registry_merge.rs:51, 63, 72; ticker_index.rs:198, 209, 222; coin_account_fill.rs:40; rebuild.rs:203; registry_native.rs:30 | есть ли монета на бирже | нет: смысл «хоть одна пара» верен |
| core/registry.rs:131 `directions` | какие пары годны | перебор `pair()` обеих сторон: по направлению на каждое сочетание |
| core/registry.rs:192 `at` | площадка направления | вызывающий спрашивает `pair(cash)`; контекст (core/dirctx.rs:157) — пару направления |
| core/relay.rs:101, 153; manual_relay_targets.rs:70 | куда перегнать | цель — каждая годная пара; лучшая — по итогу в D (4.4, № 21) |
| core/start_reason.rs:136 | почему нет направления | причина пары направления: `base_off` или `more` |
| core/rebuild_blacklist.rs:61; rebuild_pin.rs:17; uncapped_recompute_cfg.rs:95 | проверять ли монету | нет: монета со второй парой проверяется, как любая |
| core/rebuild_report.rs:91, 154; replay/raw_filter.rs:126 | подпись и отбор | печатают причину каждой пары |

Подписка DEX уже берёт монету по «есть торгуемая пара на бирже» (core/subscribe.rs:163 `dex_tradable`): условие спрашивает любую пару списка.
**Тест** `registry: usdt_only_coin_reaches_order`: пары X/USDC нет, X/USDT есть — направление построено, подписано, посчитано и доходит до ордера. Обратный случай — `usdc_open_usdt_closed`.

## 3. Настройки и K

### 3.1. Ключи
| Ключ | Подпись на экране | Область | Тип | Не задана |
|---|---|---|---|---|
| `venue.quote_list` | Основные валюты биржи | биржа | список тикеров (`TextList`) | одна валюта — `venue.quote_asset`, прежний код |
| `venue.quote_k_manual` | Ручной коэффициент USDC/USDT | биржа | да/нет | **нет** — K обновляет бот (С11) |
| `venue.quote_k` | Коэффициенты вручную | биржа | список строк `ТИКЕР число`, например `USDC 0.9998` | при включённой галочке — не торгуются пары, которым нужен пересчёт через эту валюту: у бота Base без числа для USDC — пары к USDT (3.3) |
| `venue.quote_k_refresh_s` | Период обновления K, с | вся система, биржа | целое > 0 | **10800** (3 часа, С11) |
| `venue.quote_base_fixed` | — (служебная, на экране нет) | биржа | тикер основной валюты | списка не было, основную валюту можно менять (2.2) |

- Значения «выключена» и «3 часа» назвал владелец. Это исключение из правила «стартовых значений нет»; так и записать в docs/SETTINGS_CASES.md.
- На экране `venue.quote_k` — не список строк, а по одному числовому полю на каждую валюту из `known` (3.2), кроме USDT. Поле D есть и тогда, когда D нет в списке: подпись
  «USDC — валюта сети, нужна для пересчёта». Галочка одна на биржу и действует на все валюты.
- Проверка ввода: тикер — заглавные буквы и цифры, без повторов; список не пуст; K > 0; валюта K есть в списке или это D. Иначе — отказ с текстом.
- Подсказки:
  - список: «Валюты, за которые бот покупает и продаёт на этой бирже. Все они должны лежать на бирже. Две пары одной монеты — две отдельные ситуации.»
  - галочка: «Выключена — бот сам берёт K из стакана USDC/USDT этой биржи при запуске и раз в 3 часа. Включена — действует ваше число.»
  - K: «Цена 1 USDC в USDT на этой бирже. Служит для сравнения и учёта. Обмен идёт по стакану.»

### 3.2. Чтение — одна точка
`settings/venue_quotes.rs`: `list`, `base`, `tag`, `name`, `is_set`, `manual`, `k_of`. Все чтения `venue.quote_asset` биржи из приложения А карты
переходят сюда. Прямое чтение остаётся у DEX и у импорта; список разрешённых файлов держит сторож `tests/quote_asset_reads_guard_770.rs`.

«Деньги биржи» — `core/quotes.rs::known(core, venue)` = список + D включённых сетей + USDT. D нужна, чтобы считать R и K, USDT — мера K; обе — даже если их нет в списке.
Пары монет к ним тогда не подписываются; пара обмена и K — да. При незаданном списке `known` = одна `venue.quote_asset`.
**Набор адаптера** шире: `quotes::loaded(venue)` = `known` + валюты незавершённых сделок, возвратов и обменов этой биржи. Ядро передаёт его вместе с подпиской, адаптер
отбирает по нему пары справочника — и при плановом перечитывании тоже. Убрали валюту из списка — пара идущей сделки в адаптере остаётся.

### 3.3. K
- **Смысл.** K(X) — цена одной X в USDT на этой бирже. K(USDT) = 1. Перевод X → Y = сумма × K(X) / K(Y). X = Y — без умножения.
- Мера «USDT» названа владельцем («USDC/USDT»). Одна константа `K_MEASURE` в `settings/venue_quotes.rs` со ссылкой на С11 (нужна и проверке ввода); других упоминаний нет.
- **Третья валюта (К4).** Для FDUSD бот ищет пару FDUSD/USDT, затем USDT/FDUSD (тогда K = 1 / середина). Нет обеих — «пары FDUSD/USDT у биржи нет, задайте K вручную».
- **Память.** `core/cash_rate.rs`: `ArcSwap<HashMap<(VenueId, String), Rate>>`, `Rate {k, manual, at, from}`. Расчёт читает без замка и без базы.
- **Фон.** `core/cash_rate_job.rs`, одна задача на биржу со списком:
  1. запуск: последнее сохранённое значение из базы (`core_state`, вид `quote_k`, id — биржа) → в память;
  2. первый годный кадр пары обмена → новый K;
  3. дальше — раз в период. Источник — стакан в памяти ядра (постоянная подписка, раздел 9), середина лучших цен. REST не зовётся;
  4. стакана нет или он старше `venue.book_stale_ms` без подтверждения тихой пары → прежний K, строка журнала `core.quote_k` с причиной. Повтор —
     по следующему кадру этой пары, а не по таймеру;
  5. новый K → память → запись в базу фоном → журнал «K USDC на MEXC: 0.9996 → 0.9998, стакан USDC/USDT».
- **Галочка на лету.** Включили — действует число человека. Выключили — задача сразу берёт стакан; до этого — последнее автоматическое значение.
- **K нет ни разу (К8, К33).** Направлению нужны K валют V, R и D этой биржи, но только если они разные: V = R = D считается без K. Поэтому:
  - нет K у валюты списка — стоят пары к ней;
  - нет K у самой D — стоят пары, где V ≠ D. У бота Base (D = USDC) нет K(USDC) → стоят пары к **USDT**, пары к USDC торгуют.
  Причина на экране — «нет K для USDC: X/USDT не пересчитать в валюту сети», уведомление `quotes.k_missing` — одно на биржу и валюту за случай.
- **Идущая сделка** считает по `Deal.cash.k` (К34). Расчёт берёт K один раз и держит до конца: `Unit {d, rates}` собирается при
  сборке контекста (`DirCtx`), у сигнала — в начале прохода монеты, у сделки — из `Deal.cash.k`. Дверь 4.2 получает готовый `Unit` и в память K сама не ходит (М2). Тест
  `one_calc_one_k`: K сменился посреди расчёта — обе стороны посчитаны по прежнему.
- Предела расхождения нет: владелец его не взял (ROADMAP, раздел 7). На экране видно, насколько K изменился при последнем обновлении.

### 3.4. Перенос, импорт, экспорт, первый запуск
- **Перенос — правилом чтения.** Нет `venue.quote_list` → список из одной `venue.quote_asset`. Записи в базу при обновлении нет, человек ничего не делает.
- **Импорт** (api/settings_io_apply.rs:128, settings_io_venues.rs:28):
  | В файле | В базе | Итог |
  |---|---|---|
  | только `venue.quote_asset` | списка нет | как сейчас |
  | только `venue.quote_asset` | список есть или был (отметка) | список := одна валюта из файла; `venue.quote_asset` не трогаем; строка отчёта |
  | список | любое | список из файла; `venue.quote_asset` — только если её не было |
  | оба | любое | сильнее список |
- **Экспорт** пишет оба ключа, `venue.quote_k_manual`, `venue.quote_k`, период. Автоматический K — не настройка, в файл не идёт.
- **Первый запуск** (docs/FIRST_RUN.md): совет — список из валюты сети; вторую валюту добавляют, когда она лежит на бирже.
- **Смена списка на лету** — раздел 9.4.

### 3.5. Тесты
`tests/multicur_settings_770.rs`: `no_list_is_single_currency`, `base_is_frozen_after_list`, `import_old_file`, `import_both_list_wins`,
`three_exchanges_have_own_lists` (К3), `third_currency_without_code` (К4: тикер `ZUSD`, которого нет в коде), `base_is_frozen_after_list_removed` (О16: список удалён,
старая часть возврата без `cur` читается в прежней валюте).
`tests/multicur_k_770.rs`: `k_updates_on_start_and_by_period`, `manual_flag_stops_auto`, `failed_update_keeps_old`, `restart_restores_saved`,
`no_k_stops_pairs_that_need_it` (два случая: нет K у V; нет K у D — стоят пары к USDT, пары к D идут), `inverse_pair_gives_inverse_k`, `running_deal_keeps_entry_k`.
Сквозной тест `tests/multicur_k_wired_770.rs::frame_to_price`: кадр в записи адаптера → подписка → стакан → K → цена в расчёте. Ловит «написал, но не подключил».
Время — `tokio::time::pause`, ожиданий в тесте нет. Стаканы — вырезки записей `tests/data`.

## 4. Где K входит в сумму

### 4.1. Правило
Сумма несёт свою валюту. Арифметика перевода — одна функция: `core/cash_unit.rs::to_unit(amount, venue, cur, &Rates) -> Decimal`.
`Rates::ratio(venue, cur)` = `None`, если `cur` = D (умножения нет вообще), иначе `K(cur) / K(D)` этой биржи.

Зовут её только четыре места:
1. **обёртка `core/ask.rs`** — все котировки, снимки стакана, уровни и цены рынка (4.2);
2. **`dirctx.rs`** — правила пары и ценовой коридор в контексте расчёта;
3. **`core/deal_cash.rs`** — факт исполнения и затраты (4.3);
4. **`core/drawdown_fact.rs` и отчёт** — баланс по валютам.

Котировка после перевода помечена валютой D, прежняя цена — в `Quote.raw`. Второй вызов видит D и возвращает сумму как есть: **двойного перевода нет по
построению**. «Ни разу» ловит проверка на входе расчёта: котировка не в D — отказ `Fail::Stop("сумма в чужой валюте")`, а не 1:1.

У какой биржи берётся K: сторона биржи — своя биржа. Кошелёк DEX — биржа направления. При возврате биржа → биржа: ушло — по K отправителя, пришло — по K получателя.

**Одна валюта:** `ratio` = `None`, обёртка возвращает ответ площадки без копии и без изменений.

### 4.2. Единственная дверь — `core/ask.rs`
```rust
pub struct Ask<'a> { venue: &'a dyn Venue, pair: Pair, unit: Option<&'a Unit> }
impl Ask<'_> {
    pub fn of(venue, on, &Direction, sell) / of_coin(venue, on, &Cash, unit: Option<&Unit>) / dex_dex(venue, on);   // on — монета с тикером площадки
    pub fn price(&self, side, qty) -> ответ площадки Quote;                // цена в D; q.own_price() -> OwnPx
    pub fn price_own / price_own_sized (цена пары, по списку сторожа) / fillable / fillable_sized / breaks_of / local_view / edge / band_of / floor_of / rest_ready / epoch / warm / tap / untap (…);
    pub async fn view / rest_view / deep_view(&self, side, …) -> GatewayResult<View>;   // снимок: price(), unit() -> UnitBook, own() -> OwnBook, upper(), asked()
}
pub fn price_after(venue, &Quote, &[AheadSell]);  pub fn local_order(on, &Cash, qty, worst: OwnPx, best_bid: OwnPx) -> LocalSellOrder;
pub fn unit_best / unit_rows (рынок, площадка, тикер, &Cash, …);           // память рынка → UnitPx, UnitBook
pub fn own_best / own_book / own_deepest / px_deepest (…);                 // память рынка → OwnPx, OwnBook, Px
```
- У методов двери **свои имена**, ни одно не совпадает с методом площадки: сторож отличает обход по тексту.
- Контракт принимает `&Pair`, а создаёт `Pair` только дверь (2.1): вызов мимо неё не соберётся. Чтения рынка в market_read.rs получают имена `best_raw`, `book_raw`,
  `deepest_raw` и остаются открытыми — их зовут тесты; в `src` вне ask.rs их запрещает сторож.
- `quote`, снимки и прочее площадка отдаёт готовой работой: дверь её не оборачивает. Чистые функции расчёта (`cumulative`, `regions`, `sell_split::walk`, `sell_band_walk`) берут уровни через `UnitBook::rows` или `OwnBook::rows`:
  какая это валюта, выбрано вызовом `unit()` или `own()`.
- `Px::same` («валюта одна») и `OwnPx::new` — список мест с причиной в tests/own_px_guard_770.rs: пакет П4.1 заменяет каждое `Px::same` вне `None`.
- `Unit` дверь получает готовым (3.3, М2). `dex_dex` — без K; его зовёт один файл — core/cycle_curve.rs, сторож проверяет имя файла.
- **Нет ни направления, ни сделки (М3).** `Ask::of_coin` получает валюту пары и `Unit` параметрами. `convert::{rates, price_of, bnb_price, quote_one}` и `convert_at::price_at` берут `unit: Option<&Unit>`;
  `None` — прежний код. Кто что передаёт:
  | Вызов | Откуда D |
  |---|---|
  | costs_source.rs:225 | `cx.unit` |
  | trade_ops.rs:528, relay_value.rs:224, fills.rs:52, dust.rs:157, 279, deal_gas.rs:155 | сделка |
  | gas_stats.rs:127, manual_gas.rs:139 | вызывающий: сделка или сеть кошелька; круги — `None` |
  | native.rs:112 | продажа на DEX за D: пара площадки, K нет; оттуда берут только газ, не цену |
  Газ (BNB, ETH) котируется в паре к основной валюте биржи-источника; такой пары нет — в паре к другой валюте её списка.
  trade_ops.rs:510 собирает курсы от `venue.quote_asset`; после двери цена уже в D — туда идёт D из `Unit`, а без списка прежняя настройка.

**Вызовы площадки. Все идут через дверь — полный список по поиску в коде:**
| Место | Что зовёт | Берёт |
|---|---|---|
| core/costs_quote.rs:48, 56, 100 | снимок, `quote`, `quote_fills` | D |
| core/size_point.rs:70, 81 (`Sizing` — обычный путь кандидата, size_topup.rs:45 → size_source.rs:61) | `quote_for_size`, `quote_fills_for_size` | D |
| core/sieve_side.rs:88, 94, 120 (отсев sieve.rs:31, sieve_trim.rs:36, верх объёма size_live.rs:28) | `rate_bound`, `quote_snapshot`, `quote` | D |
| core/frozen.rs:130 (верх, чаевые, «без потолка»: size_market.rs:101, 179; tip_reprice.rs:87; tip_reprice_source.rs:87) | `quote_snapshot` | D |
| core/side_quote.rs:65, signal_dex.rs:110, prices_quotes.rs:29, 30 | `quote` | D; для ряда σ — своя цена (4.4) |
| core/profit.rs:485, 486 | `quote` | D |
| core/size_breaks.rs:145 | `quote_breaks` | D |
| core/ride_cross.rs:165, ride_pair.rs:50 | `quote_after`, `quote_local` | D |
| core/return_depth.rs:134, 147, 152; return_depth_book.rs:28, 30, 31 | снимок, `quote_local`, `quote_fills` | D |
| core/exec_book.rs:121, exec_book_flight.rs:73 (стакан ордера) | `quote_snapshot`, `quote_rest` | `Book {snap: View}`: обе стороны, каждая своим типом |
| core/deep_book.rs:85, 107 (решение 751: самый полный стакан при продаже) | `rest_book_prerequisite`, `quote_deep` | `Book {snap: View}`; сколько строк и монет, годен ли снимок — `own` |
| core/trade_ops.rs:471, 478; dust.rs:221; relay_part.rs:101; relay_part_target.rs:90 | `quote`, `quote_fills` | D; правила пары — `own_price()` |
| core/sale_preview.rs:42, 61 | `quote_rest`, снимок | D, рядом сырая — для показа |
| core/gas_buy_plan.rs:125, native.rs:112, convert.rs:139 | снимок, `quote` | gas_buy_plan — цена пары и D; остальные — выше |
| core/window_deal_run.rs:160 | `quote` | D |
| core/price_band.rs:129, sell_band.rs:176 | `price_band`, `sell_band` | сырой коридор; в контекст — через `dirctx.rs` |
| core/precheck.rs:418 | `warm_presell` | цены нет, пара — от двери |
| report/snap_price.rs:47 | `quote` | D отчёта |
| core/cycle_curve.rs:94 | `quote_breaks` | **круги DEX ↔ DEX**: `Ask::dex_dex`, без K (К19) |
| replay/source.rs:75, 77 | записанный снимок | K из записи |
| core/feed_watch.rs:210, feed_watch_act.rs:54, 146, feed_rest_book.rs:39 | надзор потока (9.6) | цены нет, `Pair` — из ключа надзора |

**Худшая цена.** `worst_price` (core/worst.rs) возвращает `Px` — обе цены одного и того же уровня; `worst_of`, `worst_order` и `of_plan` — `Worst.price: OwnPx`: их читает только ордер и сверка, а у цены из плана второй цены нет.
Дальше каждый берёт свою, и тип не даёт взять чужую:
| Место | Что берёт |
|---|---|
| core/trade_ops.rs:168, 170 → :201 `worst_price` ордера | `own` |
| core/precheck_sell.rs:68 → :82 | `own` |
| core/balance_sell_check.rs:145 → :153 | `own` |
| core/partial.rs:202, 203; core/manual_price.rs:245, 249 — сверка с правилами пары | `own` |
| core/deep_book_rule.rs:53 — цена порога для лимита по самому полному стакану (решение 751) | `own` |
| core/deep_book_text.rs:66 — «последняя нужная цена» человеку | `own` |
| core/sell.rs:238 `floor_lot`, core/sell_split.rs `Lot.price` → нижняя цена ордера | `own` |
| core/sell_fresh.rs:49, 50 — «цена та же или новая» | `own`: смена K — не новая цена |
| core/costs_quote.rs:129, 136 → costs.rs:123, costs_exit.rs:131 — бюджет и пределы плана | `unit`; рядом `own` пишется в `CashPlan.own` |
| core/uncapped_replay.rs:119, replay/source.rs:97 | `unit` по K записи |
У DEX уровня нет: худшая = средняя с допуском, `own` — от своей цены котировки, `unit` — от цены в D.

**Все чтения стакана из памяти и из снимков.** Собрано поиском по `core`, `api`, `report`, `replay`, `notify` (вызовы `best`, `book`, `deepest_price`, `book_still_since`, `pair`, `spot_pair`, в том числе с переносом строки, и обращения к `.bids`/`.asks`).
| Берёт | Место |
|---|---|
| **D** (`UnitPx`, `UnitBook`), память рынка | evaluate.rs:65; profit.rs:145; card_max.rs:35; uncapped.rs:124; gas_low.rs:37; tip_budget.rs:78, 85; channel_cost_rate.rs:72, 80; size_params.rs:69–71; precheck_hint.rs:216 — уровни идут в `v3::best` рядом с выручкой и комиссией точек |
| **D**, снимок расчёта | size_params.rs:64–66; uncapped.rs:123; costs_quote.rs:128; size_market.rs:93; tip_reprice.rs:73, 120; tip_reprice_source.rs:99, 104; sieve_side.rs:38, 110–115; bound_in.rs:90, 109; bound_in_parts.rs:52; frozen.rs:71 |
| **D**, стакан ордера | sell_split.rs:127, 128, 155–156, 173 — границы и выручка; sale_preview.rs:61–66; return_depth.rs:134; return_depth_book.rs:28–34 (`After` несёт обе стороны) |
| **Цена пары** (`OwnPx`, `OwnBook`), в ордер или сверку | worst.rs:101, 138; balance_sell_check.rs:145; sell.rs:238; partial.rs:197, 202; manual_price.rs:249; sell_band.rs:180 → sell_band_walk.rs:36, 59 и sell_band_cmd.rs:75, 91, 93 — коридор биржи; gas_buy_plan.rs:122, 125 — сколько купить на деньги биржи |
| **Цена пары**, самый полный стакан (решение 751): хватает ли строк, сколько монет, не просел ли верх | deep_book.rs `fits`, `better`, `fill`, `deeper`; deep_book_rows.rs `coins`, `rows_for`, `next`, `good`; deep_book_mem.rs `look`, `put`; deep_book_text.rs `source`, `last_row` |
| **Идут через `deep_book::{book, enough, fill, forget}`** — берут `Book`, дальше по строкам этой таблицы | trade_ops.rs `sell_quote_source`, `trade_seen`; return_depth.rs `cex`; manual_price/near.rs `book`; sale_preview.rs `rest_book`; sell_band.rs `read`; relay_part.rs `here_in`; relay_part_target.rs `depth` |
| **Цена пары, только показ**, с подписью валюты | card.rs:155 → card_book.rs:43 (коридор тоже цена пары); trade_ops.rs:494 — текст причины; episode_snap.rs:46 — запись окна с валютой; feed_print.rs:43 |
| **Цена не нужна**: есть ли стакан, время, длина | presence.rs:53; balance_sell_check.rs:132; feed_rest_book.rs:44; precheck_hint.rs:85; signal_ctx.rs:90; sell_range_run.rs:290; size_live.rs:105; sieve_side.rs:49; replay/raw_run.rs:88 |
| **Правила пары**, стакана нет | presence.rs:40; dirctx_venue.rs:31; dust.rs:33, 41; relay_part.rs:110; sell_split.rs:166; signal_probe.rs:107; pairs_fresh.rs:65; balance_sell_check.rs:133; subscribe.rs:181. Время справочника — на всю биржу: pairs_fresh.rs:39, credit_recover_try.rs:70 |
| **Записи** (реплей, отчёт, пересчёт): K — из записи, нет K — валюта одна | replay/raw_signal.rs:60, 127; replay/eval.rs:97, 104, 143; replay/ctx.rs:129, 130; uncapped_recompute_ctx.rs:101–176; uncapped_recompute_cfg.rs:105; window_at.rs; window_book.rs; report/sig_frames.rs:103; report/sig_episodes.rs:91–103 |
| **Сам рынок** | market_read.rs, market_apply.rs, market_state.rs, book_still.rs, window_queue_trace.rs:227 — кладут и сверяют кадры в цене пары |
| **Новый код 770** | cash_rate_job.rs — `own_best`, из него и получается K; cash_swap/* — `own_book`, обмен считает в своей паре |

**Сторож `tests/ask_door_guard_770.rs`** читает исходники и красен, если:
1. `Pair::new(` стоит вне разрешённых файлов (2.1); `OwnPx::new` и `Px::same` — сторож `tests/own_px_guard_770.rs`, список по файлу и числу мест;
2. методы площадки `.quote(`, `.quote_for_size(`, `.quote_fills(`, `.quote_fills_for_size(`, `.quote_snapshot(`, `.quote_rest(`, `.quote_breaks(`, `.quote_local(`, `.quote_after(`, `.rate_bound(`, `.price_band(`,
   `.sell_band(`, `.warm_presell(` есть в `src` вне ask.rs и `venues`. Имена двери другие, поэтому в списке исключений только одноимённый метод источника расчёта: costs.rs:112, costs_exit.rs:123, size_rules.rs:121,
   costs_source.rs:55, 137, size_point.rs:66 и `api/modules.rs:59` (это мост, не площадка) — по файлу и числу мест;
3. `best_raw`, `book_raw`, `deepest_raw`, `gateway::frozen::deepest`, `gateway::frozen::walk` зовут вне ask.rs, px.rs, `venues`, `replay`;
4. `Ask::dex_dex` стоит вне core/cycle_curve.rs;
5. `for_test(` стоит в `src` вне `#[cfg(test)]`;
6. `price_own` или `price_own_sized` (котировка в валюте пары) зовёт файл вне списка `OWN` этого сторожа — по файлу и числу мест.

**Сторож `tests/cash_base_guard_770.rs`** — забытая валюта. П0.1 и П0.2 расставляют `Cash::Base` скриптом; забытое место соберётся и молча возьмёт основную пару. Поэтому каждое `Cash::Base` и `Cash::default()` в `src` — строка файла
`tests/data/multicur_770/cash_base.txt`: файл, функция, сколько, причина.
- Постоянные причины: определение типа; `tag()`; сторона DEX направления; `Ask::dex_dex`; пара газа к основной валюте; расчётная монета кошелька; CoinEx; чтение старой записи.
- Временная причина — «заменит пакет П…». Пакет, который назван, строку убирает. П9 требует: временных строк нет.
- У функций, которые знают монету, но не валюту, параметр `&Cash` обязателен, значения по умолчанию нет: `exec_book::{book, book_on, forget}`, `worst::{worst_price, worst_order}`, `trade_ops::{sell_quote_of, sell_quote_source}`,
  чтения market_read.rs. Тест `requests: sale_uses_its_pair_everywhere`: продажа X/USDT при живом стакане X/USDC — ключ стакана, лимит, правила и символ одной пары.

Каждый сторож проверяет сам себя: подставляет строку с обходом и ждёт красного.

### 4.3. Факт исполнения — `core/deal_cash.rs`
`TradeResult.avg_price` — всегда цена пары: так её вернула биржа, так она и хранится. Деньги из неё получают три функции (deal_cash/fact.rs): `buy_price(&deal)`, `sold_value(&deal, &r)`,
`fee_value(&deal, venue, тикер, сумма)` — всё в D по `Deal.cash.k`. Каждое чтение `avg_price` исполнения относится к одному классу; сторож `tests/money_sums_guard_770.rs` держит список и число мест в файле.

| Класс | Места |
|---|---|
| **В D, через deal_cash** | fills.rs:131, 136, 152, 173 (вложено, выручка, комиссии); proceeds_ledger.rs:37; sell_slip.rs:66; partial.rs:44 → 56; drawdown_ledger.rs:57; credit_recover_try.rs:79; credit_apply.rs:169; credit_text.rs:68; manual_own/stop_late.rs:132; manual_own/taken_value.rs:26–33; executor.rs:759; relay.rs:712; manual_relay.rs:285; sell.rs:559 и manual_own/late_ask.rs:114 (порог пыли) |
| **Сырое, с правилами пары или лимитом** | sell.rs:331, trade_ops.rs:533, executor.rs:519, precheck_sell.rs:74, sell_range_run.rs:512, dust.rs:150, relay_part.rs:127, 134, gas_buy_plan.rs:126–160 — читают `own_price()`; cash_return_parts.rs:115 — сколько денег лежит на бирже, в валюте части |
| **Текст: сырая сумма и её валюта** | executor.rs:652, 656; sell.rs:543, 548; closed_late.rs:50; balance_sell_report.rs:22, 28; manual_outcome.rs:35, 36; manual_own/late_ask.rs:111, 112; sell_range_run.rs:353; restart_buy.rs:71; restart_resolve.rs:199, 201; outcome_resolve.rs:101; report/sig_link.rs:158 |
| **Котировка от двери, уже в D — файл не меняется** | sell_here_ok.rs:150, 167; buy_bound.rs:70 |
| **Круги, не меняются** | proceeds_settle.rs:98 |

### 4.4. Таблица: один перевод на сумму
| № | Сумма | Где переводится | Где НЕ переводится повторно |
|---|---|---|---|
| 1 | Котировка A и B в расчёте и подборе: цена, комиссия, затраты в V | ask.rs | costs.rs, costs_exit.rs, size_point.rs — формулы прежние |
| 2 | Котировки сигнала | ask.rs в side_quote.rs | signal.rs:155 берёт готовые цены |
| 3 | Опорная цена монеты | `ask::unit_best` в `reference_books` (evaluate.rs:65) | prices.rs:112 |
| 4 | Лучшая цена на A | `ask::unit_best`: profit.rs:145, card_max.rs:35, uncapped.rs:124 | size_params.rs |
| 5 | Худшая цена и бюджет плана | `worst_of`/`worst_price` дают `Px`: `unit` — бюджет и лимиты плана; **`own` — в ордер, бронь и удержание, через `CashPlan.own`** | executor.rs:353, 451, 567, 477; buy_bound_read.rs:67, 103; precheck_withdraw.rs:72, 185; precheck_balance.rs:50 |
| 6 | Минимум и максимум ордера, ценовой коридор | **нигде** (судья, 29.12): правила в `DirCtx` — в валюте пары, с ними сверяется сырая худшая цена | costs.rs, costs_exit.rs → `order_limits`, `price_band::check`. Для проверки сигнала минимум суммы переводит signal_probe.rs, один раз |
| 7 | Снимок стакана: отсев, верх объёма, доказательство убытка, чаевые, «без потолка» | ask.rs `view` → `UnitBook`: уровни, комиссия и её монета — в D | sieve_side.rs, sieve_trim.rs, size_market.rs, bound_in.rs:87, 105, bound_in_parts.rs:42 (монета комиссии = D = `cx.quote`) |
| 8 | Уровни стакана для участков подбора | **нигде**: size_params.rs берёт `own_book` и правила пары — граница та же, что у окончательной проверки | — |
| 9 | Газ и комиссия в третьей монете (BNB, GT) | `convert.rs::quote_one`, gas_low.rs:37: цена × отношение биржи-источника | `to_usdt` |
| 10 | Комиссия вывода R, цена обмена | `core/cash_route.rs::cost` | `convert::usdt_return` |
| 11 | Бюджет покупки | лимиты уже в D; `limits.rs::buy_free` отдаёт пару: свободно в V и в D | сверка перед ордером — сырое с сырым; precheck.rs:657, refit.rs:35, 61, buy_replan.rs:131, precheck_dex_cut.rs:64 — D с D |
| 12 | Вложено (факт) | `deal_cash::buy_price` в fills.rs:131 | ledger.rs, limits_parts.rs, busy_budget.rs |
| 13 | Выручка (факт) | `proceeds_ledger::add` → `CashPart {raw, ledger}` | ledger.rs:158 |
| 14 | Комиссии и газ (факт) | `fills::usdt(…, unit)`: D передаёт вызывающий (ниже) | deal_book.rs |
| 15 | Затраты возврата и обмена (факт) | `Done.cost` в момент завершения шага | deal_return_cost.rs берёт готовое |
| 16 | Просадка: баланс места и «своё» | `drawdown_fact::usdt` — сумма по валютам, один и тот же K с обеих сторон; `on_place` (drawdown_ledger.rs:53–59) — через `sold_value` | — |
| 17 | Резерв чужих возвратов в просадке | drawdown_ledger.rs:133 | сам резерв для покупки — в своей валюте, без K |
| 18 | Чаевые, цена канала | `gas_cash::books` в tip_budget.rs и channel_cost_rate.rs: цена × K; продажа за R — курс в `Gross::Sell.rate` (tip_budget.rs `sold_at`) | swap_send.rs, executor/trade.rs — бюджет уже в D, переводится только выход обмена |
| 19 | Граница покупки на DEX | buy_bound_read.rs:58: уровни продажи × отношение | buy_bound.rs |
| 20 | Пол выхода DEX при продаже за R | remeasure.rs:74 `floor_in(…, rate)` — курс уже параметр | — |
| 21 | Сравнение целей: перегон, частичная покупка, ручные кнопки | `value_at` (core/relay_value.rs:122) возвращает D | relay.rs, partial.rs, manual_relay.rs |
| 22 | Себестоимость остатка | sell_rest.rs:49 | deal.rs:336 — всё в D |
| 23 | Баланс в отчётах и на экране | одна сумма «всего ≈ N D», рядом сырые по валютам | report/snap_*.rs |
| 24 | Граница продажи: отрез лишнего | sell_split.rs:129–157, sell_range_run.rs:213: стакан — `UnitBook`, граница E в D; `walk` отдаёт номер уровня, в ордер (`Lot.price`) уходит `own` того же уровня | sell_turn.rs |
| 25 | План против факта продажи | sell_slip.rs:46–68: план в D, факт — `sold_value` ÷ количество | — |
| 26 | Цена покупки для потерь перевода и «Беру на себя» | `deal_cash::buy_price`: executor.rs:759, relay.rs:712, manual_relay.rs:285, stop_late.rs:132, taken_value.rs:26–33, credit_*.rs | fills.rs `transfer` |
| 27 | Возврат в расчёте докупки | цена маршрута с долей группы (5.2) | costs_withdraw.rs не меняется |

**Без K, сознательно:** ряд σ; резерв и баланс для покупки (сырые, по валюте); минимумы вывода, депозита и ордера обмена; `alert.min_usdt` (по каждой валюте отдельно); день, сеть, пара
дня, отчёт — читают готовый `result_usd`.

**Ряд σ — в цене пары.** `Prices` несёт и цену в D, и свою цену обеих сторон (`own_buy`, `own_sell`). evaluate_order.rs:192 `sample` пишет в ряд свою. Поэтому смена K не создаёт скачка. Доля
изменения от единицы не зависит: σ та же. Продажа DEX за D — своя цена и есть D.

**Газ общий с кругами DEX ↔ DEX (К19).** Перевод газа и комиссий (deal_gas.rs:155, gas_stats.rs:127) получает D явным параметром `unit: Option<&Unit>`. Сделка передаёт
`deal_cash::unit(&deal)`. Круги (cycle_fact.rs:27, 50; proceeds_settle.rs:145) передают `None` — это прежний код без K. Тест `circles: circle_fact_is_byte_equal_with_list` — факт круга байт в байт
при заданном списке у биржи.

### 4.5. Точность
K округляется до 8 знаков. Отношение хранится полным `Decimal`. Лимит ордера из D обратно не пересчитывается — берётся сырой уровень стакана, поэтому шаг
цены не съедет. Бюджет в V для сверки перед ордером = бюджет D / отношение, вниз до 8 знаков.

### 4.6. Тесты
- `tests/multicur_k_once_770.rs`: K = 0,5 против K = 1 — по одному тесту на строку таблицы 4.4 (`row_01_quote` … `row_27_top_up`): сумма меняется ровно вдвое или не меняется (список «без K»).
  Строка с несколькими местами — по случаю на каждое место. Отдельно `twice_is_identity`, `never_is_refused` (К23), `k_change_keeps_sigma` (О3).
- `size_point_sees_unit`, `sieve_sees_unit`, `trim_sees_unit`, `size_live_sees_unit` — на настоящем пути кандидата, от `size_topup::decide`, а не на frozen.rs. Числа — Д6: 1000 X по 1,0100 USDT дают
  1011,01 USDC, а не 1010.
- `order_limit_is_own_price`: в запросе ордера и в брони — цена пары. `d06_limit_is_1_0100`: лимит продажи Д6 — 1,0100 USDT, а не 1,01101. `d03_budget_is_1001_unit`: бюджет плана Д3 — по худшей цене в D.
- `refused_price_is_own`: смена K не считается новой ценой после отказа (sell_fresh.rs:49).
- Три сторожа: `ask_door_guard_770.rs`, `cash_base_guard_770.rs`, `money_sums_guard_770.rs`.

## 5. Маршрут денег

### 5.1. Выбор R — `core/cash_route.rs`
Вход: направление, контекст, память ядра. Запросов нет. Выход: список маршрутов или причина.

0. **Сеть и D.** Есть сторона DEX — сеть DEX, как сейчас. Биржа ↔ биржа — **сеть монеты сделки, и на старой базе тоже** (Б3):
   - `cex_net::of_coin` (core/cex_net.rs:48) на старой базе возвращает `Ok(coin.cloned())` вместо `Ok(None)`. У монет BSC сеть не указана — получается прежнее «сеть по умолчанию», поведение
     бота BSC не меняется. У монеты Base получается Base: деньги едут по сети сделки (С7), а D = USDC, как у Д3 и Д6;
   - `cash_chain::by_kinds` — то же правило: пересчёт «без потолка» и прогон совпадают с ботом;
   - **Сделка помнит своё правило (О6).** При открытии сделки биржа ↔ биржа на старой базе сеть монеты пишется в `Deal.cash_net`. Поля нет — сделка открыта прежней сборкой или у монеты сеть не
     указана (BSC): вся она, от возврата до поиска вывода, идёт по прежнему правилу. Направление считает по `of_coin`, сделка — по `cex_net::of_deal(&deal)`: `cash_net`, иначе сеть по умолчанию. На
     `of_deal` переходят все места с сетью монеты сделки: cash_return_attempt.rs:61, cash_return_job.rs:95, cash_return_pieces.rs:125, 199, coin_group_flush.rs:154, manual_price.rs:339 и `Lost.chain`
     (cash_return_state/restart.rs:57 → trace.rs:35, `guess`). Есть след вывода `Accepted.clue` — монета и сеть берутся из него, как сейчас. В JSON бота BSC новое поле не появляется;
   - валюту сделки дают `net_cash::of_dir` и новая `net_cash::of_deal` (по той же `cash_net`). `of_venue` для биржи (core/net_cash.rs:76) на старой базе отвечает за сеть по умолчанию. Там, где сделка есть,
     её вызовы заменены: dust.rs:154, 249, 264, coin_group_flush.rs:139 — валюта сделки; quote_unit.rs:21 — валюта самой суммы; cash_order_prepare.rs:50 — валюта покупки (П0-К);
   - **где сделки нет, без списка не меняется ничего (О5):** reconcile.rs:180 и cash_sources.rs:51, 59 зовут прежний `of_venue`. Со списком: reconcile.rs не собирает деньги для «отдельного» перегона — `separate` при списке
     и так отказан (ниже); cash_sources.rs берёт `known`, человек выбирает валюту перевода. Сеть такого перевода при списке — сеть стороны DEX, а у биржа ↔ биржа — единственная сеть процесса с этой валютой (та же ветка
     `cex_net::by_cash`, что в новой базе); таких сетей несколько — отказ с причиной. Тест `net: single_currency_sources_unchanged`;
   - прежний тест tests/core_usdt_chain_cexcex_base.rs проверял возврат по сети BSC для монеты Base — в нём меняется ожидание, причина — С7.
   Правило действует и без списка: деньги по запрещённой сети — ошибка, а не поведение, которое надо сохранить. У бота BSC разницы нет.
   Тесты `net`: `legacy_base_uses_coin_net`, `legacy_bsc_net_unchanged`, `old_deal_keeps_old_net` — запись прежней сборки, бот Ethereum, вывод 1000 USDT принят по BSC, следа нет: после обновления бот ищет по BSC и находит.
1. **Кандидаты R** = `known` биржи; у биржа ↔ биржа — общие для обеих.
2. **R годится**, если всё верно по памяти:
   - сеть сделки у биржи есть, адрес R подтверждён, ввод (биржа покупает) или вывод (биржа продаёт) R открыт — `net_ready::direct_cash`; здесь он
     работает и для сети по умолчанию, но только при заданном списке (№30);
   - R = V, или есть пара обмена R/V: торгуется, доступна через API, стакан свежий, ставка комиссии известна;
   - K есть у V, R и D;
   - на DEX налог R уже проверен: промежуточные монеты проверяет тот же фоновый цикл, что и монеты (venues/bsc_dex/check/service_tax.rs, шапка);
   - сумма плана **по худшей цене** ≥ минимумов депозита, вывода и ордера обмена (№25, В2 суда). Меньше — `Fail::TooSmall`, как «меньше минимального ордера»;
   - на кошельке, если R ≠ D: у R есть пулы к D, сеть и монета в `dex.intermediate_tokens` (К9). Нет — причина «добавьте USDT в промежуточные».
3. **Порядок:** меньше обменов → дешевле по стакану на сумму плана. Первый — основной; по нему идёт подбор объёма.
4. **Чистый итог решает.**
   - Биржа продаёт (Д4–Д8): маршруты отличаются только ценой возврата. Берётся самый дешёвый в точке расчёта — арифметика по стакану из памяти.
   - Продажа на DEX (Д2, Д3): цена монеты за R и за D разная. После подбора объёма остальные маршруты считаются **один раз на найденном объёме** по пулам в
     памяти, лучший идёт в финальную котировку. Финальная котировка по-прежнему одна.
5. Ни один R не годится — направления нет. Причина — у ближайшего кандидата: «MEXC: ввод USDT в сети Base не найден; USDC — нет K».
6. R и валюта продажи на DEX пишутся в `Calc.cash` → `Deal.cash`.

**Контекст (О14).** Выбор R стоит в `DirCtx::build_with` **раньше** поиска сети вывода (core/dirctx.rs:298–318) и заменяет сравнение валют (:197). Дальше:
- `cx.usdt` — монета D в сети сделки; `cx.quote` = [D, D];
- `cx.usdt_b` — сеть вывода **R** у биржи B, а не валюты продажи. Комиссия, минимум и максимум вывода приведены к D, тикер — D, сырые числа — в `CashPlan`.
| Читатель `usdt_b` | Что получает | Правка |
|---|---|---|
| core/costs_withdraw.rs:94, 130, 145 | комиссия вывода R в D | нет |
| core/bound_in_parts.rs:120 | та же фиксированная часть; тикер D есть в `cx.quote` (:42) — отсев **применим** у Д6 | нет |
| core/tip_reprice_source.rs:38, 117 | то же | нет |
Цена обмена в отсев не входит: он показывает верхнюю границу прибыли, без обмена граница только выше — лишнего отсева нет.
Биржа → DEX: `usdt_b` не нужен, как сейчас; ввод R на A проверяет шаг 2.

**Возврат не «за сделку» (`usdt_return.mode` ≠ `per_trade`).** Денег сделка не возвращает: R не ищем, обмена нет, ввод и вывод R не проверяются, итог в D по K. Продажа на DEX — за D. На экране: «возврат
выключен: выручка остаётся в USDT на MEXC». Режим `separate` при заданном списке — отказ с причиной: отдельный перегон копит одну валюту и про обмен не знает.

**Цена обмена.** Стакан пары на сумму плана: отдаём − получаем нетто, в D. Статьи плана: `CostKind::SwapCex` «обмен на бирже», `CostKind::SwapDex` «обмен на
кошельке», этап прежний `RETURN_STAGE` (его читает drawdown_pending.rs:86). `convert::usdt_return` эти виды не переименовывает (К11).

**Перед продажей на DEX** (№31): R ещё раз по памяти. Закрылся ввод — берётся другой годный R; нет — продажа за D, деньги ждут на кошельке в D, часть
«ждёт повтора». Цена входа не сравнивается (урок 506).
**Перед обменом V → R на бирже:** вывод R закрыт — обмен не начинаем, деньги остаются в V. Обратного обмена бот сам не делает.
**Продано на A в другой паре (Д11):** возврата нет, есть только обмен V′ → V на A.

### 5.2. Две пары одной монеты
**Какая пара идёт** (judge-2, «Суд по critique-2», О3).
1. Идёт та, что **первой прошла порог**. Готовые расчёты между собой не сравниваются, второй пары никто не ждёт: слово владельца — перед ордером ни одной новой операции.
2. Чтобы первой чаще была лучшая, порядок расчёта задаётся **до цикла прохода** (core/evaluate_order.rs:124 `order`): пары одной монеты и тех же двух площадок меняются местами между собой по спреду **прошлого**
   прохода, больший — раньше. Спред берётся из `core.inner.spreads` — его пишет сам проход (core/evaluate.rs, конец цикла), поле `spread_pct`, цены в D. Прошлого спреда нет — раньше основная валюта.
3. Меняются местами только пары между собой: порядок остальных направлений и очередь отложенных (`merge`) прежние. Отложенное направление не двигается.
4. Дальше путь прежний: `candidates::enqueue` → расчёт → `accepted_timed` → `coin_ride::admit` (core/coin_ride.rs:186). Нового замка и новой записи нет.
5. Без списка пара одна — менять нечего.

Тесты `directions`: `order_by_last_spread`, `no_last_spread_main_currency_first`, `deferred_directions_keep_order`, `first_to_pass_takes_coin`.

**Дальше.**
- Монета занята — вторая пара ждёт конца сделки или входит докупкой, как сейчас.
- Докупка в группу — только при тех же V покупки, V продажи и R. Проверка в `joinable` и второй раз в `flush` (№9).
- Глубина «впереди»: биржа — монеты сделок этой же пары; DEX — все монеты группы, в любой валюте: пулы маршрутов общие (№10). На DEX это строже нужного,
  если пулы разные; ошибка в безопасную сторону.
- Биржа ↔ биржа: считаются все сочетания валют (С2). Тик одной пары пересчитывает только направления с этой парой (раздел 10).

**Возврат докупки в расчёте (О13).** Сейчас цену даёт costs_withdraw.rs:128 `top_up_return`. Со снимком R её даёт `Live::ret` (costs_source.rs) из маршрута; costs_withdraw.rs не меняется.
| Часть цены | Докупка | Со своим возвратом (`exec.top_up_own_return`, решение 738) |
|---|---|---|
| комиссия пары обмена, доля комиссии вывода | на сумму докупки | на сумму докупки |
| проскальзывание обмена | `стоимость(уже в группе + докупка) − стоимость(уже в группе)` по стакану из памяти | `стоимость(докупка)` |
| фиксированная комиссия вывода, газ обмена на кошельке | 0 — уплатила первая сделка группы | полная |
| минимум вывода и ордера обмена | проверяется на сумме группы | проверяется на сумме группы, как сейчас |
«Уже в группе» — из `Ride` (память). ride_quote.rs берёт котировки через дверь 4.2. Тест `group: top_up_plan_has_swap_price`, `group: fixed_part_once`.

**Вторая пара при продаже на бирже (Д11, Д12; О19).**
- Правило одно для «продать на месте», частичной покупки и остатка: пары сравниваются по нетто в D на своё количество, у второй вычтена цена обмена V′ → V.
- Стакан второй пары берётся **только из памяти** и только свежий. Нет свежего — продаём в своей паре. Запроса REST за чужой стакан нет: `exec_book::book_on` (core/exec_book.rs:98) для него не зовётся.
- Разбить количество между парами можно, когда своя пара не вмещает его целиком: сначала лучшая цена, остаток — вторая.
- Обмен на месте — состояние с `from = to` (6.2).
Тесты `relay`: `best_pair_on_spot`, `stale_second_book_is_ignored`, `no_extra_rest_before_sale`.

**Паузы (№11).**
| Причина | На что |
|---|---|
| Вывод монеты, депозит монеты, DEX, сделка сорвалась в пути | обе пары монеты на этих площадках |
| Продажа отклонена биржей по правилам пары, делистинг пары | своя пара |
| Нет денег | (биржа, валюта) — «ждёт пополнения» |
| Удачная сделка, обычная пауза после закрытия | своя пара |

**«Ждёт пополнения» (№12, О17).** У биржи **без списка** — прежний код целиком: ставится и снимается теми же событиями (core/route_funds.rs, core/ledger.rs:127), уменьшение резерва её не снимает. Дальше — только про биржу со списком.
Ключ — (биржа, валюта). Проверка — в `accepted_with_depth` до замка монеты, из памяти.
- Ставится, как сейчас: только при `venue.balance_events` = да (core/route_funds_hold.rs:18–26) и по счётчику пополнений `epoch`, прочитанному до ордера, и ещё при «свободно 0» в предпроверке, при
  том же условии. Событий баланса у биржи нет — паузы нет, направление проверяется каждый раз, как сейчас.
- Снимается: приход этой валюты; **уменьшение резерва в этой валюте** (6.7); закрытие сделки (core/ledger.rs:127) — по (биржа, валюта покупки); «Старт» и кнопка «Снять паузу».
Тест `directions: single_currency_hold_unchanged` — журнал постановок и снятий у бота с одной валютой равен снимку прежней сборки.

### 5.3. Случаи Д1–Д13 в числах — будущие тесты
Общее: покупка 1000 X. На бирже — по 1,0000 с комиссией 0,1 %, комиссия вывода монеты 2 X, приход 998 X. На DEX — 1000 D за 1000 X.
Газ покупки или продажи 0,05 D, перевода 0,02 D (в Base: 0,01 и 0,01). Комиссия пары обмена 0,05 %, шаг 0,01 USDC (у Binance и XT шаг 1 USDC — отдельный тест `step_of_one_leaves_up_to_one` для обеих). K(USDC) = 0,9990, K(USDT) = 1,
K(FDUSD) = 0,9980. Вывод стейблкоина с биржи 0,30. Резерва на движение цены и чаевых в примерах нет. Итог — в D.

| № | Условия | Шаги с суммами | Обменов | Итог |
|---|---|---|---|---|
| Д1 | D = V = USDT; DEX 1,0100 | −1000 −1,00; +1007,98; газ 0,07 | 0 | **+6,91** |
| Д2 | D = USDT, V = R = USDC; DEX 1,0110 за USDC | −1000 −1,00 USDC (999,00 + 0,999 D); +1008,978 USDC = 1007,969 D; газ 0,07 | 0 | **+7,90** |
| Д3 | D = R = USDC, V = USDT; DEX 1,0110; на A покупатель USDC 0,9991 | −1001 USDT = 1002,002 D; +1008,978 USDC; газ 0,02; обмен 1008,97 USDC → 1007,557896 USDT, цена обмена 0,403538 D; остаток 0,008 USDC | 1, биржа | **+6,55** |
| Д4 | D = V = USDT; продажа 1,0080 | −1000; газ 0,07; +1008,00 −1,008; вывод 0,30 → на кошельке 1006,692 | 0 | **+6,62** |
| Д5 | D = USDT, V = R = USDC; продажа 1,0095; пул 0,9988 | +1009,50 −1,0095 USDC; вывод 0,30; приход 1008,1905 USDC → 1006,980671 USDT; газ обмена 0,05 | 1, DEX | **+6,86** |
| Д6 | D = R = USDC, V = USDT; продажа 1,0100; продавец USDC 0,9992 | +1010,00 −1,01 USDT; покупка 1009,29 USDC, остаток 0,003191 USDT; вывод 0,30 → 1008,99 USDC | 1, биржа | **+8,97** |
| Д7 | D = USDT, V = FDUSD, R = USDC; продажа 1,0110; USDC за 0,9993 FDUSD; пул 0,9988 | +1009,989 FDUSD; покупка 1010,19 USDC, остаток 0,001392 FDUSD; приход 1009,89 → 1008,678132 USDT; газ 0,05 | 2 | **+8,56** |
| Д8 | A: V1 = USDC; B: V2 = USDT, 1,0110; R = USDT; на A продавец USDC 0,9991 | −1001 USDC = 999,999 D; +1007,969022 USDT; вывод 0,30; на A покупка 1008,07 USDC, остаток 0,002704 USDT | 1, биржа A | **+7,07** |
| Д8′ | то же, R = USDC: обмен на B по 0,9993 | покупка 1008,17 USDC, вывод 0,30 → 1007,87 USDC на A | 1, биржа B | +6,86 — проигрывает, выбран Д8 |
| Д9 | D = V = USDC, списка нет; DEX 1,0100 | −1000 −1,00; +1007,98; газ 0,02 | 0 | **+6,96**, JSON прежний |
| Д10 | как Д1, но DEX упал до 0,9850; C торгует к USDC 1,0040, комиссия 0,1 % | продажа на C → 1000,990008 USDC; вывод 0,30; на A USDC → USDT по 0,9989 | 1, биржа A | **−1,93** (газ — только перевод 0,02: продажи на DEX нет); на DEX было бы −18,04 |
| Д11 | монета осталась на A (V = USDT): USDT 0,9960, USDC 0,9990, обмен 0,9989 | USDC-пара: 998,001 USDC → 996,403749 USDT, остаток 0,001 USDC | 1, биржа | **−4,60**; в USDT-паре −6,00 |
| Д12 | DEX → биржа, D = USDT; 600 X за USDT 1,0080, 400 X за USDC 1,0095 | два возврата: 603,8952 USDT; 403,0962 USDC → 402,612485 USDT | 1, DEX | **+6,39** |
| Д13а | биржа → DEX, D = V = USDT, ввод USDT закрыт, R = USDC, DEX 1,0110 | +1008,978 USDC; на A 1008,97 USDC → 1007,557896 USDT, остаток 0,008 | 1, биржа | **+6,50** |
| Д13б | DEX → биржа, D = V = USDT, вывод USDT закрыт, R = USDC, продажа 1,0100 | 1008,99 USDT → 1009,29 USDC, остаток 0,003191; приход 1008,99 USDC → 1007,779212 USDT; газ 0,05 | 2 | **+7,66** |

Числа посчитаны отдельным расчётом с `Decimal` 28 знаков и округлены до цента. В тестах сверяются полные значения.
Тесты: `tests/multicur_cases_770.rs`, `d01` … `d13b`. Каждый проверяет порядок шагов, валюту каждого шага, число обменов, план по статьям, факт, остаток.

**Д8 у бота Base** — тот же расчёт на старой базе, сеть монеты Base, D = USDC: тест `d08_legacy_base_net` проверяет, что D = USDC и вывод идёт по Base при выключенной площадке BSC.

**Факт по записям.** В Base у MEXC, BingX, KuCoin и Gate есть USDC и нет USDT (research.md, раздел 4; записи 04.11 и 21.11). Значит, у бота Base пары к USDT —
это Д3 и Д6 с одним обменом на бирже; R = D, все источники цены DEX работают как сейчас.

### 5.4. Проход бота Base: Д3 и Д6 от подписки до закрытия
База старая, биржи MEXC, BingX, KuCoin, список у каждой — USDC и USDT, основная — USDC (`Base`), пара X/USDT — `Named("USDT")`, D = R = USDC. Слева — где бот останавливался или ошибался по критике (раздел 4),
справа — чем снято.

| № | Шаг | Где в коде сейчас | Д3: MEXC (USDT) → DEX | Д6: DEX → MEXC (USDT) | Чем снято |
|---|---|---|---|---|---|
| 1 | Справочник | presence.rs:53, registry.rs:131 | **была стоп**: нет X/USDC — монета выпадала | та же | Б4: `base_off`, перебор пар (2.7). П3.1 |
| 2 | Подписка | subscribe.rs:29, 163 | X/USDT, USDC/USDT, пулы монеты | то же | порядок 9.1; набор адаптера 3.2. П3.2 |
| 3 | Надзор потока | contract.rs:1462, 1526, 1534, 1548; feed_watch_act.rs:54, 146 | **была ошибка**: подтверждался чужой стакан | та же | Б7: `Pair` во всех методах (9.6). П0.3 |
| 4 | K | — | K(USDC) из стакана USDC/USDT; K(USDT) = 1 | то же | 3.3. П1.2 |
| 5 | Сигнал | evaluate.rs:65, prices.rs:112 | опорная цена и цена покупки × 1/K(USDC); K один на проход | цена продажи × 1/K(USDC) | дверь 4.2, `Unit` из 3.3. П4.1 |
| 6 | σ | evaluate_order.rs:192 | **была ошибка**: скачок при новом K | та же | О3: в ряд — цена пары (4.4). П4.1 |
| 7 | Две пары X в проходе | prices.rs:143, evaluate_order.rs:124 | один объём, одна котировка DEX; порядок — по прошлому спреду, идёт первая прошедшая | то же | О4 (10.3), 5.2. П3.3 |
| 8 | Контекст | dirctx.rs:197, 204, 298–318 | **была стоп**: «разные валюты» или чужая D | **была стоп**: «сети у USDT нет» | О14: R = USDC выбран раньше, `usdt_b` — вывод USDC (5.1). П4.2 |
| 9 | Отсев | sieve.rs:31, sieve_side.rs:94, bound_in_parts.rs:120 | **была ошибка**: сырые цены | **был неприменим** | Б2: снимок в D, `usdt_b` есть. П4.1, П4.2 |
| 10 | Подбор и бюджет | size_topup.rs:45, size_point.rs:70, 81; worst.rs:138 → costs.rs:123, costs_exit.rs:131 | **была стоп** или неверная сумма; худшая цена бюджета была сырой | та же | дверь; `Px.unit` (4.2). П4.1 |
| 11 | Замок пары на время работ | executor.rs:93 | до П7.5 вторая пара не торгует | то же | 12.1 |
| 12 | Предпроверка | precheck_withdraw.rs:72, 185; precheck_balance.rs:50 | **была ошибка**: бюджет в USDC против свободных USDT | покупка на DEX за USDC — как сейчас | О2: `CashPlan.own`. П4.4 |
| 13 | Бронь KuCoin | cash_order.rs:41, 187, 195, 229, 239 | **была стоп** или двойная трата | — | О1: валюта запроса в пяти местах. П5.1 |
| 14 | Покупка | executor.rs:353, buy_bound_read.rs:67 | ордер X/USDT, лимит — цена пары | DEX за USDC | П4.4 |
| 15 | Перевод монеты, приход | executor.rs:759 | потери — по цене в D | то же | № 26 таблицы 4.4. П8.1 |
| 16 | Продажа | trade_ops.rs:168, worst.rs:101; sell_split.rs:129, 157; sell_slip.rs:66 | DEX за USDC | **была ошибка**: граница в D против стакана в V, лимит 1,01101 вместо 1,0100 | `Px.own` в ордер (4.2); № 24, 25 таблицы 4.4. П4.4, П7.2 |
| 17 | Закрытие продажи | deal_closed.rs:94, deal_return_cost.rs:113 | «продано, идёт возврат» | «продано, идёт обмен» | О9: `in_progress` знает обмен (6.1). П6.1 |
| 18 | Обмен до вывода | — | нет | 1010 − 1,01 USDT → 1009,29 USDC на MEXC | 6.3; резерв обеих валют; пробуждение из `ledger_now::tracked` (6.7); свой опрос; повторы по событию. П6.2 |
| 19 | Вывод | cash_return_state/restart.rs:95 | USDC с кошелька на MEXC | USDC с MEXC на кошелёк; перезапуск до запроса **уходил человеку** | О22: `unasked` (6.2). П6.4 |
| 20 | Приход R | cash_return_state/search.rs | `Converting{after}` одной записью | приход = конец: R = D | 6.2. П6.4 |
| 21 | Обмен после прихода | — | 1008,97 USDC → 1007,557896 USDT на MEXC | нет | как шаг 18. П6.2 |
| 22 | Обрыв обмена | — | живой процесс только ищет; после перезапуска — заново по доказательству 6.6 (у MEXC, BingX, KuCoin оно есть) | то же | 6.6. П2.4, П6.2 |
| 23 | «Закрыта», итог | group_notice.rs:32, deal_text.rs:137 | после обмена, +6,55 USDC | после прихода, +8,97 USDC | О9. П6.1, П6.4 |

У KuCoin пара USDC-USDT: шаг 0,01, минимум 0,1; у BingX минимум обмена 4,999 USDC; у MEXC — 1 USDC (cex-docs.md). Сумма плана меньше — направления нет, причина названа.
**Биржа ↔ биржа у этого же бота:** сеть и D — по монете (шаг 0 из 5.1), Д8 проходит те же шаги 1–23. П0.4.
**Тест** `tests/multicur_base_bot_770.rs`: `d03_from_subscribe_to_closed`, `d06_from_subscribe_to_closed`, `d08_from_subscribe_to_closed` — старая база, сеть Base, площадка BSC выключена, пары к USDC у монеты нет. Каждый
тест проходит строки таблицы по порядку и проверяет журнал шагов. Для KuCoin — отдельный проход Д3 с бронью. Тест появляется в П7.5: раньше вторая пара закрыта замком.

## 6. Автомат обмена и возврата

### 6.1. Запись состояния
Путь части возврата: `[обмен до] → перевод R → [обмен после] → Done`. Часть — это (площадка-отправитель, номер части, раздел 6.8). Обмен — вариант `UsdtReturn`:
```rust
Converting {
    amount: Decimal,        // сколько денег ЭТОЙ сделки меняем, в give
    give: String, take: String,
    at: VenueId,            // где деньги лежат сейчас
    from: VenueId, to: VenueId, cur: Option<String>, no: Option<u32>,   // чья это часть возврата; from = to — обмен на месте
    after: bool,            // нет — обмен до вывода, да — после прихода
    given: Decimal, got: Decimal, fee: Decimal,        // уже обменяно; комиссия в третьей монете, в D
    n: u32,                 // номер ордера обмена
    step: Swap,
}
enum Swap {
    Ready { why: Option<String> },                           // ордера нет; why — чего ждём, видно на экране
    Sent { req: TradeRequest, pending: PendingRef, order_id: Option<String>, expect: Decimal, at, window_ms: Option<u64> },
                                                             // ID записан; expect — сколько take ждём; window_ms — срок подписи этого запроса
    Refused { why: String, wait: WaitFor },                  // отказ точный; wait — событие, после которого повтор (6.5)
    Human { why: String, maybe_sent: bool },                 // решает человек
}
```
`Done` ставится только после последнего обмена (№22). `finished()` остаётся «Done или Manual», поэтому `unsettled::keep` держит сделку сам.
Отдельный вариант, а не поле внутри `Pending`: после перезапуска `Pending` без принятого вывода означает «перевод мог уйти» (core/cash_return_state/restart.rs:95) — для обмена это неверно.

**Сделка «закрыта» только после обмена (О9).** Компилятор ловит не всё: `matches!` и `if let` новый вариант молча пропустят. Поэтому читать `UsdtReturn` вне `core/cash_return_state*` можно только
функциями состояния:
| Функция | Смысл | Кто переходит на неё |
|---|---|---|
| `in_progress()` = `Pending`, `Retrying`, **`Converting`** | деньги ещё в работе | deal_return_cost.rs:113 → читатели deal_closed.rs:94, 117, 132, group_notice.rs:32, manual_outcome.rs:50, deal_text.rs:137 |
| `holding()` → [(где, валюта, сколько)] | что закреплено, **обе валюты обмена** | cash_return_hold.rs:112, 121, 131; cash_return_hold_view.rs:54–79; drawdown_pending.rs:45–68; net_hold.rs:44; report/cap_hold.rs:145; report/snap_transit.rs:108, 122; deposit_warm_busy.rs:63 |
| `finished()` | часть решена | unsettled.rs, late.rs:42, duty.rs |
| `human()` | ждёт человека | notify/duty.rs:53, 95, 104; notify/duty/incident.rs:120; manual_feed.rs:161; restart/press.rs:31; manual_own/human_hold.rs:59; manual_own/sold_back.rs:98 |
| `can_press(кнопка)` | доступна ли кнопка | manual_cash.rs:49, 173, 199, 213; cash_return_attempt.rs:137, 155, 170; cash_return_retry.rs:116, 161 |
| `label()` | слово на экране | deal_card.rs:82–129; report/rows_text.rs:47–68; cash_return_deal.rs:132 |
Сами переходы (cash_accepted.rs, cash_return_pieces.rs, cash_return_parts.rs, doubt.rs, restart.rs, deal_return_cost.rs) пишутся полным `match` без `_ =>`.
Ещё два читателя спрятаны под другим именем: manual_outcome.rs:64 (`UsdtReturn as U`) и fund_book_core.rs:79 (`as R`) — `label()` и `finished()`.
**Сторож `tests/return_state_guard_770.rs` (О8):** слово `UsdtReturn` с `::` или `as` в `src` разрешено только в `core/cash_return_state.rs`, `core/cash_return_state/*`, cash_accepted.rs, cash_return_pieces.rs, cash_return_parts.rs, deal_return_cost.rs. Запрещена **любая** форма:
`matches!`, `if let`, `let … else`, `match`, псевдоним. В разрешённых файлах запрещены `_ =>` и `matches!` по состоянию. Имя типа в подписи функции и `CostKind::UsdtReturn` — не нарушение. Создают состояние вне этих файлов
тоже функции: `start`, `wait_retry`, `by_hand` (cash_return_deal.rs:132, cash_return_retry.rs:116, cash_return_attempt.rs:170, manual_cash.rs:199, 213). Сейчас `UsdtReturn::` стоит в 26 файлах `src`; 8 из них разрешённые, остальные 18 и два псевдонима П6.1
переводит на функции.
Тест `state: not_closed_until_swapped`: Д3, R пришёл, обмен идёт — уведомления «закрыта» нет, итог без цены обмена не показан; после обмена — одно уведомление с полным итогом.

### 6.2. Кто держит деньги
| Шаг | Где, валюта | В базе | Резерв | После перезапуска | «Перегнать» | «Прекратить ожидание» |
|---|---|---|---|---|---|---|
| Продано, обмен до вывода не начат | отправитель, V | `Converting{after: нет, Ready}` — той же записью, что закрытие | отправитель, V | продолжает | «Проверить сейчас» | — |
| Ордер обмена отправлен | там же, V и R | `Sent{ID}` записан **до** отправки | там же: V — `amount − given`; **R — `got + expect`** | 6.6 | — | — |
| Обмен исполнен частично, ждёт следующего ордера | там же, V и R | `Ready`, `given`, `got` | там же: V — `amount − given`, **R — `got`** | продолжает остаток | «Проверить сейчас» | — |
| Обмен до вывода завершён, вывод не запрошен | отправитель, R | `Pending{amount: got, cur: R, unasked: да}` | отправитель, R | **продолжает сам**: вывода точно не было (О22) | как сейчас, в R | — |
| Вывод запрошен, ответа нет | отправитель, R | `Pending{unasked: нет}` — записано прямо перед запросом | отправитель, R | как сейчас: проверка, затем человек | как сейчас, в R | — |
| Вывод принят | в пути, R | `Pending` + `usdt_accepted` | отправитель минус принятое (как сейчас) | как сейчас | «Не ушёл — перегнать» | прежнее правило: это перевод |
| Общий возврат кусками: кусок пришёл | получатель, R | **своя часть** `Converting{after: да, Ready}` на сумму куска; остаток — `Pending` или `NotReturned` | получатель, R — кусок; отправитель, R — остаток | обе части продолжают каждая своё | у остатка — как сейчас | — |
| Пришло, обмен после не начат | получатель, R | `Converting{after: да, Ready}` **одной записью** вместо `Done` | **получатель**, R | продолжает | «Проверить сейчас» | — |
| «Перегнано вручную», а R ≠ V | получатель, R | `Converting{after: да, Ready}` на сумму, названную человеком, вместо `Manual` | получатель, R | продолжает | «Проверить сейчас» | — |
| Обмен после отправлен | получатель, R и V (D) | `Sent{ID}` | получатель: R — `amount − given`; **V — `got + expect`** | 6.6 | — | — |
| Обмен на месте: продано на A в другой паре (Д11) | A, V′ | `Converting{from = to = A, Ready}` той же записью, что закрытие | A, V′; в ходе обмена — и V | продолжает; вывода после него нет | «Проверить сейчас» | — |
| Точный отказ обмена | там же, give | `Refused{wait}` | там же, как у `Ready` | повторяет текущий шаг | «Обменять сейчас» | «Оставить в R и закрыть» |
| Исход обмена неизвестен, процесс жив | там же | `Sent`; человеку сказано, бот только ищет | там же, обе валюты | 6.6 | «Обмена не было — обменять», два подтверждения | «Обменял сам: получено N» |
| После перезапуска доказать нечем (6.6) | там же | `Human{maybe_sent: да}` | там же, обе валюты | ищет дальше | «Обмена не было — обменять», два подтверждения | «Обменял сам: получено N» |
| Возврат R не прошёл | отправитель, R | `Retrying` / `NotReturned`, `cur: R` | отправитель, R | как сейчас | как сейчас, в R; обмен до вывода **не повторяется** | — |
| Всё | получатель, V (D) | `Done{cost, swaps, rest}` | нет | — | — | — |

Деньги обмена до вывода закреплены в R до конца возврата, после прихода — до `Done`: между двумя ордерами обмена их не потратит чужая покупка (Б5).
`unasked` пишется только у сделок с `Deal.cash`; снимается отдельной записью прямо перед запросом вывода. База отказала — запроса нет.

Кнопка «Прекратить ожидание» (решение 621) относится только к переводу монет сделки (core/manual_own/stop_wait.rs). Для обмена её смысл несут две новые: «Оставить в R и закрыть» — сделка закрывается
по K, деньги остаются в R на площадке; «Обменял сам: получено N» — как «Перегнано вручную».

### 6.3. Как идёт обмен на бирже — `core/cash_swap/run.rs`
1. **Старт — по событию.** Обмен до вывода — сразу после записи закрытия. Обмен после — той же задачей, которая получила зачисление от `cash_return::relay_try`: приход уже подтверждён событием или опросом
   биржи, как сейчас. Новых сроков нет, основной ордер ничего не ждёт.
2. **Деньги видны на торговом счёте** (№27): видимое = `limits::free_now(give)` минус резервы других. Обмены в одной валюте на одной бирже стоят в очереди по времени состояния: передний не вычитает
   резервы стоящих за ним — иначе двое ждут друг друга. Меняем `min(amount − given, видимое)`, если это не меньше минимума ордера; остальное — когда появится. Видно меньше минимума — `Ready` с причиной,
   будит событие (6.7). Перевод на торговый счёт — прежний шаг `deposit_to_trading` (BingX — Fund, Bybit — FUND, KuCoin — MAIN); его сбой — причина в `Ready`.
3. **Объём.** Продажа give: количество вниз до шага. Покупка take: количество = сумма / (цена × (1 + ставка)) вниз до шага. Больше денег сделки не уйдёт (К7).
   Сторону даёт пара: у 12 бирж базовая — USDC. **У Poloniex пара обратная, `USDT_USDC`, базовая USDT**: USDC → USDT там покупка, курс обратный. Код смотрит на `base` пары, имени биржи не знает.
4. **Цена.** Лимит IOC — самый глубокий нужный уровень **свежего** стакана (`exec_book::book`, там же запасной REST). Обмен берёт сырые цены. С ценой плана не сравниваем (506), предела потерь нет (508).
   Глубины мало — берём доступное, остальное — следующим ордером.
5. **ID.** `Venue::prepare_order(req)` округляет, выдаёт свой ID, возвращает `(req, PendingRef)`. Ядро кладёт их в `Sent` и ждёт подтверждения базы `ledger::write`. База отказала — ордера нет, `Ready`.
   `prepare_order` берёт всё из памяти, кроме двух мест: Bybit при `venue.price_limit_check` читает предел цены по REST (venues/bybit/order_rules.rs:112–113), HTX — номер счёта, если его ещё нет
   (venues/htx/order_rules.rs:134). Оба запроса идут **до** записи ID; сбой = ордера не было, `Ready` с причиной (О21). Тест `order_id: prepare_failure_leaves_ready`.
6. **Отправка.** `Venue::trade(req)` мимо `cash_order::order`: деньги уже закреплены состоянием сделки, корзина KuCoin видит их через `saved_returns` (№16). Биржа ответила номером ордера — `order_id` пишется в
   базу сразу: у BingX и HTX поиск по своему ID живёт 2 часа.
7. **Итог** — факт адаптера, комиссии по монетам. Комиссия в take уменьшает `got`; в give — увеличивает `given`; в третьей монете (GT, BNB) — затрата через `fills::usdt`; цены нет — предупреждение и `fee`
   без неё, **обмен считается исполненным** (№26). `given`, `got` и следующий шаг — одна запись.
8. **Осталось:** ≥ шага и ≥ минимума → новый ордер по следующему кадру стакана, новее ответа биржи. Меньше → `rest`, шаг завершён. Остаток лежит на бирже в give, записан в сделке, оценён по K (В2), показан в
   карточке. У Binance и XT шаг — 1 USDC, остаток до 1 USDC с обмена.

### 6.4. Обмен на кошельке DEX — `core/cash_swap/wallet.rs`
- Это обычная продажа токена R за D тем же кошельком сделки: `quote`, `trade`, `resolve_trade`, `pending_for` контракта с `Pair {asset: R, cash: Base}`.
  Расчётная монета площадки уже D — якорь не нужен. Якорь `Tokens::anchored` (venues/bsc_dex/tokens_convert.rs:16) нужен в другом месте: **продажа монеты за R ≠ D**, `cash: Token(R)`.
- `dex_convert_*` и `cycle_q` не зовутся: они берут настройки пары «DEX ↔ DEX» (venues/bsc_dex/cycle_parts.rs:39, 46). Здесь `Parts::quoting()` (venues/bsc_dex/parts.rs:128) и настройки площадки: допуск
  `exec.dex_slippage_pct`, каналы и чаевые обычной продажи. Кошельки, лимит дня и копилка кругов не занимаются (К19).
- ID операции — `{ID сделки}x{n}` (6.8). Адаптер пишет строку попыток, не дожидаясь базы, и следующая операция кошелька её занимает: `pending_for` ответил «нет» — это не «не отправляли». Тогда человек, поиск идёт дальше, нового обмена нет (судья, 31.12).
- **Очередь кошелька (вариант Б, судья 31.12).** Обмен и его разрешение — разные транзакции, каждая уходит, только если очередь свободна и у кошелька нет сделок в покупке, переводе, продаже. Газ и чаевые не меньше выручки — обмена нет, деньги в R. Два оплаченных срыва подряд (`Converting.burnt`) — бот сам больше не шлёт.
- **Газ (М5; уточнено судьёй 31.12).** Газ вошедшего обмена — в комиссиях итога (`Change.fee`); чаевые, разрешения и сорванные попытки — `charge_closed`, каждый хеш один раз. Учёт газа ищет сделку по ID операции (deal_gas.rs `charge_closed` → relay_owner.rs:51 `owner`). Суффикс `x{n}` добавлен в оба разбора (6.8), поэтому газ удачных и сорванных попыток обмена попадает
  в сделку. Тест `swap_wallet: gas_of_swap_is_charged_to_deal`.
- Продажа за `Token(R)`: только свои пулы. RFQ и агрегаторы (`consider…` в venues/bsc_dex/venue.rs:220) считают в D; их из выбора исключаем, причина — в `Quote.pick`.
- Очередь nonce кошелька общая, обмен встаёт в неё как возврат.
- **Время котировки обмена (замер 31.12, прогон 52907633035, выпуск, раннер GitHub).** tests/multicur_swap_quote_bench_770.rs: продажа по своим пулам, 2000 котировок на объём, объёмы 40, 400 и 4000: p50 11 мкс, p95 11–15 мкс,
  p99 18 мкс, наибольшая 2,5 мс (одна, первый объём). **Пара не та:** записи пулов USDC/USDT в репозитории нет, это CAKE → USDT на шести записанных пулах BSC. Считается только маршрут: без цены газа, очереди и запросов к узлу. Живой замер на
  USDC/USDT — П9.

### 6.5. Отказы и повторы
Обмен не зависит от `usdt.return_retry_s` и `usdt.return_retries_max` (О8): это настройки перевода. Повтор обмена запускает **событие**, предела попыток нет, таймера нет.
| Что случилось | Что делает бот | Событие для повтора (`WaitFor`) |
|---|---|---|
| IOC исполнил 0 или часть | это не отказ: новый ордер по свежему стакану | следующий кадр пары, полученный после ответа (время кадра, а не снимка); кадр старый — стакан запросом сразу, следующий запрос — не чаще паузы опроса |
| IOC исполнил 0 второй раз подряд, при любой цене (критик Ч1, Н1; судья 31.12) | ордера на каждый кадр упёрлись бы в лимит биржи, и встали бы её обычные сделки; человеку — один раз | эта и прошлая лучшая цена закрыты на паузу `venue.rate_limit_pause_ms` (не задана — пауза опроса); при цене, которой в списке нет, — сразу, но её ноль закрывает и её. Исполнение чистит список и счёт. После перезапуска список пуст |
| Мало средств | `Refused` | уменьшение резерва или приход give (6.7); у биржи без событий баланса (`venue.balance_events` не «да» или потока аккаунта нет у адаптера: Bybit, Bitget, XT, CoinEx) — ещё и пауза опроса; у любой — круг сверки остатков (Ч4, Н4) |
| Цена вне коридора, правило цены | `Refused` | новый кадр с другой лучшей ценой или конец паузы `venue.rate_limit_pause_ms` — коридор двигается и при стоящей цене; так же отказ правил цены до отправки; второй подряд — человеку, один раз (М1, М2) |
| Меньше минимума, шаг, правило пары | `Refused` | обновление правил этой пары; новая сумма |
| Пара остановлена, API закрыт | `Refused` | `SpotPairs` с этой парой в торговле |
| Превышен лимит запросов | `Refused` | конец паузы биржи `venue.rate_limit_pause_ms` — прежний механизм адаптера |
| Ключ или право отклонены | `Refused`, уведомление | смена секретов; «Обменять сейчас» |
| HTTP 403 без кода биржи (WAF; критик Ч3, Н3) | как лимит запросов; второй подряд, на ордер или на чтение остатка, — человеку, один раз: проверить ключ и доступ с IP сервера (М3) | конец паузы `venue.rate_limit_pause_ms` |
| **Дубль ID** (`ErrorCode::DuplicateOrderId`, 6.6) | не отказ: ордер уже есть → `Sent`, искать | — |
| Исход неизвестен | искать (6.6) | — |
| Пары обмена у биржи больше нет | обмен невозможен → `Human{maybe_sent: нет}` | пара вернулась; кнопка |

- **Свой опрос исхода (О7).** `outcome_resolve::poll` не подходит: без паузы биржи он сразу отвечает «не на учёте» (core/outcome_resolve.rs:168). `core/cash_swap/resolve.rs` спрашивает `resolve_trade` сам, раз в `risk.outcome_poll_s`; не
  задана — раз в `venue.order_poll_ms` (обязательная, settings/catalog/base.rs:139). Предела у опроса нет. Через `risk.outcome_max_s` (не задана — сразу после второго «не найден») — уведомление человеку и кнопки, опрос продолжается,
  найденный ответ ведёт дальше сам. Нового ордера живой процесс не ставит, сколько бы ни прошло (6.6). Запросы идут через общий ограничитель адаптера: у Kraken запрос ордера стоит 0,33–1 в секунду.
- Паузу всей биржи обмен **не ставит**: `rules_apply` не зовётся, другие сделки идут (К14, №43).
| Прочее | Что делает бот |
|---|---|
| Биржа закрыла вывод R после обмена V → R | `Retrying` / `NotReturned` в R, как сейчас. Обмен не откатываем |
| Биржа закрыла вывод R до обмена | `Ready` с причиной; ждём обновления справочника сетей или другой годный R |
| Биржа закрыла ввод R, R уже на кошельке | `NotReturned{cur: R}`, кнопки «Перегнать» и «Обменять в D» |
| Сменили список, K, галочку | идущая сделка работает по `Deal.cash`; пара остаётся в адаптере (3.2) |

**Ложные тревоги (К26).** Свои изменения баланса обеих валют: события сделок биржи помечены своими; приход R узнаётся, потому что `units`, `asset_back`, `quote_token` и `is_quote` видят все деньги биржи
(`quotes::is_money`). Обмен на время шага регистрирует ожидание пары изменений `−give, +take`.

### 6.6. Обрыв: доводит бот
**Процесс жив, потерян ответ — только поиск** (Б2). Ищем по номеру ордера и по своему ID, пока не найдём. Нового ордера живой процесс не ставит никогда: его первый запрос может ещё быть в пути. Человеку — уведомление и кнопка
«Обмена не было — обменять» с двумя подтверждениями.

**После перезапуска** старый процесс мёртв и отправить ничего не может. `Sent`, прочитанный из базы, помечен в памяти «из прошлого процесса»; только у такого действует доказательство «ордера не было». Нужны все условия:
1. **окно подписи прошло.** Срок = `Sent.window_ms` + расхождение часов, от более позднего: запуск процесса или последняя отправка этого ID. `window_ms` пишется вместе с ID: официальный предел биржи или то, что шлёт код, что больше;
2. **два чтения подряд** после этого срока — «не найден», по номеру и по ID;
3. **биржа ещё помнит такие ID:** второе чтение не позже срока хранения, считая от `Sent.at`;
4. срок хранения биржа не назвала — дополнительно **список исполнений** пары обмена с момента отправки: нет ни одного, кроме исполнений известных боту ордеров. Есть чужое или список не прочитан — человек.

Тогда `Sent` → `Ready` и обмен идёт заново; у Bybit — с тем же ID: повтор она отклонит сама. Новая отправка принадлежит уже живому процессу — дальше для неё снова только поиск. Другие сделки в это время идут. Условие не выполнено —
`Human{maybe_sent: да}`, поиск продолжается.
**Как записано (П6.2):** ищущий ордер остаётся `Sent`, просьба к человеку — его поле `ask`: у `Human` нет запроса, искать было бы нечем. Счёт — `Sent.account`: отпечаток от отпечатка ключа и ID ордера; сменился — вопросов на другом счёте нет, человек.

**Признак биржи** `Venue::order_proof() -> Option<OrderProof {window_ms, lead_ms, memory, fills}>`. По умолчанию — `None`: доказать нельзя, решает человек. Биржа получает значение, только если оба срока подтверждены официальной страницей
(cex-docs.md, «Срок действия подписи запроса»; judge-2, «Окна подписи»).

| Биржа | Поиск в коде | Окно подписи | Срок хранения ID | Доказательство | ID, знаков |
|---|---|---|---|---|---|
| Binance | binance/mod.rs:326 | 60 с | 90 дней — без исполнения; с исполнением срок не назван, ордер не пропадает | условия 1–3 | 32 |
| BingX | bingx/mod.rs:351 | 5 с | **2 часа** | условия 1–3 | 40 |
| Bitget | bitget/mod.rs:362 | 30 с | история 90 дней | условия 1–3, второе чтение — по истории | 32 |
| Bybit | bybit/mod.rs:336 | `venue.recv_window_ms` | **24 часа** — без исполнения | условия 1–3 | 36 |
| HTX | htx/mod.rs:270 | 5 мин (в документе есть и «1 минута», берём больше) | **2 часа** | условия 1–3 | 64 |
| KuCoin | kucoin/mod.rs:384 | 60 с — предел биржи; код окна не шлёт, действует 5 с | 2 дня отменённые, 7 дней исполненные — берём 2 дня | условия 1–3 | 40 |
| MEXC | mexc/mod.rs:328 | 60 с | 7 дней | условия 1–3 | 32 |
| OKX | okx/mod.rs:258 | 30 с | **2 часа** — без исполнения | условия 1–3 | 32 |
| Poloniex | poloniex/mod.rs:264 | 1 мин | по ID не назван; история: отменённые 7 дней | условия 1–3, второе чтение — по истории | случайный |
| XT | xt/mod.rs:290 | `venue.recv_window_ms`, ≤ 60 с; человеку совет — не больше 5000 | не назван | условия 1–4 | случайный |
| Phemex | phemex/mod.rs:215 | `x-phemex-request-expiry`, ставим сами; не меньше 1 мин | не назван | условия 1–4 | случайный |
| Kraken | kraken/mod.rs:195 | сроком подписи не ограничено; у ордера обмена — параметр **`deadline`**, 55 с (предел биржи 60 с, запас — на расхождение часов) | не назван | с `deadline` — условия 1–4; без него человек | 18 |
| Gate | gate/mod.rs:448 | «60 с» официально не подтверждено; у ордера обмена — заголовок **`x-gate-exptime`**, 60 с (https://github.com/gateio/gateapi-python/blob/master/docs/SpotApi.md) | история `status=finished` по `text` с момента отправки | с заголовком — условия 1–3, второе чтение — по истории; без него человек | 28 |

- **Kraken `deadline` и Gate `x-gate-exptime` ставятся только ордерам обмена**, то есть запросам с `client_id` от ядра. Обычные ордера сделок уходят байт в байт прежние: тест `multicur_order_bytes_770: ordinary_order_body_unchanged`. Один ID — один ордер, перезапуск, смена правил — `tests/multicur_order_once_770.rs`.
- **Сделано в П2.4.** Значение `order_proof()` есть у семи бирж: Binance, BingX, Bybit, HTX, KuCoin, MEXC, OKX. У шести — `None`, решает человек: Kraken, Phemex, XT — нет списка исполнений; Bitget и Poloniex — второе чтение по истории ордеров
  не сделано: адреса, параметры и поля запроса в cex-docs.md не описаны, страница не открыта; Gate — сколько биржа хранит историю `status=finished`, в cex-docs.md не названо. Поля `fills` у признака нет: биржи, которой оно нужно, пока нет.
- **«Не найден» и «не прочитали» — разные ответы (условие для П6.2).** Нынешний `resolve_trade` их не различает: Bybit, KuCoin, MEXC, OKX (`order_state::recover`) отвечают `None` и при сбое запроса, Binance, HTX и BingX на «ордера нет» — ошибкой. Доказательству
  нужны два прочитанных ответа «такого ордера нет», поэтому на `None` от `resolve_trade` опираться нельзя. Код «ордера нет» в шапках адаптеров назван у Binance (−2013), HTX (base-record-invalid), Bybit (110001, 170213), OKX (51603); у BingX, KuCoin и MEXC — нет.
- **Расхождение часов** (`lead_ms`): подписанный запрос биржа принимает, если его метка опережает её часы не больше названного предела, — Bybit 1 с. Не назван (в том числе у KuCoin: 5 с в cex-docs.md не подтверждены, З5) — прибавляем ещё одно окно. Это мой вывод из правил, не слова бирж.
- **XT:** срок хранения ID в cex-docs.md тоже не назван (список «Чего не нашёл»), поэтому и ей нужен список исполнений — как Kraken и Phemex.
- **Список исполнений** (`fills`): в коде Kraken, Phemex и XT такого запроса я не нашёл; адрес и поля в cex-docs.md не описаны. П2.4 берёт их с официальной страницы и вписывает сюда ссылку. Не подтверждено — признак биржи остаётся `None`, решает человек.
- **Сделано иначе (П6.2, согласовано судьёй 30.12):** (1) условие 4 (список исполнений) не применяется. Срок хранения исполнений у Kraken, Phemex и XT страницами не назван, поэтому пустой список ничего не доказывает: признак
  этих бирж — `None`, решает человек. Ордер, который на бирже есть, бот находит сам. Gate — тоже `None`, историю не читаем. (2) «Ордера нет» отвечает отдельный вопрос `Venue::find_order` — только чтение: `resolve_trade` сбой чтения и «нет» не
  различает и шлёт отмену. «Нет» — код биржи (Binance −2013, OKX 51603, HTX base-record-invalid, Poloniex 21301 вместе с историей), у Bybit — retCode 0 и пустые списки realtime и history, у Bitget — пустой orderInfo или код 31007, 40109, 43001, но только вместе с прочитанной историей: поиск по clientOid там живёт 2 часа. У BingX,
  KuCoin и MEXC код в документах не найден: `find_order` — «не подтверждён», решает человек, пока код не вписан. (3) Номер ордера приходит ядру меткой gateway/order_mark.rs, а не из ответа `trade`: тот отдаёт его только с итогом.
- Ни одна биржа не обещает прямо, что «не найден» = «не поставлен». Ещё раз перед движком срок проверяют Binance и KuCoin; у остальных задержка внутри биржи не описана — для этого и нужны два чтения после срока.
- «Без исполнения» значит: раньше срока пропадают только ордера, по которым деньги не двигались.
- Повтор ID защищает только у Bybit (коды 170141, 110072). У KuCoin 102426, Phemex 11085, Poloniex 21312, OKX 51016 охват неясен: код читаем как «ордер есть — искать», но на отказ не рассчитываем.
- **Код «дубль ID»** сейчас падает в «ордер отклонён»: venues/bybit/errors.rs:99, kucoin/errors.rs:69, poloniex/errors.rs:57, phemex/errors.rs:49, okx/errors.rs:97, bitget/errors.rs:60, htx/errors.rs:66. П2.4 выделяет
  `ErrorCode::DuplicateOrderId`. Восьмая — Binance: отказ «Duplicate order sent.» (cex-docs.md) узнаётся по тексту (замечание судьи Н1, 30.12). У Gate, MEXC, BingX, Kraken и XT ответ на повтор ID по документам не известен (в шапке gate/errors.rs ORDER_EXISTS и
  DUPLICATE_REQUEST — группа «кошелёк», REPEATED_CREATION — спот без пояснения): отказ такой биржи на отправку с тем же ID не доказывает, что ордера нет, — его ищут. Обычный ордер ведёт себя с ним как сейчас с отказом: ID у него каждый раз новый.
- `prepare_order` у каждой биржи зовёт её прежний генератор ID (например venues/mexc/order_rules.rs:206) и прежнее округление. Меняется одно: если `req.client_id` есть, `trade` берёт его и не создаёт новый.
- Обмен на кошельке DEX: исход — по хешу и nonce из ошибки или строки попыток (`pending_for`); строки нет — ничего не доказано, решает человек (6.4).

**Тесты.**
- `swap: live_process_only_searches` — процесс работает сутки, ответ потерян, два чтения «не найден», ордер появился через 30 с: второго ордера нет, итог принят.
- `swap: proof_starts_from_latest` — перезапуск раньше конца окна последней отправки: до срока нового ордера нет.
- `swap: break_after_id_<биржа>` — 13 тестов, ожидание берётся из `order_proof()`: есть значение — один новый обмен, нет — человек. `found_after_restart_<биржа>` — второго ордера нет.
- `swap: unnamed_memory_is_human` — Kraken, Phemex, XT, Gate: срок не назван — человек, даже если список исполнений пуст; ордер, который на бирже есть, находится сам (вместо `unknown_memory_needs_fills`).
- `swap: default_proof_is_human` — биржа без значения: человек.

### 6.7. Пробуждение и гонки
**Кто будит ждущие обмены (Б6)** — `core/cash_swap/wake.rs`, ключ (биржа, валюта), счётчик событий. Обмен читает счётчик **до** проверки денег; счётчик вырос, пока проверяли, — проверяет снова. Потерять событие нельзя.
Счётчик растёт, когда:
- изменился остаток: событие баланса (credit_event.rs:41) или новое чтение у биржи без событий;
- **уменьшился резерв сделки** — `wake::tracked`, вызов из `ledger_now::tracked` (core/ledger_now.rs:23). Её зовут **обе** функции сохранения: `ledger::save` (ledger.rs:97) и `save_now` (ledger_now.rs:77, :90). Через вторую идут
  возвраты: cash_return_state.rs:182, cash_return_state/commit.rs:45, cash_return_attempt.rs:172, 186, manual_cash.rs:231, coin_group_flush.rs:202, 208;
- освободилась бронь KuCoin или запись книги вывода (fund_book_core.rs:97);
- нажата «Проверить сейчас» — она есть у каждого `Ready` рядом с причиной.

**Как видно уменьшение (Б1).** Прежней записи в учёте к этому моменту нет: правка уже сделана. Поэтому `wake` помнит сам: «ID сделки → что держала» (`holding()`). Новая запись держит меньше — счётчик (биржа, валюта) растёт. Сделка ушла из
учёта — вся её память снимается. После запуска память наполняет `ledger_load`. Устаревшая копия может дать только лишнее пробуждение: деньги обмен всегда считает по самому учёту.
**Цена (М6).** Считается, только если список задан хоть у одной биржи (флаг в памяти), и только по биржам со списком; вне замка учёта, без базы и сети. Без списка вызов сразу возвращается.
То же событие снимает «ждёт пополнения» у бирж со списком (5.2).

| Гонка | Чем закрыта | Тест |
|---|---|---|
| Событие баланса X раньше записи итога X, Y уснул | снятие резерва X — тоже событие | `release_by_commit_wakes_y` — через `cash_return_state::commit`; `release_by_hand_wakes_y` — через `manual_cash` («Перегнано вручную») |
| Ответ потерян, процесс жив | только поиск, нового ордера нет | `live_process_only_searches` |
| Двое ждут, видно на копейку меньше суммы | очередь и частичный обмен (6.3, п. 2) | `short_balance_does_not_deadlock` |
| Покупка за take между двумя ордерами обмена | резерв на `got + expect` | `purchase_cannot_take_swapped_money` |
| Перезапуск до записи `Sent` | в базе `Ready`: ордера не было, обмен идёт заново | `restart_before_id_sends_once` |
| Перезапуск между записью и отправкой | доказательство 6.6 → заново, один обмен; доказать нельзя — человек | `break_after_id_<биржа>` |
| Перезапуск после отправки | найден по ID, итог принят | `restart_after_send_adopts_result` |
| Перезапуск после обмена, до запроса вывода | `unasked` → бот выводит сам | `restart_before_withdraw_continues` |
| Перезапуск между приходом и обменом | приход и `Converting` — одна запись; до неё — прежний поиск прихода, restart/close.rs:63 пишет `Converting`, если `Back.after` есть | `restart_between_credit_and_swap` |
| Перезапуск в обмене на месте | `from = to`: после обмена `Done`, вывода нет | `restart_in_local_swap` |
| Второй кусок общего возврата сорвался | дошедший кусок — своя часть, обмен и резерв свои | `arrived_piece_is_swapped` |
| Перегнал человек, R ≠ V | `Converting` на названную сумму | `returned_by_hand_is_swapped` |
| Две сделки меняют одну валюту на одной бирже | каждая меняет свой `amount`; чужой резерв вычтен | `two_swaps_do_not_share_money` |
| Покупка за R, пока R ждёт обмена | резерв на получателе по валюте | `purchase_cannot_spend_waiting_r` |
| Кнопка и автомат | команда берёт часть под замком учёта; `Sent` — отказ «идёт обмен» | `button_during_send_is_refused` |
| Общий возврат группы | обмен до вывода — один на сумму группы; несовпадение V или R — свой возврат | `group_swap_is_one` |
| Две части с одной биржи в разных валютах | номер части (6.8) | `two_currencies_two_parts` |
| Сеть выключили во время обмена | `net_hold::way` возвращает обе стороны и для `Converting` | `net_is_held_while_converting` |

Тесты состояний — `tests/multicur_swap_770.rs`; отказы на каждом шаге — `tests/multicur_swap_fail_770.rs` (К13, К14).

### 6.8. Номер части и ID (О10, О11)
Две части одной биржи бывают в двух случаях: проданы в разных валютах (Д12) или пришли кусками. Каждая получает номер `no`; первая — `None`, вид прежний.
| Что | Первая часть | Часть 2 |
|---|---|---|
| ID перевода (cash_return_job.rs:91, cash_return_retry.rs, manual_cash.rs, cash_return_pieces.rs) | `{сделка}u`, `u3`, `m…`, `up2` — прежние | `{сделка}v2u`, `v2u3`, `v2m…`, `v2up2` |
| ID обмена на кошельке | `{сделка}x1` | `{сделка}v2x1` |
| Ключ части: cash_return_parts.rs, cash_return_claim.rs:32, fund_book_cmd.rs:97, cash_return_hold_view.rs, ui Manual.svelte | `ID@биржа` | `ID@биржа#2` |
- **Новые виды добавляются, прежние ответы не меняются (О4).** У двух разборов ID ответы сейчас разные: `{сделка}up2` узнаёт relay_owner.rs:16 `suffix_ok`, но не withdraw_after.rs:76 `deal_key`. Сделать их одинаковыми
  нельзя: withdraw_wait.rs:169 и transfer_locked.rs:120 начали бы писать в сделку лишние строки и у бота BSC. Каждый разбор сначала отвечает прежним кодом; «нет» — пробует только новые виды: `v<цифры>` + прежний вид и `x<цифры>`, с `v` и без.
  Новые виды описаны один раз — `relay_owner::new_suffix`. cash_sent_backfill.rs:93 не меняется: он чинит записи до решения 236.
  Тест `state: old_ids_answer_same` — таблица прежних ID (`u`, `u3`, `up2`, `m17…`, `m17…u`, `m17…up2`, чужие, пустые) × два разбора: было = стало. `new_ids_belong_to_deal` — новые виды.
- `Accepted` ищется и снимается по (площадка, номер): cash_accepted.rs:70, 91, 137. Вывод USDC не стирает запись о выводе USDT.
- **Книга вывода.** Валюта в ключе уже есть: `Key {relay, venue, ticker}` (core/fund_book_core.rs:46, 64; gateway/fund_book_types.rs:14). Не хватает её в `close` (:97): он закрывает по сделке и бирже, без валюты. Добавляем
  параметр тикера; fund_book_cmd.rs — номер части.
- **Сделано иначе (П6.1, согласовано судьёй 30.12):** (1) withdraw_after.rs `deal_key` вид `x{n}` не узнаёт: прежний тест binance_withdraw_after_sale требует «нет», а выводом ID обмена не бывает;
  газ по нему находит relay_owner.rs `owner`. (2) Номер части не спасает ID вывода от совпадения: у KuCoin после обрезки до 20 знаков от номера сделки остаётся 10. Поэтому в процессе не повторяется сама метка —
  gateway/attempt_ms.rs; её берут только выводы, ID ордера — прежнее время. (3) Место части — `Spot {площадка, номер}`; ключ «ID@биржа» разбирается в него, и одна строка старого теста core_usdt_return_split сверяет место, а не площадку.
- Кнопки Telegram: `callback_data` ≤ 64 байт (notify/acts.rs). Тест `manual: button_key_fits_64_bytes` — самый длинный ID и `#2`. ID вывода длиннее на 2 знака: `order_id: relay_id_fits_every_exchange`.
Тест `swap: two_parts_two_relays`: Д12, вывод USDT принят, затем принят вывод USDC, перезапуск — обе записи на месте, второго вывода нет.

## 7. Старая база, новая база, откат

**Старая база** (`legacy_base`, боты BSC, Base, Ethereum).
- Записи без валюты читаются как основная валюта; переписывать их не нужно.
- Незакрытые возвраты без `cur` доводятся прежним путём: валюта — `venue.quote_asset` отправителя.
- Сеть по умолчанию без имени (`chain: None`) для выбора R проверяется, только если у биржи задан список. Иначе — как сейчас (net_ready.rs:64).
- Биржа ↔ биржа: сеть денег новой сделки — сеть монеты, если она указана (5.1, шаг 0). У бота BSC она не указана — без изменений. **Сделка, открытая до обновления, доводится по прежней сети**: у неё нет `Deal.cash_net`.
- K хранится в `core_state` ledger.sqlite, вид `quote_k`; схема таблиц не меняется.

**Новая база.** То же. Сеть записи явная; адреса денег — по (сеть, тикер).

### 7.1. Частичный индекс брони
**Сейчас:** `CREATE INDEX IF NOT EXISTS cex_funds_held_deals … WHERE {HOLD_FILTER}` (storage/cex_funds.rs:17), а чтение требует его через `INDEXED BY` с тем же
текстом условия (core/cash_holds.rs:27, storage/cex_funds_watch.rs:92). Поменять `.sql` — в живой базе останется индекс со старым условием, и каждая
покупка на KuCoin упадёт. Я проверил на SQLite в памяти: старое имя с новым условием — `no query solution`; новое имя — запрос идёт по индексу.

**Замена:**
1. В `cex_funds_held.sql` к состояниям добавляется `converting` — в трёх местах: `usdt_return.state` и `usdt_return_parts`.
2. Имя индекса — константа `HOLD_INDEX = "cex_funds_held_deals_v2"`, её берут создание и оба чтения.
3. При открытии базы: создать новый индекс, затем `DROP INDEX IF EXISTS cex_funds_held_deals`. Обе команды — в `index_holds`, до потока записи.
4. Сторож `hold_index_name_changes_with_filter`: хеш текста `.sql` записан рядом с именем; условие поменяли, а имя нет — тест красный.

**Откат:** прежняя сборка при запуске сама создаст старый индекс (`IF NOT EXISTS`); новый ей не мешает. Проверено тем же опытом.
**Сделано в П5.1** (решение судьи 29.12): индекс v2, `converting` и ещё одно условие — сделка, ждущая K (`$.cash.closing`): её выручка в резерве.
**Тест К29:** `kucoin_buy_on_previous_build_db` (src/core/cash_order_tests.rs: стенд биржи с бронью виден только внутри библиотеки) — база строится SQL-текстом **прежней** сборки (копия файла
`tests/data/multicur_770/cex_funds_held_prev.sql`), затем открывается новой, проходит бронь покупки.

### 7.2. Откат на прежнюю сборку (К22)
Можно, если нет ни одного незавершённого: сделки с `Deal.cash`, части в `Converting`, части или ожидания группы с `cur` или `no`, снимка с обменом впереди, сделки биржа ↔ биржа с `cash_net` (прежняя сборка повела бы её деньги по сети по умолчанию).
- Проверка — `core/rollback_check.rs`, `GET /api/rollback_770`, блок «Откат на прежнюю сборку» на экране обновления. Ответ: «Можно» или список сделок с причиной.
- Текст: «Откат сейчас потеряет деньги: сделка …, 300 USDT ждут обмена на MEXC. Дождитесь конца или закройте вручную».
- После отката биржа торгует одной валютой — `venue.quote_asset`. Если в списке её не было, экран это говорит заранее.
- Закрытые сделки во второй валюте прежняя сборка читает: лишние поля пропускаются.

**Тесты:** `rollback_blocked_by_waiting_swap`, `rollback_free_when_all_done`, `previous_returns_finish_after_update` (К20).

## 8. Ошибка брони KuCoin у бота Base — отдельная правка П0-К

**Сейчас в коде.** Перед покупкой на KuCoin бот вычитает незавершённые возвраты, только если валюта корзины равна «валюте сети площадки»
(core/cash_holds.rs:78). Валюту сети даёт core/cash_order_prepare.rs:50 через `net_cash::of_venue`. На старой базе для биржи это валюта **сети по умолчанию**
(core/net_cash.rs:76), то есть BSC.

**Когда проявляется (проверено по коду при П0-К).** Эта бронь включается, только когда у покупки есть «охрана»: core/cash_order.rs `required` (внешний ключ шага
или `configured`: у DEX задан dex.settlement_contract и монета расчёта ≠ venue.quote_asset) либо storage/cex_funds_watch.rs `guarded` (есть незавершённые прежние брони).
Обычная покупка USDC-пары у бота Base идёт без брони, и возвраты там вычитает core/limits.rs:124 без сравнения валют. Ошибка — только на пути с бронью.

**Что получается у бота Base на пути с бронью.** База старая, `venue.quote_asset` KuCoin — USDC, сеть по умолчанию — BSC: её валюта USDT или не задана. `USDC ≠ USDT` — возвраты не
вычитаются. Ждёт возврата 300 USDC, на счёте 500 — новая покупка на 500 проходит и тратит чужие 300. Вывод сделан по коду; на живом боте не проверялось. По словам
судьи, сделок KuCoin в Base пока нет, решение 761 их включит.

**Правка.** Первый пакет по порядку, выходит **в общем релизе** 770 (judge-2, п. 4); отдельного раннего релиза нет.
- core/cash_order_prepare.rs:50 — вместо `net_cash::of_venue(…)` передавать валюту самой покупки: `let net = Some(a.currency.clone());`. До 770 возврат с биржи всегда
  идёт в её `venue.quote_asset` (core/cash_return.rs:60), а `a.currency` — та же настройка (core/cash_order.rs:229). Значит, обязательства всегда в валюте корзины.
- core/cash_holds.rs — только комментарий: `net` = валюта обязательств этой биржи (П5.1: параметр — основная валюта биржи, валюта обязательства — из самой части).
- BSC: было `USDT = USDT`, стало `USDT = USDT` — без изменений.
- Файлы не под сторожами 521 и 579. Настроек нет.

**Тесты** (core/cash_order_tests.rs): `legacy_db_other_net_counts_pending_return` — 500 на счёте, 300 ждут возврата, покупка на 300 → «недостаточно средств»; до правки
проходила. `legacy_db_default_net_unchanged`. `return_without_net_currency_is_counted` — валюта сети по умолчанию не задана.
**Дальше:** П5.1 заменяет это правило на «по валюте самой части возврата».

## 9. Подписки, каналы, ставки, смена списка

### 9.1. Что подписываем
`subscribe_market(Vec<Pair>)`. Порядок списка важен — по нему режут при нехватке каналов и прогревают ставки:
1. пары обмена и K между деньгами биржи (`known`);
2. пары незавершённых сделок, возвратов и обменов — даже если их валюту убрали из списка;
3. пары к основной валюте, газ, промежуточные, `venue.price_assets` — в прежнем порядке;
4. пары к остальным валютам: сначала монеты **без** пары к основной, затем вторые пары.

**Место в каналах (решение судьи 29.12, П3.2).** Порядок тот же: 1) пара обмена, 2) пары идущих сделок и возвратов в любой валюте, 3) основная валюта, 4) вторая. Строит его только ядро, адаптер ничего не переставляет:
перестановка «основная вперёд» в `phemex/pairs.rs` `cut` (647caba45) снимается в П3.2. Не поместилась любая пара, и к основной валюте тоже, — причина в `SpotPairs.cut`. Тест: идущая сделка в USDC не теряет стакан.

Вместе со списком пар ядро передаёт адаптеру набор валют `quotes::loaded` (3.2): по нему адаптер отбирает пары справочника при загрузке и при каждом перечитывании раз в
`venue.symbols_refresh_s` (О15).

Без списка пункты 1, 2 и 4 пусты, порядок прежний (сортировка по тикеру, core/subscribe.rs:143).

**Валюта списка монетой не торгуется** на этой бирже (№6, core/registry_build.rs:130 — исключаем весь список и D). Валюта не из списка — как сейчас. Кошелёк DEX: если R одной
биржи — монета для другой с тем же кошельком, продажа этой монеты вычитает резерв R (`remain_others`).

### 9.2. Пределы каналов
Числа — cex-docs.md, живые справочники 28.12: монет с парой к USDT / к USDC / к обеим. Это верхняя граница: бот подписывает только монеты своих сетей.

| Биржа | Пар USDT / USDC / обе | Официальный предел | В коде | Что при двух валютах | Действие |
|---|---|---|---|---|---|
| Phemex | 150 / 18 / 18 | **20 подписок × 5 соединений = 100 стаканов всего** | phemex/market.rs:36, 38, минус поток счёта, пополам с запасным | 150 пар, если бот берёт все, не помещаются уже сейчас | лишнее отрезается с конца (:114); порядок 9.1 спасает пару обмена, сделки и основную валюту |
| MEXC | 1143 / 216 / 215 | 30 подписок на соединение; число соединений не указано | быстрый стакан — 2 подписки на пару, 15 пар на соединение (mexc/market.rs:31, 33, 104) | до +15 соединений | больше соединений |
| OKX | 503 / 312 / 311 | 480 запросов подписки в час на соединение, 3 подключения в секунду; «30 соединений» относится к каналам **счёта**, не к стаканам | okx/market.rs:40, 70 — предел 30 применён к стаканам, больше — отказ всей биржи | до +312 пар — зря отказало бы | со списком предел 30 к стаканам не применяется; без списка — прежний код |
| Bitget | 3577 / 31 / 31 | 1000 каналов, советуют меньше 50; 100 соединений с IP | bitget/market.rs:27 | +31 | как сейчас |
| Bybit | 388 / 82 / — (записи 04.11) | 21 000 знаков и 10 тем в запросе; 1000 соединений с IP | bybit/market.rs:37 | +82 | как сейчас |
| Binance | 541 / 255 / 255 | 1024 потока; 300 подключений за 5 минут | binance/market.rs:28 | +255 | как сейчас |
| BingX | 530 / 22 / 22 | 200 тем на соединение | bingx/market.rs:29 | +22 | как сейчас |
| KuCoin | 817 / 57 / 56 | 400 тем, 800 соединений | kucoin/ws_conn.rs:62, 64 | +57 | как сейчас |
| Poloniex | 827 / 8 / 6 | 2000 соединений с IP | `venue.ws_symbols_per_conn` | +8 | как сейчас |
| Gate, HTX, XT | 1943/66/66, 603/3/3, 415/24/24 | предел тем не найден | `venue.ws_symbols_per_conn` | +66, +3, +24 | как сейчас |
| Kraken | 44 / 46 / 37 | ~150 подключений за 10 минут; предел тем не найден | `venue.ws_symbols_per_conn` | ×2 | как сейчас |

Не поместилась вторая валюта — пара получает исключение `Exclusion::NoChannel("нет места в каналах: 80 из 80")` на экране «Монеты», основная работает (К27).
Тест: `tests/multicur_channels_770.rs` — таблица по 13 биржам «сейчас / станет / предел» на записанных справочниках; `okx_books_ignore_account_limit`, `okx_single_currency_unchanged`,
`phemex_keeps_base_first`.

### 9.3. Ставки комиссий
Круг ставок идёт по списку подписки (venues/mexc/fees.rs:88). Порядок 9.1 даёт: пара обмена, затем основная валюта, затем остальное. Пары основной валюты прогреваются
позже нынешнего на число пар обмена — 1–2 запроса (К28 сам требует пару обмена первой). Память ставок при новой подписке не чистится. XT: ставка по тикеру
(venues/xt/symbols.rs:217) → по символу. Phemex: запрос ставок на каждую валюту (venues/phemex/fees.rs:128). Нет ставки пары обмена → маршрута с обменом нет. **REST из расчёта — 0** (513).

### 9.4. Смена списка на ходу
| Действие | Что происходит |
|---|---|
| Добавили валюту | справочник пар перечитывается; подписка поднимается с новым списком тем же путём, что при новой монете; стаканы и ставки в памяти остаются. `SubState::invalidate` (core/quote_switch.rs:32) не зовётся |
| Убрали валюту | новых сделок в ней нет сразу; пары сделок, возвратов и обменов держит пункт 2 порядка 9.1; остальные снимаются |
| Убрали все, кроме одной | то же |
| Удалили ключ списка | остаётся основная; незавершённое доводится по снимку |

**Адаптер.** Пара остаётся в его справочнике, пока её валюта есть в `loaded`: список сократили, справочник перечитан, обмен USDC → USDT идёт дальше. Тест `adapters: dropped_currency_keeps_swap_pair` — убрали
USDC, прошло перечитывание, ордер обмена ушёл; `known_includes_usdt` — список [USDC, FDUSD], пара USDC/USDT загружена, K есть.

Новая подписка пересоздаёт соединения биржи (venues/mexc/subs.rs, `start`) — так сейчас при любой новой монете. Короткий разрыв потока закрывает прежний REST-стакан
ордера. Совсем без пересоздания соединений — отдельная работа по каждому адаптеру; в 770 не вхожу и говорю об этом прямо.
`LoadedQuote` (gateway/symbols_quote.rs:26) хранит набор загруженных валют; «устарел» — только если нужной валюты в нём нет.
**Одно событие `SpotPairs` несёт все валюты сразу**: замена всего списка площадки тогда верна, частичных замен нет (№2).

### 9.5. Делистинг
Отбор — по всем валютам списка; снятие одной пары закрывает её, другую — нет (№45). Закрытие вывода монеты — общее для обеих.

### 9.6. Надзор потока — по паре
Сторож тихих и мёртвых стаканов работает по одному тикеру. С двумя парами подтверждение X-USDC пометило бы свежим мёртвый X-USDT (Б7). Все методы получают `&Pair`:
| Метод или запись | Где | Кто зовёт |
|---|---|---|
| `sell_band` | gateway/contract.rs:508–514 | core/sell_band.rs:176 |
| `feed_health`, `feed_health_for`, ответ `PairHealth` | :1436, :1443 | core/feed_watch.rs:218 и всё, что читает ответ, — ниже |
| `resubscribe_pair`, команда `Resub(String)` → `Resub(Pair)` | :1462; gateway/feed_health.rs:124 | core/feed_watch_act.rs:54 |
| `book_version` | :1511 | core/feed_watch.rs:210 |
| `book_confirmed`, `book_unconfirmed` | :1526, :1534 | core/feed_watch_act.rs:146 и ветка «потеряна» |
| `book_from_rest` | :1548 | core/feed_rest_book.rs:39 |
**Тикер держат и сами файлы надзора** — в них ключ становится (соединение, `Pair`): feed_watch.rs:149–153, 167, 197, 208–221; feed_watch_action.rs (поля `ticker` у действий); feed_watch_logic.rs:108, 111, 116, 137–140, 156, 174; feed_watch_conn.rs:33,
48–51; feed_confirm.rs:179, 195, 210, 252, 287; feed_confirm_queue.rs:83, 122, 191; feed_watch_act.rs; feed_watch_log.rs; feed_need.rs:28 (набор нужных); feed_hold.rs:30, 43. Тексты журнала при одной валюте прежние.
У адаптеров поиск пары — по символу, а не по `ticker` (образец ошибки — venues/mexc/ws_sess.rs, `resubscribed`).
Тест `tests/multicur_feed_770.rs` — по одному на метод: `resubscribe_/confirm_/unconfirm_/rest_book_/version_/health_/band_of_one_pair_keeps_other`; и `confirmed_usdc_leaves_usdt_dead`: тихая X-USDC подтверждена, X-USDT
мертва — направление с X-USDT не считается.

### 9.7. Нагрузка на DEX и узел
Пулы монеты подписываются, если у неё есть торгуемая пара на бирже (core/subscribe.rs:163). С двумя валютами их больше. По docs/DECISIONS.md:6309 у бота Base **монет станет 88 вместо 13, в 6,8 раза**.
| Что | Сейчас | Станет | Откуда число |
|---|---|---|---|
| Монет с пулами | 13 | до 88 | DECISIONS |
| Пулов, подписок на события, вызовов узла в секунду, время загрузки | не мерено | не мерено | **не проверено**: живых настроек и базы я не вижу |
Рост пулов и запросов не обязан быть в 6,8 раза: у монет разное число пулов. Поэтому:
- П3.2 печатает в журнал запуска счёт монет, пулов, подписок и вызовов узла — «без второй валюты / с ней»;
- П9 снимает числа на копии базы и сверяет с пределами узла из настроек бота. Не помещается — релиз не включает вторую валюту в списке, пока узел не расширен; это решение владельца по числам, а не запрет в коде;
- порядок загрузки: сначала монеты, что были, затем новые — прежние начинают торговать не позже нынешнего. Тест `subscribe: old_coins_load_first`.

## 10. Скорость

### 10.1. Что на пути «сигнал → ордер»
| Шаг | Новое | Сеть | База | Ожидание |
|---|---|---|---|---|
| Кадр → рынок | ключ с `Cash` (у основной — пустое значение) | 0 | 0 | 0 |
| Сигнал | умножение цены на отношение, только V ≠ D | 0 | 0 | 0 |
| Две пары одной монеты | порядок в проходе — по прошлым спредам из памяти, до цикла (5.2) | 0 | 0 | 0 |
| Отсев, верх объёма, подбор | прежний код: валюты сторон равны после приведения | 0 | 0 | 0 |
| Выбор R | справочники, стакан обмена, K — из памяти | 0 | 0 | 0 |
| Другой маршрут продажи на DEX | до 1–2 расчётов на готовом объёме по пулам в памяти, только если R больше одного | 0 | 0 | 0 |
| «Ждёт пополнения» | чтение карты до замка | 0 | 0 | 0 |
| Предпроверка | R по памяти; удержание вывода — тот же один запрос, та же валюта V | 0 | 0 | 0 |
| Баланс | тот же один запрос, тикер V вместо основной | 0 | 0 | 0 |
| Открытие сделки | снимок внутри прежней записи; сравнение резерва — только со списком, в памяти, вне замка учёта (6.7) | 0 | 0 новых | 0 |
| Ордер | символ пары из памяти | 0 | 0 | 0 |
| Продажа | R ещё раз по памяти; за R на DEX — та же одна сборка | 0 | 0 | 0 |

Обмен, запись ID, K, прогрев — после закрытия сделки или в фоне.

### 10.2. Чем доказывается (К16)
`tests/multicur_requests_770.rs`. Площадки-счётчики считают каждый вызов контракта `Venue` с сетью и каждую запись в базу от `candidates::enqueue` до `trade()` и от
зачисления до ордера продажи, на записанных стаканах и пулах.
- `single_currency_same_calls`: список вызовов по порядку равен снимку `tests/data/multicur_770/calls_before.json`, снятому на `f1042335e` тем же тестом.
- `two_currencies_same_calls`: у Д3 и Д6 счёт тот же, отличается только тикер.
- `no_rest_from_calc`: 1000 тиков со списком — 0 вызовов `quote_rest`, 0 запросов стакана обмена.
Сторож `tests/order_requests_1223.rs` остаётся; строк в `more.txt` быть не должно.

### 10.3. Нагрузка и К17
- Направлений больше: биржа ↔ DEX — по одному на валюту; биржа ↔ биржа — произведение. Пример №40: 12 → 36.
- **Тик пары пересчитывает только направления с этой парой.** `Run.venues` (core/tick_plan.rs:48) → множество (площадка, `Cash`). Тик пары к основной валюте у биржа ↔ DEX считает столько же, сколько сейчас.
- Порядок в проходе: прежний; пары одной монеты и тех же площадок меняются местами по спреду прошлого прохода (5.2). Прошлого спреда нет — сначала основная валюта.
- **Одна котировка DEX на две пары (О4).** Сейчас объём = `usd / ref_price` (core/prices.rs:143), опорные цены пар разные — и общая память (core/quote_cache.rs) не помогает: она отдаёт только точно тот же объём и работает
  лишь при заданной `signal.dex_quote_cache_ms`. Решение для монеты, у которой на бирже больше одной годной пары:
  - опорная цена у направлений с той же биржей и DEX одна — в D, по основной паре биржи, а по другой — только если основной нет (решение судьи 29.12: тонкая вторая пара не меняет объём проверки основной); значит, и объём один;
  - котировка DEX на этот объём живёт в памяти **прохода** (`evaluate_order::Pass`, core/evaluate_order.rs:152) и берётся второй парой оттуда. Проход кончился — память пуста, от настройки не зависит.
  У монеты с одной парой — прежний код. Тест `directions: two_pairs_one_dex_quote` — счётчик вызовов DEX равен 1. Полный расчёт кандидата котирует DEX сам: у двух пар это два расчёта, так и считаем.
- **Замер:** `tests/multicur_tick_bench_770.rs` (`--ignored`, release) и вызов в `.github/workflows/replay-hot-bench.yml`. Данные — записанные окна `tests/data`. Допуск — judge-2, п. 2:
  | Случай | Что меряем | Допуск |
  |---|---|---|
  | Одна валюта | расчёт одного направления и проход монеты: медиана, p99 | разницы нет **в пределах шума**. Шум = размах 5 прогонов до правки (`f1042335e`); 5 прогонов после должны лечь в него. Число шума — в отчёт П9 |
  | Две валюты | расчёт одного направления | не больше +3 % |
  | Две валюты | проход монеты целиком и ожидание в очереди кандидатов | допуска нет, публикуется число |
  Вторая пара удваивает работу прохода у биржа ↔ DEX; это цена второй ситуации, и она должна быть видна числом.
- Лимитов по времени и новых мест очереди не вводим.

## 11. Экран, Telegram, API, отчёты

Валюту суммы отдаёт сервер рядом с суммой. Экран её не вычисляет (№46). Одна валюта — тексты прежние.

| Где | Что показано |
|---|---|
| Настройки биржи | список валют; галочка; K каждой валюты, в том числе валюты сети вне списка, «авто / вручную», «обновлён 14:05, стакан USDC/USDT», прошлое значение; причина последнего сбоя |
| Живой экран | две строки: «X (USDT): MEXC → DEX», «X (USDC): MEXC → DEX». Ключ строки — с валютами (ui/src/lib/coreLabels.js:101, liveGrid.js:43). «Почему нет направления» — текст из 5.1 |
| Кандидаты, карточка сигнала | цены в V и в D, применённый K, маршрут «вернуть USDC → обмен на MEXC», цена обмена отдельной строкой |
| Монеты | по каждой паре: торгуется, закрыта, нет канала, нет K, делистинг |
| Сделки | валюты покупки и продажи, K входа, шаги возврата и обмена, остаток, затраты по статьям |
| Ручное управление | состояния 6.2 словами: «300 USDC на MEXC ждут обмена в USDT — биржа отклонила: …»; кнопки 6.2; у ждущего обмена — причина и «Проверить сейчас» |
| Балансы, кошельки | строка на валюту и «всего ≈ N»; у кошелька DEX — D и отдельно «R сделок в пути» |
| «Продать» в «Балансах» | запрет для всех валют списка |
| «Перевести» | выбор валюты; занятость — по (откуда, куда, валюта) |
| Telegram | направление и суммы с валютой; карточка закрытия — после обмена, одна (505, О9); события `quotes.k_missing`, `cash.swap_refused`, `cash.swap_unknown`, `cash.swapped` в каталоге; меню «Балансы» и «Перевести» — по валютам |
| API | `Direction` с `buy_cash`/`sell_cash`, когда не основная; `/api/wallets` — список сумм, прежнее поле `usdt` остаётся суммой основной; `POST /api/cash_swap` — кнопки обмена; `GET /api/quote_k`; `GET /api/rollback_770` |
| Отчёты | столбцы «Валюта пары», «K», «Обмен»; капитал — все валюты через K; зашитое «USDT» → валюта сети |

Цвет, форма и порядок прежних экранов не меняются.

## 12. Пакеты

### 12.1. Порядок и зависимости
Порядок строк — порядок работ. Каждый пакет ссылается только на строки выше себя. Каждый собирается отдельно **вместе с папкой tests/** (12.5), `cargo test` зелёный после каждого. Релиз один — после П9; П0-К выходит в нём же.

| № | Пакет | Что появляется | Зависит от |
|---|---|---|---|
| 1 | П0-К | бронь KuCoin считает валюту покупки | — |
| 2 | П0.1 | типы `Cash`, `Pair`, поля записей, `cur` и `no` в возврате | — |
| 3 | П0.2 | контракт с `&Pair`, дверь `ask.rs` (пока без перевода) и её сторож | П0.1 |
| 4 | П0.3 | ключи карт и надзор потока с валютой | П0.1, П0.2 |
| 5 | П0.4 | одна точка чтения валюты; сеть и D сделки (Б3) | П0.1 |
| 6 | П1.1 | настройки, список, отметка «список был» | П0.4 |
| 7 | П2.1 | MEXC, KuCoin, BingX: две валюты | П0.2, П0.3, П1.1 |
| 8 | П2.2 | Gate, Bybit, Binance, Bitget, OKX | П2.1 |
| 9 | П2.3 | HTX, Kraken, Phemex, Poloniex, XT | П2.1 |
| 10 | П3.1 | справочник: направление на пару; временный замок | П0.3, П0.4, П1.1 |
| 11 | П3.2 | подписка на пары, обмен и K, набор адаптера | П2.1, П2.2, П2.3, П3.1 |
| 12 | П1.2 | K, `cash_unit.rs`, сквозной тест кадр → цена | П0.2, П1.1, П3.2 |
| 13 | П4.1 | перевод внутри двери; `CashPlan` с границами в валюте пары | П0.2, П1.2, П3.1 |
| 14 | П3.3 | тик, сигнал, порядок пар в проходе, паузы | П3.1, П3.2, П1.2, П4.1 |
| 15 | П8.1 | учёт: снимок, факт в D | П0.1, П1.2 |
| 16 | П5.1 | баланс, резерв, бронь — вся валюта ордера | П0-К, П0.1, П0.4, П4.1, П8.1 |
| 17 | П5.2 | просадка, «мало денег», кошелёк | П1.2, П5.1, П8.1 |
| 18 | П4.2 | маршрут, контекст, цена докупки | П4.1, П5.1, П0.4 |
| 19 | П4.3 | DEX: продать за R | П4.2 |
| 20 | П2.4 | свой ID от ядра, окна, код дубля | П2.1, П2.2, П2.3 |
| 21 | П4.4 | предпроверка и ордер в валюте пары | П4.2, П5.1, П8.1 |
| 22 | П6.1 | `Converting`, функции состояния, индекс, номер части | П5.1, П8.1 |
| 23 | П6.2 | обмен на бирже | П2.4, П3.3, П6.1 |
| 24 | П6.3 | обмен на кошельке | П4.3, П6.1, П6.2 |
| 25 | П6.4 | возврат по снимку, перезапуск | П4.4, П6.2, П6.3 |
| 26 | П7.1 | докупка и общий возврат | П4.2, П6.4 |
| 27 | П7.2 | продажа, перегон, частичная покупка | П4.4, П6.4 |
| 28 | П7.3 | ручные кнопки | П6.4, П7.2 |
| 29 | П7.4 | прочие переводы, проверка отката | П6.4 |
| 30 | **П7.5** | **включение второй валюты: замок снят, бот Base от подписки до закрытия, факт всех Д** | П7.1, П7.2, П7.3, П7.4 |
| 31 | П1.3 | экран настроек | П1.2 |
| 32 | П8.2 | экраны, API, Telegram | П7.3, П7.4, П1.3 |
| 33 | П8.3 | окна, реплей, отчёты | П4.1, П8.1 |
| 34 | П9 | приёмка | все |

**Недоделанное не торгует.** Прежний отказ (core/dirctx.rs:197) сравнивает только основные валюты и вторую пару не остановит. П3.1 вместе с новыми направлениями ставит временный замок в
`executor::accepted_with_depth` (core/executor.rs:93): «валюта пары ещё не подключена» — для направления, где хоть одна `Cash` не `Base`; П4.1 вместе с типом `CashPlan` добавляет условие «или есть `Calc.cash`». Стоит он на входе исполнителя, а не в контексте: расчёт,
отсев и подбор второй пары проверяются тестами раньше, чем она начнёт торговать. Тест `second_currency_does_not_trade_yet`. **Замок снимает отдельный пакет П7.5** — после продажи (П7.2), запрета смешивать валюты в группе (П7.1), кнопок (П7.3) и отказа «отдельного»
перегона (П7.4). До него пакеты П6.2–П7.4 проверяют свои шаги с записи сделки в нужном состоянии: «продано», «пришло», «обмен идёт», а не от сигнала. П9 ищет текст «ещё не подключена» в исходниках — должно быть пусто.

**Общее для каждого пакета:** таблица WIRING его строк; шапки и комментарии файлов; строка в ARCHITECTURE.md; настройка — в SETTINGS_CASES.md тем же коммитом; для файлов под сторожем — «было / стало» и причина; полный прогон
тестов один, по правилам RULES.md.

### 12.2. Пакеты

**П0-К. Бронь KuCoin.** Файлы: core/cash_order_prepare.rs `before_send`; core/cash_holds.rs (комментарий); core/cash_order_tests.rs. Раздел 8. Первый по порядку, в общем релизе. Меняет поведение и при одной валюте — у Base **и у Ethereum** (12.6).

**П0.1. Типы. Разница с прежним — ноль.**
- Новые: core/types/cash.rs, core/types/px.rs (`OwnPx`, `UnitPx`, `Px`, `OwnBook`, `UnitBook`, `Unit`), core/types/cash_tests.rs. Правка: core/types/mod.rs, market.rs (`Direction`, `OrderBook`, ручной `Debug`), trade.rs (`Quote`, `TradeRequest`), gateway/pending.rs, core/cash_return_state.rs (`cur`, `no`, `unasked`),
  cash_accepted.rs, deal_group.rs, deal.rs (`cash: Option<Box<DealCash>>`, `cash_net`), registry.rs (`Presence.more`, `base_off`), costs_types.rs (`Calc.cash` и тип `CashPlan`), sell_split.rs (`Lot.price`).
- **Все новые поля открытых структур — здесь**, даже если смысл они получат позже: литералы в `src` и `tests` правятся один раз.
- Механически `Cash::Base` / `None` во всех литералах — src и tests (числа в 2.3). Каждое `Cash::Base` в `src` сразу получает строку в `cash_base.txt` (4.2): причина и пакет, который его заменит. Делать скриптом, правку проверять `git diff --stat` и сборкой.
- Тесты: `cash_tests.rs`, `tests/multicur_json_770.rs`, `tests/cash_base_guard_770.rs`.

**П0.2. Контракт с `Pair` и дверь. Ноль.**
- gateway/contract.rs: `&Asset` → `&Pair` в `quote`, `quote_for_size`, `quote_fills`, `quote_fills_for_size`, `quote_local`, `quote_after`, `quote_breaks`, `quote_snapshot`, `quote_rest`,
  `rest_book_prerequisite`, `price_band`, `sell_band`, `warm_presell`, `signal_epoch`, `rate_bound`, `window_tap/untap`, `LocalSellOrder.asset`; `subscribe_market(Vec<Pair>, loaded)`. Без изменений: сети, вывод, депозит,
  баланс, DEX ↔ DEX.
- 20 реализаций в src и 13 в tests: меняются сигнатуры; тела читают поля через `Deref`, `asset.clone()` — на `pair.asset().clone()`. CoinEx — только сигнатуры.
- Новый **core/ask.rs**: все функции 4.2 под своими именами, `UnitBook`/`OwnBook`, `Px` у worst.rs. Перевода пока нет, `unit = None`, обе цены равны. Обязательный `&Cash` у функций из 4.2. **Все вызовы первой таблицы 4.2** переходят на дверь: costs_quote.rs, size_point.rs, sieve_side.rs, frozen.rs, side_quote.rs, signal_dex.rs, prices_quotes.rs,
  profit.rs, size_breaks.rs, ride_cross.rs, ride_pair.rs, return_depth.rs, return_depth_book.rs, exec_book.rs, exec_book_flight.rs, trade_ops.rs, dust.rs, relay_part.rs, relay_part_target.rs, sale_preview.rs, gas_buy_plan.rs,
  native.rs, convert.rs, window_deal_run.rs, price_band.rs, sell_band.rs, precheck.rs, tip_reprice_source.rs, cycle_curve.rs (`Ask::dex_dex`), convert_at.rs, report/snap_price.rs, replay/source.rs. Тикер площадки для двери даёт прежний `venue_ticker::on_venue`.
- **Таблицы «Худшая цена» и «Все чтения стакана» из 4.2 — целиком в этом пакете**: worst.rs, costs_quote.rs, costs.rs, costs_exit.rs, trade_ops.rs, precheck_sell.rs, balance_sell_check.rs, partial.rs, manual_price.rs, manual_price/near.rs, sell.rs, sell_fresh.rs, sell_split.rs,
  sell_band.rs, sell_band_walk.rs, sell_band_cmd.rs, sale_preview.rs, card.rs, card_book.rs, evaluate.rs, card_max.rs, uncapped.rs, gas_low.rs, tip_budget.rs, channel_cost_rate.rs, size_params.rs, precheck_hint.rs, episode_snap.rs, feed_print.rs, signal_ctx.rs, bound_in.rs, bound_in_parts.rs,
  tip_reprice.rs, replay/raw_signal.rs. Смысл чисел не меняется — меняется тип.
- Тесты: весь прежний набор; **`tests/ask_door_guard_770.rs`**; `cash_base_guard_770.rs` — строк стало больше, причина у каждой; `tests/multicur_circles_770.rs::circle_contract_untouched` — подписи `dex_cycles`, `cycle_*`, `dex_convert_*` прежние.

**П0.3. Ключи с валютой и надзор потока. Ноль.**
- gateway: core_out_item.rs, core_out_book.rs (`book`, `invalidated`), events.rs (`Invalidated`, `SpotPairs`, `SpotPairState`), book_lost_log.rs, contract.rs — методы 9.6, feed_health.rs (`PairHealth`, `Resub`).
- core: market_state.rs, market_apply.rs, market_read.rs, book_marks_on.rs, touched.rs, exec_book.rs, exec_book_fail.rs, exec_book_flight.rs, quote_cache.rs, signal_dex.rs, vol.rs, sigma_plan.rs, feed_need.rs, feed_hold.rs, **feed_watch.rs, feed_watch_action.rs, feed_watch_conn.rs, feed_watch_logic.rs, feed_watch_act.rs, feed_watch_log.rs, feed_confirm.rs, feed_confirm_queue.rs**,
  feed_rest_book.rs, ticker_index.rs, tick.rs, tick_sched.rs, tick_plan.rs, pairs_fresh.rs, dirctx_venue.rs:24 `pair_rules`, return_depth*.rs, tip_reprice_source.rs и вызовы приложения Б карты.
- Тесты: `tests/multicur_keys_770.rs`: `two_books_do_not_overwrite`, `kept_frame_of_other_pair_survives` (очередь), `invalidated_drops_one_pair`, `pairs_event_replaces_all_currencies_at_once`, `order_book_key_has_currency`,
  `sigma_of_two_flat_prices_is_zero`, `quiet_pair_is_per_currency`; `tests/multicur_feed_770.rs` — по одному на метод 9.6.

**П0.4. Одна точка чтения; сеть и D сделки.**
- Новые: settings/venue_quotes.rs (пока список всегда из одной), core/quotes.rs. Все чтения `venue.quote_asset` бирж из приложения А → сюда; `settlement_market::ticker` и `quote_unit::of` остаются обёртками. DEX не трогаем.
- Сеть (5.1, шаг 0): cex_net.rs `of_coin`, `of_deal`, cash_chain.rs `by_coin` (вместо `by_kinds`: вид сторон больше не нужен) и `of_deal`, net_cash.rs `of_deal`; запись `Deal.cash_net` при открытии; семь мест с сетью сделки и restart.rs:57; `of_venue` — только там, где есть сделка. **reconcile.rs и cash_sources.rs не трогаем.**
  У бота BSC разницы нет; у Base и Ethereum деньги **новых** сделок биржа ↔ биржа идут по сети монеты.
- Тесты: `tests/quote_asset_reads_guard_770.rs`, `tests/cash_tag_guard_770.rs`; `tests/multicur_net_770.rs`: `legacy_base_uses_coin_net`, `legacy_bsc_net_unchanged`, `old_deal_keeps_old_net`, `single_currency_sources_unchanged`, `recompute_uses_same_net`, `third_exchange_return_uses_coin_net`, `new_base_deal_uses_coin_net`, `circle_record_unchanged`; `tests/multicur_refuse_770.rs`: `refused_before_deal_with_reason`, `running_and_old_deals_are_not_refused`,
  `ethereum_usdt_directions_stay`, `base_usdc_passes_currency_gate`, `closed_return_net_is_refused_before_deal`, `bsc_coin_is_not_asked`; `tests/multicur_return_770.rs`: `close_and_retry_use_deal_net`, `group_pieces_use_deal_net`, `returned_to_bot_keeps_old_net`; сторож `tests/deal_net_guard_770.rs`; правка ожидания в core_usdt_chain_cexcex_base.rs и cex_net_533.rs.
- Отказ «валюту бирж сеть монеты не принимает» — до сделки (net_cash.rs `gate`), причина словами: сеть и валюта. Идущая сделка берёт сеть из своей записи (dirctx.rs `build_held` → cash_chain.rs `of_deal`).

**П1.1. Настройки, ядро.** settings/catalog/base.rs (5 ключей, подсказка `venue.quote_asset`), settings/catalog/dex.rs (подсказка `dex.net_currency`), settings/store.rs `set_checked` (:241), settings/value.rs (проверка `ТИКЕР число`),
settings/venue_quotes.rs (настоящий список, правила записи, `K_MEASURE`), новый api/settings_io_quotes.rs (импорт валют), api/settings_io_apply.rs, api/settings.rs и api/settings_io.rs (служебной отметки не видно), core/rebuild_rule.rs, gateway/network_hint.rs, settings/advice.rs, docs/SETTINGS_CASES.md, SETTINGS.md, FIRST_RUN.md. Тест
`tests/multicur_settings_770.rs`, сторож описаний.

**П2.1. Адаптеры MEXC, KuCoin, BingX.** Общее: gateway/symbols_quote.rs — набор валют `loaded` от ядра. У каждой: symbols.rs, symbols_parse.rs (фильтр по набору, ключ (тикер, `Cash`)), pairs.rs, book.rs (`Books`, валюта комиссии из правил
пары), ctx.rs `symbol`, order_rules.rs `ready`, market.rs, pairs_watch.rs, delist.rs, fees.rs, account_update.rs, поток стаканов ws*.rs (в их числе mexc/ws_sess.rs `resubscribed` — по символу). Плюс mexc/settle_order.rs, kucoin/withdraw_quota.rs,
bingx/transfers.rs:94, bingx/symbols_qty.rs.
**П2.2. Gate, Bybit, Binance, Bitget, OKX.** То же; binance/mod.rs:135 (своя сделка — по символу), binance/settle.rs, bitget/symbols_parse.rs:98, okx/market.rs:40, 70 (предел 30 к стаканам не относится — при списке не применять), okx/symbols_parse.rs:65.
**П2.3. HTX, Kraken, Phemex, Poloniex, XT.** То же; phemex/fees.rs:128, phemex/networks_crawl.rs:89, poloniex/order_rules.rs:115 и сторона пары `USDT_USDC`, xt/symbols.rs:217, kraken/trade.rs:42.
CoinEx — только правки сигнатур, без которых не соберётся (в П0.1–П0.3); список валют для неё не включается.
- **Сделано в П2.1 (образец для П2.2 и П2.3).** Карта адаптера по паре — gateway/by_pair.rs; набор валют — `LoadedQuote`: `take` (из подписки), `needed` (что грузить), `sure` (держит ли адаптер валюту), `check_pair`.
  Перед ордером — `Symbols::ensure_pair`: нехватка чужой валюты ордер в основной паре не задерживает. `DelistItem.cash` — валюта снимаемой пары; ядро читает её в П3.3. Пустой набор = одна основная: П3.2 даёт набор
  в каждой подписке, и в пустой, иначе ордер незавершённой сделки в другой валюте получит отказ.
- **Критик П2.1, О1 (29.12).** Набора валют ещё не было (перезапуск, подписки нет) — `sure` отвечает StaleData: ордер не ушёл, ядро повторяет. Набор есть, валюты в нём нет — NotApplicable. Тест `named_order_before_first_subscribe_is_retryable`.
- **Критик П2.1, О2 (29.12).** Денежные пути второй пары — `tests/multicur_orders_770.rs`: `frame_goes_to_its_pair`, `sell_and_market_sell_use_own_pair` (сумма, средняя, валюта комиссии), `lost_reply_is_found_after_currency_left`,
  `venue_without_second_currency_keeps_base`, `kucoin_threshold_is_of_own_pair` — у восьми бирж; П2.3 добавляет свои в тот же список `MULTI`.
- **Критик П2.1, М5 (решение судьи 29.12).** Возврат без подписи валюты при расхождении основной валюты (у биржи, где деньги, или у биржи, куда они идут) не отправляется: core/cash_return_drift.rs. Дополнено О1 критика П2.2 — ниже.
- **Сделано в П2.2.** Страховки стакана (bybit/backup.rs, okx/backup.rs, binance/fast.rs) — по паре. Bitget — `Catalogs`: каталог Classic на валюту; OKX — предел 30 только у биржи без списка валют, `state_of` — все спот-пары.
  Bybit и Binance серверам GitHub не отвечают (403, 451): записи пар к USDC и кадров этих бирж нет, в тестах — составлено по документации; снять до П9.
- **Критик П2.2, О1 (решение судьи 29.12).** При заданном списке валют (отметка у биржи выручки или биржи покупки) новая часть возврата сразу подписана валютой продажи: `Cash::Named` — из самой продажи, без подписи —
  значение `venue.quote_asset` по settings_history от начала сделки до продажи (core/cash_return_sold.rs). За это время валюта менялась — «не вернулись», решает человек. Правила отправки (core/cash_return_drift.rs `verdict`):
  часть с подписью идёт, если это нынешняя основная валюта; подпись = отметка, а основную сменили — ждёт; иначе «не вернулись». Часть без подписи: выручка в валюте отметки — как М5; в другой или неясно — «не вернулись», и после
  исправления сама не уходит. Причина называет биржу, обе валюты и что делать. Подпись переходит из состояния в состояние в `cash_return_parts::put` (часть П6.1, нужная для денег). Перегон не основной валюты — П6.4.
- **Критик П2.2, М1–М4.** OKX: ставка пары — `feeGroup` по `groupId` справочника, общая `taker` — запасная; живой ответ — до П9. Куски общего возврата группы ждут и продолжаются сами. Состояние части после ожиданий читается
  заново. Потерянный ордер пары OKX с неразборчивым шагом ищется — тест `lost_order_of_pair_with_bad_step_is_searched`. М5, М6 — до П7.5 (WIRING).
- **Сделано в П2.3.** HTX, Kraken, Phemex, Poloniex, XT — в `MULTI` (13 бирж), одна валюта только у CoinEx. Phemex — `SpotPairs.cut`: пары второй валюты, которым не хватило 100 каналов (20 × 5), с причиной «нет места в каналах»;
  режется с конца списка ядра, основная валюта не режется. Poloniex — `USDT_USDC` перевёрнута: USDC → USDT — покупка; «> 1 USDT» — только у пар к USDT. XT — версия справочника только при том же наборе валют
  (`LoadedQuote::holds`). Kraken — имена всех пар ответа (`wsname`) для потерянного ордера.
- **Неразборчивая пара к другой (не основной) валюте (координатор 29.12) — для П2.1, П2.2 и П2.3.** Она пропускается с записью venue.symbols при смене списка и справочник не роняет: одна кривая пара к USDC не останавливает
  торговлю к USDT. У основной валюты поведение каждой биржи прежнее. Образец — `parse_other` у MEXC и BingX, `by_pair::Skipped`. Тест `bad_pair_of_other_currency_is_skipped` — на каждую биржу.
- **Первый шаг П2.1 (критик П0.3, О2; судья 29.12): чужая валюта — отказ.** Пока адаптер не держит пары этой валюты, котировка (`quote`, `quote_snapshot`, `quote_rest`, `quote_deep`), ордер (`trade`), подписка (`subscribe_market`) и действия со стаканом (`book_confirmed`, `book_unconfirmed`,
  `book_version`, `book_from_rest`) на неё дают `NotApplicable`, а не ответ основной пары. По возможности — одной общей проверкой в двери или контракте. У CoinEx отказ остаётся навсегда. Тест на каждую биржу: `unknown_currency_is_refused`.
- Тест `tests/multicur_adapters_770.rs` — по тесту на каждую из 13 бирж: на записанном справочнике два стакана и две пары не затирают друг друга, ордер идёт в символ своей валюты, комиссия — в валюте пары. `poloniex_pair_is_inverse`: USDC → USDT —
  покупка, сумма и курс верны. `dropped_currency_keeps_swap_pair`.
- Тест `tests/multicur_channels_770.rs`. Построчно адаптеры, кроме MEXC, до сих пор никто не прошёл — это обязанность пакета.

**П3.1. Справочник.** registry_build.rs, registry_merge.rs, presence.rs, registry.rs (`more`, `base_off`, `pair`, `directions`, `at`), registry_native.rs, registry_chains.rs, inner.rs (`cash_addr`), coin_book.rs, rebuild.rs, rebuild_build.rs,
rebuild_blacklist.rs, rebuild_report.rs, coins_view.rs, settlement_market.rs, settlement_pool.rs, cash_same.rs, venue_ticker.rs, start_reason.rs; executor.rs — временный замок. Чтения `excluded` — по таблице 2.7. Тест
`tests/multicur_registry_770.rs`: `two_directions_per_pair`, `usdt_only_coin_has_direction`, `list_currency_is_not_a_coin`, `foreign_currency_still_a_coin`, `usdc_open_usdt_closed`, `cex_cex_is_product`, `list_change_rebuilds`,
`second_currency_does_not_trade_yet`, `coinex_gets_no_second_pair` (критик П0.2, М4: у CoinEx пакета П2 нет — вторую пару ей не давать).
**Не принимать П3.1**, пока в `cash_base.txt` есть строки «заменит П2.x» (критик П0.3, О2).
- **Сделано в П3.1.** `Presence.can_buy`/`can_sell` — пары к основной валюте; закрыта она (`base_off`) — любой из остальных: иначе сторона «только покупка» основной пары терялась бы при открытой второй. Состояние одной пары — `Presence::pair`,
  годные пары — `Presence::open`. Две причины сверх проекта: `Exclusion::NoChannel` (К27, раздел 9.2) и `NotInList` — основную валюту убрали из списка (9.4): новых направлений в ней нет, идущая сделка доводится (`Presence::serves`).
  Цели перегона (relay.rs, manual_relay_targets.rs) — биржи с годной парой к основной валюте: продавать на цели в другой валюте научит П7.2. `Market::new` (settlement_market.rs) оставлен на `venue.quote_asset`: он только включает бронь
  покупки KuCoin, а `is_money` при валюте сети в списке её выключил бы. settlement_pool.rs валюту биржи не читает — менять нечего. Прогон записи (replay/raw_filter.rs) — одна валюта до П8.3.
- **Критик П2.3 (решения судьи 29.12).** О1: Phemex сам ставит пары к основной валюте вперёд перед урезанием каналов — до П3.2, дальше порядок даёт ядро (9.1). М1: часть с подписью ждёт и при расхождении у биржи покупки. М2: OKX — одна запись, когда ставка группы и общая у пары к USDT разные.
  М3: Kraken — имена пар одной записью со справочником. М4: тесты — `cash_return_drift_770`, `core_piece_drift_770`. М5: Phemex и XT — в WIRING до П7.5.

**П3.2. Подписка и надзор.** subscribe.rs, sub_state.rs, subscribe_assets.rs, feed_hold.rs, feed_need.rs, feed_watch*.rs, quote_switch.rs, quotes.rs `loaded`. Тест `tests/multicur_subscribe_770.rs`: `order_is_swap_deals_base_rest`,
`add_currency_keeps_books`, `removed_currency_held_by_deal`, `known_includes_usdt`, `old_coins_load_first`, `single_currency_same_list`, `two_pairs_of_one_coin`. Валюта — в ключе и у sub_state.rs:34 `have`, и у feed_hold.rs `want_disabled` (сейчас отбрасывает её из `holders`) и `cash_on`.
- **Сделано в П3.2.** Порядок и набор — core/subscribe_pairs.rs, набор валют — `quotes::loaded` = `known` без основной (её адаптер знает сам; без списка набор пуст, как раньше). Пара обмена подписывается в обе стороны: какая из них есть, знает
  справочник биржи. Порядок пар в сравнение подписок не входит (sub_state.rs): сделка началась — стаканы не гаснут. Пока справочник пар биржи не пришёл, «монета без пары к основной» ещё неизвестна, и порядок внутри пункта 4 — по тикеру; потом подписка
  из-за одного порядка не поднимается. Счёт «без второй валюты / с ней» — в строке журнала core.subscribe: пары у биржи, монеты и известные пулы у DEX; вызовы узла по монетам не считаются — замер П9.
- **Критик П3.1 (решения судьи 29.12).** О1: `Quotes.held`, `known` — валюты незавершённых сделок и возвратов (feed_hold.rs `currencies`): в деньгах биржи, в справочнике с причиной `NotInList`, в подписке; новых направлений нет, идущая сделка доводится.
  М1 — `old_coins_load_first`; М2 — второй снимок `registry_live.txt`; М3 — cash_same.rs без сборки списков; М4 — `dex.net_currency` толкает пересборку. «Обмен» как состояние появится в П6 — добавить в `currencies`.
- **Критик П3.2 (решения судьи 29.12).** О1: у биржи подписка сравнивается множествами (тикер, валюта, адрес, сеть) — новое имя монеты или новый адрес поднимает её заново; у DEX — по адресу; порядок пар и валют набора не в счёт (М1). О2: `is_money` сначала
  сверяет основную валюту, `currencies` идёт по набору unsettled.rs, а не по истории. О3: часть возврата без подписи держит валюты продаж на этой бирже и пары направления, ожидание группы (`DealGroup.wait`) — тоже. М2: пара кончившейся сделки держится, пока держится её валюта, —
  новая подписка одна. М3: конец возврата сам толкает пересборку (`feed_hold::released`). О4: gateway/contract.rs `reorder(pairs)` — тот же набор в новом порядке; пуст у всех, кроме Phemex
  (phemex/subs.rs `order`): соединений не трогает, действует со следующей пересподпиской адаптера, а причина `cut` до неё — о подписке, что идёт. М5: `subscribe_pairs::wrong_seats` — вторая пара монеты с каналом, а пара старшего места без него: биржа подписывается
  заново, раз на приход справочника пар и только без сделок на ней. М4: справочника монет нет и сделок нет — подписки нет. М7: `released` смотрит и на продажи, и на `group.cur`. М8: «не вернулись» место пары монеты не держит, валюту и пару обмена — держит. Биржа без списка — ничего этого нет. С1: о паре обмена предупреждает `by_pair::missing_main`, только если у биржи нет обеих сторон.

**П1.2. K.** Новые: **core/cash_unit.rs**, core/cash_rate.rs, core/cash_rate_job.rs, api/quote_k.rs. Правка: запуск ядра (engine.rs), core/persist.rs (вид `quote_k`), notify/catalog.rs. Стоит после подписки: пара обмена уже приходит настоящим кадром. Тесты
`tests/multicur_k_770.rs`; сквозной `tests/multicur_k_wired_770.rs::frame_to_price` — кадр адаптера → подписка → K → `cash_unit::to_unit`.
- **Сделано в П1.2.** Память — `cash_rate.rs`: биржа → валюта → `Rate` (ещё `was` — прежнее значение и причина, почему K нет или он старый). Задача — по одной на биржу, кроме CoinEx; у биржи без списка она ждёт список: ни чтения стакана, ни записи, ни строк журнала,
  ни уведомлений. Задача получает валюты из `quotes::known`, кроме USDT: K(USDC) нужен и бирже с основной USDC — без него пара к USDT не пересчитывается. Повтор — по кадру не монеты справочника или по пересборке; таймер — только на период.
  «Пары нет» говорится, когда пара обмена уже была в подписке биржи; до этого задача ждёт молча.
- **Отступления, утверждены судьёй 29.12.** 1) dirctx.rs `build_with`: вход в пару во второй валюте без K — отказ «нет K для USDC на BingX: X/USDC не пересчитать в валюту сети» (`cash_rate::stops`); у основной валюты — только сравнение подписи; идущая сделка (`build_held`) не
  проверяется. 2) tick.rs `schedule_book` и rebuild.rs — толчок задаче K; кадр монеты до него не доходит и замка не берёт. 3) `cash_unit::to_unit` и `Rates::ratio` возвращают ошибку `NoRate`, если K нет: сумма 1:1 молча невозможна. Ещё inner.rs — поле памяти K,
  types/px.rs — `Unit { rates }`, D внутри `Rates`; собирает её П4.1.
- Тесты: `multicur_k_770.rs` — `k_updates_on_start_and_by_period`, `manual_flag_stops_auto`, `failed_update_keeps_old`, `restart_restores_saved`, `no_list_no_work`, `one_calc_one_k_and_deal_keeps_entry_k`; `multicur_k_wired_770.rs` — `frame_to_price`, `no_swap_pair_is_told_once`;
  `multicur_k_stop_770.rs` — `second_currency_waits_for_k_and_main_does_not` (обе основные валюты, выход без K). Кадры пары обмена — запись BingX и Poloniex tests/data/swap_quotes_2026-12-29 (tools/public_record/swap_quotes.py).
- **Правки критика П1.2.** О1: GET /api/quote_k — строка на каждую валюту, которой K нужен; K нет и причины нет — «ждём подписку на пару обмена» или «биржа выключена», только на экране. О2: `quotes.k_missing` уходит, пока его не выключили. М1: торги парой обмена
  остановлены — своя причина, без уведомления. М2: пары нет — задача ждёт только пересборки; таблица K не заменяется такой же. М3: пара исчезла при действующем K — одно уведомление. М4: USDT бывает и монетой справочника — её кадр задачу тоже толкает; никто не ждёт
  кадра — одно чтение счётчика, без замка. М6: `quotes::need_k` — K нужен обеим валютам сочетания «валюта биржи, валюта сети», если они разные; единственная валюта списка = валюта сети — K не ищется.
- «Пары нет» могло сказаться рано: подписка уже отмечена готовой, а её SpotPairs ещё в очереди тика. Теперь ядро после ответа адаптера шлёт тем же каналом `MarketEvent::Listed { venue, loaded }` (gateway/events.rs, core/subscribe.rs, `MarketState::listed`): метка применена — SpotPairs этой
  подписки применён раньше. Ожиданий нет; у биржи без списка валют метки нет.

**П4.1. Перевод внутри двери.** ask.rs (`UnitBook` и `UnitPx` — через K, `Unit` из контекста), costs_source.rs, costs_types.rs (`CashPlan.own`), costs.rs, costs_exit.rs, evaluate.rs, evaluate_order.rs:192 (в ряд σ — своя цена), prices.rs, prices_math.rs, size_params.rs, signal_probe.rs, dirctx.rs (правила пары в D), profit.rs,
convert.rs и convert_at.rs (параметр `unit`, 4.2), trade_ops.rs:510, 528, relay_value.rs:224, exec_book.rs, **price_band.rs** (коридор ордера — в D: его кладёт в контекст price_band.rs:179–180), costs_quote.rs:133 и tip_reprice_source.rs:105 (`Px::same`). Файлы sieve*.rs, size_point.rs, size_live.rs, bound_in*.rs не меняются: они уже за дверью. Тест `tests/multicur_k_once_770.rs` (4.6): строки расчёта; строки факта, просадки, продажи и докупки добавляют П8.1, П5.2, П4.4, П7.2, П4.2 — каждый свои; `sieve_works_for_two_currencies`, `loss_proof_works_for_two_currencies` (№35). Случаи `row_06` «правила» и «коридор», `row_08` «проверка сигнала». Сторожа: own_px_guard_770 ищет ещё `UnitPx::new`, `UnitBook::same`, `OwnBook::new`; ask_door_guard_770 — `<T as Venue>::quote(`, `Venue::quote` без скобки и `use …::frozen::*` (критик П0.2, М2, М3).

- **Сделано в П4.1.** Перевод — функции двери: `quote_in` (котировка), `View::within` (снимок: приведённый стакан рядом с сырым), `unit_px`, `unit_best`, `unit_sum`. Умножение — только там; множитель — `Unit::ratio` (cash_unit.rs). Переведённая
  котировка помечена валютой сети, сырая — в `Quote.raw` вместе с затратами биржи. Курсов нет, а пара не к основной валюте — отказ `сумма в чужой валюте`.
- `Unit { rates, base }`: `base` — основные валюты площадок (подпись `Base` тикера не несёт). Собирает `cash_rate::unit` один раз: в `DirCtx.unit`, у сигнала — на проход монеты (`unit_of`), у сделки — из её записи (`unit_of_deal`), у решения о входе — из плана
  (`CashPlan.unit`, `build_decided`). Списка валют нет ни у одной биржи — `None`: это одно сравнение поколения настроек, дальше код прежний.
- Источники расчёта (`Source`) отдают цены как есть; переводит их один раз costs.rs и costs_exit.rs. `Source::worst` — `OwnPx`: перепутать цену ордера с ценой расчёта не даёт тип. Поэтому size_point.rs, ride_quote.rs, side_quote.rs, signal_dex.rs не менялись.
- Не менялись из списка: exec_book*.rs (стакан ордера общий, курсы у сделок свои — приводит trade_ops.rs `sell_quote_unit`), price_band.rs и worst.rs (сверка в валюте пары).
- Отложено: виды затрат `SwapCex`, `SwapDex` — П4.2, где появится обмен; запасная пара газа к другой валюте списка — её нет в подписке (П3.2); направление, где основная валюта биржи — не валюта сети, контекст по-прежнему не собирает (П4.2).
- Тесты: `multicur_k_once_770.rs` (запись CAKE: `row_01_quote`, `row_05_order_bounds_are_raw`, `d03_budget_is_1001_unit`, `row_06_rules_and_band_are_raw`, `row_07_snapshot`, `sieve_works_for_two_currencies`, `row_04_best`, `twice_is_identity`, `never_is_refused`);
  `multicur_k_path_770.rs` (ядро целиком: `row_02_signal`, `row_03_reference`, `row_08_probe_floor`, `row_08_regions`, `k_change_keeps_sigma`, `size_point_sees_unit`, `one_calc_one_k_and_decision_keeps_plan_k`, `row_09_sale_and_third_coin`, `sieve_and_top_see_unit`);
  `multicur_single_nets_770.rs` — снимки прежней сборки для BSC, Base, Ethereum и прохода сигнала.
- Правки критика: вопрос двери (`Ask::price`, `View::price`, `View::unit`) о паре не к основной валюте без курсов — отказ; цену пары отдают `price_own`, `price_own_sized` — только файлам из списка сторожа `ask_door_guard_770`. Нет K у идущей сделки — код NotConfigured на бирже и на DEX: без повтора, причина человеку: «курсы сделки не записаны (USDC на BingX) — продайте вручную или заберите сделку». У биржи без списка валют причина — «основная валюта биржи …, а не валюта сети …».

**П3.3. Тик, сигнал, порядок пар, паузы.** tick.rs, tick_sched.rs, tick_plan.rs, evaluate.rs, evaluate_order.rs (`Pass`: опорная цена и котировка DEX прохода; `order`: пары по прошлому спреду), signal_ctx.rs, route_pause.rs, route_funds.rs (всё новое — только у бирж со списком),
route_funds_hold.rs, credit_event.rs, ledger.rs:127, delist.rs, delist_check.rs, executor.rs `accepted_with_depth`. Тест `tests/multicur_directions_770.rs`: `tick_recounts_only_its_pair`, `order_by_last_spread`, `no_last_spread_main_currency_first`, `deferred_directions_keep_order`,
`first_to_pass_takes_coin`, `single_currency_hold_unchanged`, `two_pairs_one_dex_quote`, `route_failure_pauses_both`, `pair_failure_pauses_one`, `empty_currency_waits_before_coin_lock`, `other_currency_credit_does_not_wake`,
`no_balance_events_no_hold`, `deal_close_releases_its_currency`, `delisted_pair_leaves_other` (и types/delist.rs:83, gateway/delist_page.rs: снятие одной пары не закрывает другую).
Сделано: `single_currency_hold_unchanged` и снимок прохода — в `tests/multicur_pass_single_770.rs`: он собирается и на прежней сборке. Котировка DEX прохода — core/pass_quote.rs, только сигнал. «Свободно 0» из-за резерва возвратов паузу не ставит до П6.2: снять её уменьшением резерва ещё нечем. Анонсы делистинга — по всем парам (gateway/delist_ann.rs `of_others`).

**П8.1. Учёт.** Новый core/deal_cash.rs; fills.rs (`trade`, `usdt`, `charge`, `transfer`), proceeds_ledger.rs (`add`, `cash`, `ledger_of`, `unit_in`), ledger.rs, deal_return_cost.rs, quote_unit.rs, deal_gas.rs, gas_stats.rs (параметр `unit`), plan_costs.rs и **все места класса
«в D» и «текст» таблицы 4.3**: sell_slip.rs, partial.rs, credit_recover_try.rs, credit_apply.rs, credit_text.rs, manual_own/{stop_late, taken_value, late_ask}.rs, closed_late.rs, balance_sell_report.rs, manual_outcome.rs, restart_buy.rs,
restart_resolve.rs, outcome_resolve.rs, relay.rs, manual_relay.rs, report/sig_link.rs. Тесты `tests/multicur_ledger_770.rs`: `different_currencies_do_not_cancel` (куплено за 1000 USDC, продано за 1001 USDT, K(USDC) = 1,001001: итог 0,00, а не +1,00),
`fee_of_other_currency_is_deducted`, `credit_dust_uses_pair_price` (credit_apply.rs:173, credit_recover_try.rs:81: цена покупки для правил биржи — в валюте пары, не в D), `setting_change_between_sale_and_close`, `day_reads_ready_result`, `slip_of_equal_sale_is_zero` (Base: план 1,0110 USDC, факт 1,0100 USDT при K = 0,9990 — «хуже плана» 0); `tests/money_sums_guard_770.rs`;
`circles: circle_fact_is_byte_equal_with_list`.

**П5.1. Баланс, резерв, бронь.** limits.rs, cash_return_hold.rs, cash_return_hold_text.rs, cash_return_hold_view.rs, cash_holds.rs, **cash_order.rs — пять мест одним пакетом: `opening` :41, сверка :187 и :195, запрос :229, прежняя валюта :239–244**, `adopt`,
cash_order_prepare.rs, fund_book_core.rs (`close` с тикером), fund_book_cmd.rs, fund_book_restart.rs, fund_book_restart/covers.rs, fund_book_legacy_check.rs, credit_event.rs, credit_expect.rs, transfer_tax.rs, withdraw_wait.rs, remain_others.rs. Валюта брони — из `TradeRequest.cash`; предел —
`Calc::own_buy_worst()`, `own_spend_max()`: без плана это прежние поля. Тест `tests/multicur_money_770.rs`: `kucoin_buy_in_second_currency` (открытие → сверка → бронь → остаток USDT уменьшен, вторая покупка на те же деньги отказана),
`kucoin_cap_is_own_price`, `usdt_balance_does_not_buy_in_usdc`, `hold_is_per_currency`, `kucoin_bucket_by_part_currency`, `r_on_wallet_not_sold_as_coin`; `tests/multicur_events_770.rs`: `own_return_of_second_currency_is_silent`, `own_swap_is_silent` (К26).

**Уточнено в П5.1.** Новый core/free_cash.rs — память свободных денег бирж со списком (О1, О2, М2 критика П3.3). `buy_free` отдаёт свободное в валюте сети (расчёт в ней), отказ «свободно 0» — в валюте пары; сырое — `Held.free`. Тесты пары без денег — `tests/multicur_empty_pair_770.rs`; бронь KuCoin — src/core/cash_order_tests.rs. `own_swap_is_silent` — П6.2, `swap_is_not_a_claim` — П6.2.

**П5.2. Просадка, «мало денег», кошелёк.** drawdown_fact.rs, drawdown_ledger.rs (`on_place` — `sold_value`), drawdown_pending.rs, busy_budget.rs, low_cash.rs, reconcile.rs, balances_cache.rs, balances_view.rs, cash_sources.rs. В reconcile.rs и cash_sources.rs новое — только ветка «список задан» (5.1, шаг 0). Тест
`tests/multicur_drawdown_770.rs`: `sum_of_currencies`, `k_refresh_is_not_a_loss`, `swap_gap_is_not_a_loss`, `second_currency_low_is_told`.

**Уточнено в П5.2.** Новый core/drawdown_cash.rs — деньги биржи по валютам для слепка; файлы проекта прежние, добавлены daily.rs, daily_load.rs, day_view.rs, proceeds_wait.rs, manual_halted.rs, notify/menu.rs, ControlBar.svelte — сделка, ждущая K, вне итога
дня (судья, 29.12). Чужое на счёте — по K слепка (так оно гасится ровно), своё в пути — по K входа. busy_budget.rs не меняется. `swap_gap_is_not_a_loss` — П6.2 и `pending_plan_includes_swap` — П4.2: обмена ещё нет. `sources_per_currency` — выбор валюты
перевода, П7.4; суммы по валютам уже отдаются (`Source.sums`).

**П4.2. Маршрут и план.** Новые core/cash_route.rs, core/cash_route_cost.rs; dirctx.rs (выбор R раньше сети вывода :298, замена отказа :197), dirctx_venue.rs:47, 58, net_cash.rs `gate`, net_ready.rs, costs_source.rs `ret` (и докупка, 5.2), core/types/cost.rs (2 вида), convert.rs `usdt_return`, start_reason.rs и no_price.rs (причины на
экране), intermediate.rs. Тесты `tests/multicur_cases_770.rs` — план всех Д; `d06_context_and_sieve_apply`, `no_route_reason_is_shown`, `below_minimum_is_too_small`, `mode_off_needs_no_route`, `single_currency_bsc_same_refusals`.

**Уточнено в П4.2.** Правки критика и решения судьи (review-p42) внесены.
- **Один маршрут у цены и плана.** Окончательный план считает core/cash_route_final.rs (из final_depth.rs `evaluate`) внутри признака «финальная котировка»: маршрут, чья цена вошла в прибыль, кладётся в план тем же значением. Решение о входе берёт
  маршрут плана; в плане его нет — деньги едут прямо, в валюте сети, другие маршруты не ищутся.
- **K двух бирж.** Затраты возврата = выручка по K биржи продажи − дошедшее по K биржи покупки − остатки меньше шага. Выгода обменов и разницы K гасит только их же потери: сверх нуля в прибыль не идёт. Комиссия вывода считается целиком — отсев вычитает её
  из верха прибыли, и меньше неё возврат стоить не может. Поэтому план Д7 меньше факта.
- **Сравнение маршрутов** — по полной цене в D: газ и комиссия третьей монетой переведены теми же курсами, что расчёт. Есть прямой маршрут — путь через кошелёк DEX не считается; пока стоит замок, не считается и обмен на бирже.
- **Котировки.** Обмен на бирже — снимок её стакана из памяти. Обмен на кошельке — снимок локальных пулов, без внешних источников цены: одна котировка на подбор (на верхний объём) и одна на окончательный расчёт, вместе с котировкой **покупки** (биржа продажи
  отвечает из памяти сразу, ждать рядом с ней нечего). У обычной сделки вопросов к DEX столько же, сколько без списка.
- **Замок до П7.5** (cash_route.rs `LOCKED`): отказ при любых деньгах плана не в валюте сети, с обменом и без, — candidates.rs, deal_cash.rs `open`, refit.rs, buy_replan.rs.
- **Запись сделки.** `Deal.cash.goes`: прямо, по маршруту `back`, возврат выключен; поля нет — запись прежней сборки. Пересчёт перед ордером дал прямой возврат — `back` стирается.
- Числа Д1–Д13 в тестах — при разных K бирж, газе монетой сети и комиссии третьей монетой; отдельный расчёт — docs/notes/scripts/multicur_770_cases.py. С таблицей 5.3 (K равны) они поэтому расходятся.
- start_reason.rs, no_price.rs и intermediate.rs не менялись: причину даёт контекст, она видна в «Кандидатах» и журнале. Минимум депозита валюты возврата неизвестен — не отказ, а оговорка в тексте плана.
- `usdt_return.mode` знает два значения, «не per_trade» и есть `separate`: маршрута нет, отказан сам отдельный перегон (reconcile.rs, П5.2). Продажа на DEX за R ≠ D (Д2, Д13а) — П4.3. Стоимость обмена докупки «вся группа − уже в группе» и минимумы на сумме
  группы — П7.1. Тесты причин, минимумов и замка — tests/multicur_route_770.rs, `single_currency_bsc_same_refusals` — tests/multicur_refusals_single_770.rs.

**П4.3. DEX: продать за R.** venues/bsc_dex: venue.rs (`quote`, `quote_fills`, `quote_breaks`, `quote_snapshot`, `trade`, `resolve_trade` — ветка `Cash::Token`), новый venue_sell_for.rs, tokens.rs (`cash_label`), tokens_convert.rs, quote/mod.rs:401, exec/trade.rs,
exec/presell.rs, exec/verify_gate.rs, exec/dry_swap.rs, exec/swap_send.rs; core: tip_budget.rs, tip_reprice.rs, channel_cost_rate.rs, remeasure.rs. Тест `tests/multicur_dex_out_770.rs`: `quote_for_r_is_not_cached_as_d`,
`minimum_is_in_r`, `foreign_sources_are_skipped_with_reason`, `sale_for_d_unchanged`. Чаевые: `k_once: row_18_tips` — tip_budget.rs:78 и channel_cost_rate.rs:72 сейчас берут только биржи с V = D; выход: `row_20_floor` (remeasure.rs:68).

**Уточнено в П4.3.**
- **Подпись валюты продажи** меняется там, где она попадает в расчёт, проверку или текст: quote/mod.rs, exec/{trade, presell, verify_gate, dry_paths, dry_swap}.rs, exec/executor/trade.rs. Проверки «валюта — нативная монета сети» (exec/market_plan.rs, trade_direct.rs, dry_build_once.rs,
  executor/trade.rs, quote/pick.rs) сверяют подпись **и** адрес: у R они дают «нет» и с прежней подписью, поэтому не тронуты.
- **Глубина, граф и газ путей — в D** (`Tokens::home`): иначе общая книга глубин и граф пересчитывались бы при каждой смене валюты котировки, и продажа за D тоже бы их ждала.
- **Сторона записи пула.** Пул «R — D» лежит в реестре монетой R (coin = R, usdt = D), как и любой пул двух промежуточных; продажа за D такой записи не встречает. При продаже за R (`Tokens::other_cash`) пул берётся в любом виде: quote/via_pools.rs `step`, `admit`
  (котировка через две пары), exec/live.rs `mid`, `share` (сборка сделки и предпроверка), exec/chain.rs `steps` (токены одиночного шага), quote/approve_bundle.rs `sold` (чем платит доля), pools/registry_frozen.rs `freeze_for` (снимок). Остальная цепочка идёт по токенам шага:
  graph_legs.rs `hop_side`, `chain`; live_hops.rs; hook_trade.rs; exec/bundle.rs; universal.rs; executor/call.rs; leg_min.rs; graph_seq.rs. Одиночный пул «монета — R», записанный стороной R, без графа котируют via_pools.rs `turned` и via.rs `single` (прямой режим — в `best`, умный — smart_ways.rs `pairs`); quote/fills.rs быстрого ответа по нему не даёт — идёт полная котировка.
- **Обмен выручки кругов** (venue_convert.rs, критик, К1) — та же ошибка в действующем коде: один пул, записанный валютой обмена, при цене около 1 подписывал обмен в обратную сторону; два пула — NoRoute при сделке; газ по такому пулу не переводился. Исправлено отдельным коммитом:
  venue_convert.rs `any_side` (продажа за R или Ctx.convert) — live.rs, approve_bundle.rs; `in_currency` берёт и пул «валюта — обёртка». Тест convert_turned_pool_770.rs. Сторону записи во вселенной выбирает pools/universe_sides.rs `of`: при заданных dex_dex.rate_step_pct, dex_dex.rate_lost_s,
  dex.graph_background и закреплённой расчётной монете она всегда встречная (кроме видов universe_pmm.rs `handles`); без них встречный — token1 по адресу, и расчётная монета бывает coin.
- **Налог D** как промежуточной — настоящий замер check/service_tax.rs (pools/market.rs запускает его при подписке); до первого замера путь через D закрыт с причиной.
- **Чаевые от прибыли** у продажи за R — как у обычной (П4.4). Бюджет ядра остаётся в D, а `Gross::Sell` несёт курс R на входе в сделку (trade_ops.rs `tips`, gateway/tip_budget.rs `sold_at`); адаптер переводит им только выход обмена (swap_send.rs, executor/trade.rs). Делить весь бюджет на K нельзя: ступени матрицы чаевых заданы в D, а `native_usdt` записывается как цена газа в затраты сделки (tip_variants/outcome.rs) — обе суммы стали бы другими.
- **Верх курса** (`rate_bound`), отпечаток сигнала и память подбора у продажи за R не действуют: они посчитаны в D.
- **Сравнение валют продажи** не ждёт ни узел, ни биржу: снимок пулов «без узла», разрешения из памяти, формы с симуляцией кошелька исключены, газ перевода не считается — он у всех один. Оно идёт рядом с окончательным расчётом основной валюты;
  второй окончательный расчёт — только если на снимке лучше другая, и берётся план с большей прибылью. Есть прямой возврат с продажей за D — другие валюты не считаются вовсе, и после снятия замка (cash_route.rs `keep`).
- **У основной валюты нет пути продажи или ранний выход подбора «ниже порога»** — подбор идёт за следующую (cash_route_sale.rs `next`, profit.rs `next_cash`): направление не закрывается. Отказали обе — в причине обе (`both`), лучший расчёт — с большей
  прибылью. Фильтр kyber.final_gate_usd (только exec.via_kyber) следующую валюту не пробует.
- **Стек** продажи за R не больше, чем за D: 972 против 1043 КиБ в сборке бота, весь путь адаптера (прогон 52763192666, tests/multicur_sell_for_770.rs); поток — 4 МиБ (src/runtime.rs).
- **Пути графа к R** пишет в память только живая котировка за R. Нет их — снимок считает по пулам монеты и промежуточных (не лучше настоящего), а перебор идёт фоном (frozen_paths.rs `find_later`); следующий снимок — уже по путям.
- **Прежние ордера и живые подписи** проверяются и у продажи за R, в том же порядке, что у продажи за D (venue_sell_for.rs `settled`). **Разбор исхода** настроек не читает: адреса и знаки — в его контексте.
- **Память разрешений**: после транзакции кошелька перечитываются только валюты возврата, не больше 32 записей, фоновым классом; разрешение продаваемой монеты — по новому спросу.
- **Выбор валюты продажи** стоит рядом с финальной котировкой (cash_route_final.rs), на каждой её попытке — на своём объёме. Пока стоит замок (П7.5) и есть прямой возврат, других валют продажи нет.
- tip_reprice.rs не менялся: он считает покупку на DEX за D, выход — на бирже, а его маршрут и K уже из контекста плана (П4.2).
- Тест `row_18_tips` проверяет tip_budget.rs `admitted` и gas_cash.rs `price` (её зовёт channel_cost_rate.rs).

**П2.4. Свой ID от ядра.**
- gateway/contract.rs: `prepare_order` (по умолчанию `NotApplicable`; CoinEx остаётся с ним — маршрута с обменом на ней нет), `order_proof()` (по умолчанию `None` → человек); gateway/errors.rs: `DuplicateOrderId`.
- У 13 бирж: order_rules.rs и trade.rs — взять `req.client_id`; errors.rs — код дубля (семь бирж из 6.6); mod.rs — `order_proof()` по таблице 6.6 со ссылкой на страницу в шапке файла.
- **Только у ордеров обмена** (есть `client_id` от ядра): kraken/order_rules.rs:103 — поле `deadline`; gate/rest.rs:119 — заголовок `x-gate-exptime`. Обычные ордера не меняются: `ordinary_order_body_unchanged` сверяет тело и заголовки с записью прежней сборки.
- Kraken, Phemex, XT — новый запрос «исполнения пары с момента отправки»; Gate, Bitget, Poloniex — второе чтение по истории ордеров. Страницы запросов исполнений открыть и вписать в 6.6; не подтверждено — `order_proof()` остаётся `None`.
- Уточнено: правило шлюза «Повторить» на `DuplicateOrderId` не действует (gateway/rules.rs); ордер со своим ID — один: подбора цены (688) и деления объёма (686) внутри адаптера нет; предел цены Bybit читает только `prepare_order`, между записью ID и отправкой запроса нет.
  `trade` с `client_id` справочник пар не перечитывает (его прочла `prepare_order`; пары в памяти нет — отказ без запроса), а если по нынешним правилам пары ушло бы другое количество, чем записано с ID, ордера не ставит (own_id.rs `unchanged`): после перезапуска
  ордер узнают по количеству (gateway/own_op.rs). Цена так не сверяется: в «чем найти» её нет, own_op.rs её не читает, а округление (покупка — вниз, продажа — вверх) не делает её хуже предела запроса. `trade_market_sell` с `client_id` — отказ (`not_market`).
- Тест `tests/multicur_order_id_770.rs`: ID в запросе равен ID в `PendingRef` у каждой из 13; `duplicate_code_means_exists`, `proof_table_matches_docs`, `swap_order_has_deadline` (Kraken, Gate), `ordinary_order_body_unchanged`, `prepare_failure_leaves_ready`, `relay_id_fits_every_exchange`,
  `ordinary_order_id_unchanged`.

**П4.4. Предпроверка и ордер.** Покупка и лимит продажи — `Px.own`. precheck.rs, precheck_balance.rs:50, precheck_withdraw.rs:72, 185 (бюджет — `own_spend_max`), precheck_sell.rs, precheck_dex_sell.rs, precheck_dex_cut.rs, precheck_hint.rs, precheck_fast.rs, buy_bound_read.rs:67, 103 (в ордер — `own_buy_worst`), executor.rs `run` (:353, 451, 567 — в `opening` сырой
предел), buy_replan.rs, refit.rs, trade_ops.rs, worst.rs, ledger `open`. Тест `tests/multicur_requests_770.rs`; `order_limit_is_own_price`, `sale_uses_its_pair_everywhere`, `withdraw_hold_is_own_currency`, `closed_r_stops_before_order`, `cap_is_checked_in_own`, `no_rate_means_no_order`, `order_limit_is_own_price` (ордер — в свою пару, строка о лимите — с её тикером); `d06_limit_is_1_0100` и `refused_price_is_own` — П7.2. Основа лимита DEX — `own_price()`: trade_ops.rs:180, worst.rs:164, precheck_sell.rs:75, executor.rs:519; граница модели и предел — `row_19_buy_bound`; `hint_of_other_pair_is_stale`.

**П6.1. Состояние и база.** cash_return_state.rs (функции 6.1), новый cash_return_state/converting.rs, cash_return_parts.rs, relay_owner.rs и withdraw_after.rs (новые виды ID, 6.8), cash_return_claim.rs, cash_accepted.rs, unsettled.rs, net_hold.rs, doubt.rs, deal_return_cost.rs, deal_closed.rs,
storage/cex_funds.rs, cex_funds_held.sql, cex_funds_watch.rs, cash_holds.rs и все файлы таблицы 6.1. Тест `tests/multicur_old_db_770.rs`, `tests/multicur_state_770.rs`: `every_state_round_trips`, `not_closed_until_swapped`, `hold_index_name_changes_with_filter`, `old_ids_answer_same`, `new_ids_belong_to_deal`;
`tests/return_state_guard_770.rs`.

**П6.2. Обмен на бирже.** Новые core/cash_swap/{mod, run, qty, send, settle, resolve, wake, visible}.rs; **ledger_now.rs:23 `tracked`** → `wake::tracked` (6.7), ledger_load.rs (память резервов при запуске), route_funds.rs (снятие тем же событием, только со списком). `outcome_resolve::poll` не используется. Тесты `tests/multicur_swap_770.rs`, `tests/multicur_swap_fail_770.rs`:
`zero_fill_tries_again_without_settings`, `poll_runs_without_venue_pause`, `order_id_saved_at_once`, `live_process_only_searches`, `proof_starts_from_latest`, `break_after_id_*` (13, по `order_proof()`), `unnamed_memory_is_human`,
`release_by_commit_wakes_y`, `no_list_no_reserve_compare`.
**Часть 3 — возврат по валютам.** cash_return_parts.rs (`money`), cash_return_split.rs (`Share`, `by_currency`), cash_return_deal.rs (`prepare`, `hold`, `start_shares`, `own_cap`), cash_return_retry.rs, manual_cash.rs: у сделки со снимком валют часть — площадка и валюта, вторая валюта площадки — с номером. Отправку не основной валюты и обмен выручки начинает П6.4. Тест `tests/multicur_return_cash_770.rs`.

**П6.3. Обмен на кошельке.** Новый core/cash_swap/wallet.rs. Адаптер не меняется. Тест `tests/multicur_swap_wallet_770.rs`: `uses_market_settings_not_circles`, `restart_by_pending_for`, `pot_and_circle_wallets_untouched`, `gas_of_swap_is_charged_to_deal`.

**П6.4. Возврат по снимку и перезапуск.** cash_return.rs (`route_asset`, `relay_try`), cash_return_deal.rs, cash_return_split.rs, cash_return_job.rs, cash_return_retry.rs, cash_return_attempt.rs (`unasked` снимается перед запросом), cash_return_pieces.rs (кусок — своя часть), cash_relay_retry.rs, cash_return_quote.rs, cash_chain.rs, cex_net.rs,
restart.rs, restart/close.rs, restart/press.rs, search.rs, trace.rs, ledger_load.rs, restart_resolve.rs. Тест: `tests/multicur_cases_770.rs` — возврат и обмен Д3, Д5–Д8, Д13 с записи «продано»; гонки 6.7; `retry_repeats_only_current_step`, `list_change_does_not_change_return`,
`restart_before_withdraw_continues`, `arrived_piece_is_swapped`.

**П7.1. Докупка и общий возврат.** coin_ride.rs, coin_group.rs, coin_group_flush.rs, coin_group_left.rs, deal_group.rs, deal_closed_group.rs, group_notice.rs, coin_counter.rs, ride_quote.rs, ride_ahead.rs. Тест `tests/multicur_group_770.rs` (и `top_up_plan_has_swap_price`, `fixed_part_once`,
`old_and_new_deal_return_by_own_nets`: сделка прежней сборки и новая в одной группе — сейчас сеть общего возврата берётся у носителя; критик П0.4, М5).

**П7.2. Продажа, перегон, частичная покупка.** sell.rs, sell_split.rs, sell_rest.rs, sell_turn_fresh.rs, sell_fresh.rs, sell_range_run.rs, sell_unsent.rs, relay.rs, relay_currency.rs, relay_value.rs, relay_reserve.rs, relay_part.rs, relay_part_target.rs, partial.rs, dust.rs. Тест
`tests/multicur_relay_770.rs`: Д10, Д11, Д12; `best_pair_on_spot`, `stale_second_book_is_ignored`, `no_extra_rest_before_sale`, `split_border_in_unit`, `foreign_pair_minimum_is_not_used`, `restart_in_local_swap`,
`split_order_price_is_own_level` (`Lot.price` — `own` того же уровня, sell_split.rs `part`), `deep_floor_is_own_price` (цена порога 751 из remeasure.rs — в валюту пары, deep_book_rule.rs `guard`), `split_fits_own_rules` (sell_split.rs:100, 169, 178: предел и минимум V против уровня D), `dust_tail_uses_own_price` (sell.rs:568), `target_minimum_is_own` (relay_value.rs:202),
`sale_cash_takes_fee_in_unit` (manual_price.rs `sale_cash`; зовут sell_split.rs:110, relay_value.rs:256, sell_turn_fresh.rs:60, manual_price.rs:266), `refused_price_is_own` (sell.rs:340, sell_range_run.rs:512, sell_fresh.rs:50), `deepest_book_after_neighbours` — 751 вместе с соседями (критик П0.2, М1).

**П7.3. Ручные кнопки.** Новый core/cash_swap/hand.rs, api/cash_swap.rs; manual_cash.rs, manual_cash_credit.rs, manual_return.rs, manual_relay.rs, manual_relay_targets.rs, manual_price.rs, manual_rows.rs, sale_preview.rs, manual_own/{sold, sold_check, human_sale, sold_back, late_ask, human_hold}.rs, balance_sell.rs,
balance_sell_check.rs, manual_feed.rs, manual_outcome.rs, types/control.rs. Тест `tests/multicur_manual_770.rs` (и `returned_by_hand_is_swapped`, `release_by_hand_wakes_y`, `check_now_wakes_ready`, `button_key_fits_64_bytes`).

**П7.4. Прочие переводы.** cash_transfer_plan.rs, cash_transfer/record.rs, cash_return.rs `separate`, gas_buy_plan.rs, manual_gas.rs, core/rollback_check.rs, api. Тест `tests/multicur_transfer_770.rs`: `separate_refuses_with_list`, `transfer_locks_by_currency`, `rollback_*`.

**П7.5. Включение второй валюты.** core/executor.rs — временный замок удалён; другого кода поведения нет. Тесты: `tests/multicur_base_bot_770.rs` (5.4) — Д3, Д6, Д8 от подписки до закрытия; `tests/multicur_cases_770.rs` — факт всех Д1–Д13 от сигнала; `registry: usdt_only_coin_reaches_order` — монета
только с парой к USDT доходит до ордера; `second_currency_does_not_trade_yet` удаляется вместе с замком. Красный тест здесь — пакет-виновник чинится, замок остаётся.

**П1.3. Экран настроек.** Признак «только биржа» у настроек (settings/venue_for.rs знает `Any` и `Dex`): список и K не показывать в карточке DEX; `venue.quote_asset` после списка — текстом, а не полем, которое всегда отказывает (критик П1.1, М6). ui: settings.svelte.js, компонент списка валют и K (поле D вне списка тоже), ExecutorDeploy.svelte.

**П8.2. Экраны, API, Telegram.** Файлы строк П8-6…П8-8, П8-15…П8-19, П3-30, П5-15 карты; Manual.svelte — ключ части. Тесты: `tests/multicur_show_770.rs` (тексты сервера), `ui/tests/multicurKeys.test.js` (`node --test`: ключ строки с валютой, ключ одной валюты прежний, подпись суммы с сервера), сборка `npm run build`. Вид
экранов проверяется глазами на этапе 8.

**П8.3. Окна, реплей, отчёты.** gateway/tap.rs:122 `Taps` и venues/*/tap.rs (приёмник второй пары не заменяет первый), replay/{raw_eval, raw_state, moments, feed_window, source}.rs, uncapped_replay.rs, report/sig_frames.rs, window_tap.rs, episode_snap.rs, uncapped_recompute_ctx.rs, exit_gap.rs, replay/{ctx, raw_bingx, raw_mexc, raw_signal, raw_filter, raw_run}.rs, report/*. Тесты `tests/multicur_replay_770.rs`: `window_has_both_books`, `two_currency_window`; `tests/multicur_report_770.rs`.

**П9. Приёмка.** Замер К17 с числом шума (10.3); в замер К16 — `direct_cash` у пары бирж: два прохода справочника сетей на расчёт (settlement_network.rs `unique`; критик П1.1, М7); старт MEXC — время до последнего снимка REST быстрого стакана (не больше 10 в секунду на IP; полный набор 1143 → 1359 пар — минимум 114 → 136 с; критик П2.1, М4); нагрузка узла и пулов (9.7); все сторожа; в `cash_base.txt` нет временных строк; поиск `pub fn` без вызовов; поиск «ещё не подключена»; сводный WIRING; прогон К18 на записях; для сервера — промпт прогона по копии базы. Кода поведения нет.

### 12.3. Сторожа (К21)
**Новые, постоянные:** `ask_door_guard_770` (обход двери, `dex_dex` вне кругов), `cash_base_guard_770` (забытая валюта), `money_sums_guard_770` (сырая цена исполнения), `return_state_guard_770` (любое чтение `UsdtReturn::` вне разрешённых файлов), `cash_tag_guard_770`, `quote_asset_reads_guard_770`, `hold_index_name_changes_with_filter`.

«Сторож 521» — хеш целого файла, «579» — хеш функции или файла. Каждая строка — отдельная запись «было / стало» в списке хешей.

| Файл | Пакет | Почему без этого нельзя |
|---|---|---|
| costs_quote.rs | П0.2, П4.1 | вызывает `quote`, `quote_fills` контракта; П4.1 — `worst` отдаёт цену пары вместо `Px::same` (О1 № 21) |
| costs_source.rs | П0.2, П4.1, П4.2 | один из входов котировок; цена возврата из маршрута, и у докупки |
| costs_types.rs, costs.rs, **costs_exit.rs** | П0.1, П0.2, П4.1, П4.2 (costs_types.rs и строка сборки плана в costs.rs), П4.4 (costs_types.rs — только новые `own_rate` и `own_order_cap`: предел ордера в валюте пары; решение судьи 30.12) | план денег и границы в валюте пары; П4.2 — поле `CashPlan.route`; худшая цена приходит парой `Px` (costs.rs:123, costs_exit.rs:131); формула не меняется |
| exec_book.rs, exec_book_fail.rs, exec_book_flight.rs | П0.2, П0.3, П4.1 | ключ стакана ордера: иначе цена чужой пары; сырой стакан рядом с приведённым |
| trade_ops.rs, worst.rs | П0.1, П0.2, П0.3 и П0.4 (trade_ops.rs, строка вызова), П4.1, П4.4 | литерал запроса; валюта ордера; `Px` из одного уровня; D в курсах (:510) |
| executor.rs | П0.2 (тип `Calc.buy_worst`), П0.4, П3.1, П3.3, П4.4, П7.5 | временный замок; «ждёт пополнения» до замка; сырой предел брони; снимок сделки |
| precheck.rs, precheck_balance.rs, precheck_withdraw.rs, precheck_sell.rs, precheck_dex_sell.rs, precheck_dex_cut.rs, precheck_hint.rs, precheck_fast.rs | П0.1–П0.3, П0.4 (precheck_withdraw.rs, чтение валюты через venue_quotes), П4.4 | валюта пары, баланс V, проверка R |
| price_band.rs, buy_bound_read.rs | П0.2, П0.3 (строка вызова), П4.1 (price_band.rs), П4.4 | вызов контракта; уровни продажи; сырая худшая цена в ордер |
| sell.rs, sell_split.rs, sell_rest.rs, sell_turn_fresh.rs, sell_fresh.rs, sell_range_run.rs, sell_unsent.rs | П0.1–П0.3, П7.2 | правила и стакан своей пары, себестоимость и граница в D |
| **sell_slip.rs** | П8.1 | факт сравнивается с планом в D: иначе 0,1 % «хуже плана» в каждой сделке |
| relay.rs, relay_currency.rs, relay_value.rs, relay_reserve.rs, relay_part.rs, relay_part_target.rs | П0.1–П0.3, П3.1 (relay.rs: цель — биржа с парой к основной валюте), П0.4 (relay_value.rs, чтение валюты через venue_quotes), П4.1 (relay_value.rs), П8.1, П7.2 | сравнение целей в D, цена обмена, цена покупки |
| **relay_owner.rs** | П6.1 | новые виды `v2` и `x{n}`: иначе газ и перевод не найдут сделку; прежние ответы не меняются |
| subscribe.rs, sub_state.rs (579) | П0.2, П3.1 (subscribe.rs `cex_pair`: пара к любой валюте биржи), П3.2 | подписка — список пар, а не монет |
| venues/bsc_dex/venue.rs: quote, quote_fills, quote_breaks, quote_snapshot, trade, trade_logs, resolve_trade (579) | П0.2, П4.3 | сигнатура; `trade_logs` — строка вызова `quote` получает пару запроса; ветка «за R» |

**Не меняются, поимённо:** costs_withdraw.rs, buy_bound.rs, gateway/buy_bound.rs, gateway/buy_bound_model.rs, executor_deploy.rs, relay_pick.rs, relay_here.rs, relay_locked.rs, stuck*.rs, sell_turn.rs, sell_turn_last.rs, sell_approve.rs, sell_entry.rs, sell_fact.rs, sell_here_ok.rs, sell_loop.rs, sell_next.rs, sell_range.rs, precheck_nets.rs, precheck_par.rs,
precheck_deposit.rs, precheck_hint_v3.rs, precheck_hint_warm.rs и остальные файлы 521; в 579 — `Tokens::usdt`, pools/market.rs, parts.rs, resubscribe*.rs, universe_link.rs, wallet/balances.rs. sell_here_ok.rs:150, 167 получает котировку уже в D — от двери; в валюту R пол выхода переводит remeasure.rs (№ 20 таблицы 4.4).
Если такой файл не соберётся после смены сигнатуры контракта — меняется только строка вызова, с записью «было / стало»; любое другое изменение — отклонение от проекта, сначала судье.
Новые файлы не начинаются с `sell`, `stuck`, `relay`, `executor`, `precheck`, `costs`, `exec_book`: иначе сторож 521 потребует внести их в список (tests/sell_band_guard_521.rs).

Для каждого файла под сторожем, кроме хеша, — тест `tests/multicur_guard_770.rs::single_currency_<файл>`: вход из записи, результат равен снимку прежней сборки (№43).

### 12.4. Функции и типы по пакетам
Собрано скриптом: имя функции или типа, внутри которого стоит строка из карты или из замечаний критика. Полный список файлов пакета — в 12.2; здесь — точные места, с которых разработчик начинает. Адаптеры бирж — в разделе 13, П2. Порядок строк — порядок работ.
| Пакет | Файл:  |
|---|---|
| П0-К | core/cash_holds.rs: `read_for`; core/cash_order_prepare.rs: `before_send`; core/cash_return_hold.rs: `saved_returns` |
| П0.1 | core/types/market.rs: `Direction`, `OrderBook`; core/types/trade.rs: `Quote`, `TradeRequest`; gateway/contract.rs: `quote`, `trade`; gateway/pending.rs: `PendingRef` |
| П0.2 | core/balance_sell_check.rs: `request`; core/card.rs: `build`; core/card_book.rs: `in_band`; core/card_max.rs: `compute`; core/channel_cost_rate.rs: `legacy_rate`; core/convert.rs: `quote_one`; core/convert_at.rs: `price_at`; core/costs.rs: `evaluate_observed`; core/costs_exit.rs: `quantities`; core/costs_quote.rs: `fetch`, `fillable`, `worst`; core/cycle_curve.rs: `breaks`; core/dust.rs: `dex_reason`; core/episode_snap.rs: `capture`; core/evaluate.rs: `evaluate`; core/exec_book.rs: `book_on`; core/exec_book_flight.rs: `rest_attempt`; core/feed_print.rs: `best`; core/frozen.rs: `side`; core/gas_buy_plan.rs: `plan`; core/gas_low.rs: `price`; core/manual_price.rs: `scenario_for`; core/manual_price/near.rs: `book`; core/native.rs: `minus_sell_gas`; core/partial.rs: `local_sell_order`; core/precheck.rs: `steps`; core/precheck_hint.rs: `alternative`; core/precheck_sell.rs: `request`; core/price_band.rs: `side`; core/prices_quotes.rs: `quotes`; core/profit.rs: `decide_from`, `final_fillable`; core/relay_part.rs: `here_in`; core/relay_part_target.rs: `depth`; core/return_depth.rs: `dex`; core/return_depth_book.rs: `after`, `quote`; core/ride_cross.rs: `apply`; core/ride_pair.rs: `allowed`; core/sale_preview.rs: `below_cost`, `rest_book`; core/sell.rs: `floor_lot`; core/sell_band.rs: `read`; core/sell_band_cmd.rs: `best`; core/sell_band_walk.rs: `best`, `walk`; core/sell_fresh.rs: `worst_now`; core/sell_split.rs: `cut`, `part`; core/side_quote.rs: `plain`; core/sieve_side.rs: `book`, `side`; core/signal_ctx.rs: `cex_still_ms`; core/signal_dex.rs: `quote`; core/size_breaks.rs: `core_breaks`; core/size_params.rs: `params`; core/size_point.rs: `fillable`, `quote`; core/sub_state.rs: `SubState`; core/subscribe.rs: `wanted`; core/tip_budget.rs: `admitted`; core/tip_reprice.rs: `reprice`; core/tip_reprice_source.rs: `quote`; core/trade_ops.rs: `sell_quote_source`, `trade_seen`; core/types/trade.rs: `Quote`, `TradeRequest`; core/uncapped.rs: `compute`; core/window_deal_run.rs: `quote`; core/worst.rs: `worst_of`, `worst_order`, `worst_price`; gateway/contract.rs: `quote`, `trade`; replay/raw_signal.rs: `quote`; replay/source.rs: `quote`; report/snap_price.rs: `price` |
| П0.3 | core/dirctx_venue.rs: `pair_rules`; core/exec_book.rs: `Key`, `book_on`; core/feed_confirm.rs: `apply`; core/feed_confirm_queue.rs: `Want`; core/feed_hold.rs: `holders`; core/feed_need.rs: `needed`; core/feed_rest_book.rs: `install`; core/feed_watch.rs: `confirm`; core/feed_watch_act.rs: `act`, `act_quiet`; core/feed_watch_conn.rs: `step`; core/feed_watch_logic.rs: `State`; core/market_apply.rs: `apply_book`; core/market_read.rs: `best`, `book`, `book_still_since`, `deepest_price`, `pair`, `quiet_until`, `set_quiet`, `spot_pair`; core/market_state.rs: `MarketState`; core/precheck_fast.rs: `recalc`; core/precheck_hint.rs: `alternative`, `stamp`; core/quote_cache.rs: `Key`; core/sigma_plan.rs: `entry`; core/tick.rs: `schedule_book`; core/ticker_index.rs: `TickerIndex`; core/vol.rs: `Key`; gateway/contract.rs: `book_confirmed`, `book_from_rest`, `book_unconfirmed`, `book_version`, `feed_health`, `feed_health_for`, `resubscribe_pair`, `sell_band`; gateway/core_out_book.rs: `book`, `invalidated`; gateway/core_out_item.rs: `Key`; gateway/events.rs: `MarketEvent`, `SpotPairState`; gateway/feed_health.rs: `Cmd` |
| П0.4 | core/cash_chain.rs: `by_coin`, `of_deal`; core/cash_return_attempt.rs: `send`; core/cash_return_job.rs: `start`; core/cash_return_pieces.rs: `run`, `start_manual`; core/cash_return_state/restart.rs: `lost`; core/cash_return_state/trace.rs: `coin`; core/cex_net.rs: `of_coin`, `quote_of`; core/coin_group_flush.rs: `flush`; core/dust.rs: `under_gas`; core/manual_price.rs: `settlement_cost`; core/net_cash.rs: `gate`, `of_venue`; core/quote_unit.rs: `of`; core/settlement_market.rs: `ticker` |
| П1.1 | api/settings_io_apply.rs: `chains`; api/settings_io_venues.rs: `venues_in`; core/rebuild_rule.rs: `REGISTRY`; gateway/network_hint.rs: `text`; settings/catalog/base.rs: `BASE`; settings/catalog/dex.rs: `DEX` |
| П2.1 | gateway/events.rs: `MarketEvent`, `SpotPairState`; gateway/symbols_quote.rs: `LoadedQuote`, `check`, `mismatch`; venues/bingx/transfers.rs: `withdraw` |
| П3.1 | core/cash_same.rs: `same_labels`; core/coin_book.rs: `InertKey`; core/executor.rs: `accepted_with_depth`; core/inner.rs: `Inner`; core/manual_relay_targets.rs: `targets_for`; core/presence.rs: `cex`; core/rebuild.rs: `rebuild`; core/rebuild_build.rs: `build`; core/rebuild_report.rs: `report_pools`; core/registry.rs: `at`, `directions`, `venues`; core/registry_build.rs: `Inputs`, `build_part`, `usdt_address`; core/registry_chains.rs: `usdt_of`, `usdt_other`; core/registry_merge.rs: `one_per_venue`, `pick`; core/registry_native.rs: `split`; core/relay.rs: `targets_for`; core/settlement_market.rs: `Market`; core/settlement_pool.rs: `pinned`; core/start_reason.rs: `side`; core/venue_ticker.rs: `asset_back`, `is_quote` |
| П3.2 | core/feed_hold.rs: `want_disabled`; core/feed_need.rs: `needed`; core/feed_rest_book.rs: `install`; core/feed_watch_logic.rs: `State`; core/quote_switch.rs: `NAME`; core/sub_state.rs: `SubState`; core/subscribe.rs: `wanted`; core/subscribe_assets.rs: `one_book` |
| П4.1 | core/convert.rs: `Rates`, `price_of`, `quote_one`, `to_usdt`; core/convert_at.rs: `plan`; core/costs.rs: `evaluate_observed`; core/costs_exit.rs: `quantities`; core/costs_source.rs: `rates`; core/costs_types.rs: `RETURN_STAGE`, `quote_fee_at_worst`; core/evaluate.rs: `evaluate`; core/evaluate_order.rs: `sample`; core/frozen.rs: `Decided`; core/manual_own/late_sale.rs: `Query`; core/prices.rs: `compare_raw`; core/prices_math.rs: `fee_usdt`, `quoted_prices`; core/profit.rs: `decide_from`, `final_standard`; core/relay_value.rs: `value_parts_s`; core/signal.rs: `update_with`; core/signal_probe.rs: `floor_of`; core/size_params.rs: `params`; core/trade_ops.rs: `sell_quote_source` |
| П3.3 | core/credit_event.rs: `on_change`, `usd`; core/delist.rs: `DelistState`; core/delist_check.rs: `check`; core/evaluate_order.rs: `Pass`, `order`; core/ledger.rs: `finish_paused`; core/prices.rs: `compare_raw`; core/route_funds.rs: `State`, `hold`, `on_balance`, `release`; core/route_funds_hold.rs: `hold`; core/route_pause.rs: `pause`; core/sell_slip.rs: `observe`; core/tick.rs: `schedule_book`; core/ticker_index.rs: `TickerIndex` |
| П8.1 | core/balance_sell_report.rs: `sold_text`; core/cash_return_quote.rs: `cost`; core/cash_sent_backfill.rs: `plan`; core/closed_late.rs: `counted`; core/credit_apply.rs: `measurable`; core/credit_recover_try.rs: `tiny`; core/credit_text.rs: `describe`; core/deal.rs: `Deal`; core/deal_gas.rs: `usd`; core/deal_return_cost.rs: `done`; core/drawdown_ledger.rs: `on_place`; core/executor.rs: `run`; core/fills.rs: `trade`, `usdt`; core/frozen.rs: `Decided`; core/gas_stats.rs: `record_inner`; core/ledger.rs: `finish_paused`; core/manual_outcome.rs: `sold`; core/manual_own/late_sale.rs: `Query`; core/manual_own/stop_late.rs: `arrived`; core/manual_own/taken_value.rs: `of`; core/manual_relay.rs: `relay_to`; core/partial.rs: `deliver_value`; core/plan_costs.rs: `rates`; core/proceeds_ledger.rs: `add`, `unit_in`; core/quote_unit.rs: `of`; core/relay.rs: `run_as`; core/reserve_check.rs: `priced`; core/route_pause.rs: `pause`; core/sell_slip.rs: `observe`; report/sig_link.rs: `size` |
| П5.1 | core/cash_holds.rs: `read_for`; core/cash_order.rs: `cash_key`, `opening`, `order`; core/cash_order_prepare.rs: `before_send`; core/cash_return_hold.rs: `held_except`, `of_deal`, `saved_returns`; core/credit_event.rs: `on_change`, `usd`; core/credit_expect.rs: `settlement_token`, `units`; core/fund_book_cmd.rs: `resume`; core/fund_book_core.rs: `close`, `withdraw_scope`; core/limits.rs: `buy_free`; core/transfer_tax.rs: `pct`, `quote_token`; core/withdraw_wait.rs: `before`; gateway/fund_book_types.rs: `Key` |
| П5.2 | core/balances_cache.rs: `wallet_balances_on`; core/balances_view.rs: `WalletView`; core/busy_budget.rs: `freed`; core/cash_sources.rs: `accepts`, `all`, `transfer_currency`; core/drawdown_fact.rs: `quote`; core/drawdown_ledger.rs: `on_place`; core/drawdown_pending.rs: `plan_return`; core/inner.rs: `Inner`; core/low_cash.rs: `free_of`; core/reconcile.rs: `once` |
| П4.2 | core/coin_group.rs: `Part`, `hold_parts`, `take_if_last`; core/costs_source.rs: `ret`; core/costs_types.rs: `RETURN_STAGE`, `quote_fee_at_worst`; core/dirctx.rs: `build_with`; core/dirctx_venue.rs: `network`, `quote_network`; core/net_cash.rs: `gate`, `of_venue`; core/net_ready.rs: `direct_cash` |
| П4.3 | core/channel_cost_rate.rs: `legacy_rate`; core/quote_cache.rs: `Key`; core/remeasure.rs: `floor`; core/tip_budget.rs: `admitted`; venues/bsc_dex/best_of/extra.rs: `usdt`; venues/bsc_dex/exec/dry_swap.rs: `fill`; venues/bsc_dex/exec/presell.rs: `run`; venues/bsc_dex/exec/swap_send.rs: `router_budget`; venues/bsc_dex/exec/trade.rs: `run`; venues/bsc_dex/exec/verify_gate.rs: `gate`; venues/bsc_dex/hashflow/routing.rs: `candidate`; venues/bsc_dex/quote/mod.rs: `priced_at`; venues/bsc_dex/tokens.rs: `usdt`; venues/kyberswap/coins.rs: `networks`; venues/kyberswap/quote.rs: `usdt` |
| П2.4 | venues/binance/errors.rs: `from_code`; venues/bitget/errors.rs: `from_code`; venues/bybit/errors.rs: `from_code`; venues/bybit/order_rules.rs: `ready`; venues/gate/rest.rs: `sign`; venues/htx/errors.rs: `from_code`; venues/htx/order_rules.rs: `ready`; venues/kraken/order_rules.rs: `ready`; venues/kucoin/errors.rs: `from_code`; venues/okx/errors.rs: `from_code`; venues/phemex/errors.rs: `from_code`; venues/poloniex/errors.rs: `from_code` |
| П4.4 | core/balance_sell_check.rs: `request`; core/buy_bound_read.rs: `order`; core/buy_replan.rs: `plan`; core/executor.rs: `run`; core/precheck.rs: `transfer_open`; core/precheck_balance.rs: `of`; core/precheck_dex_cut.rs: `unit`; core/precheck_dex_sell.rs: `once`; core/precheck_fast.rs: `recalc`; core/precheck_hint.rs: `alternative`, `stamp`; core/precheck_sell.rs: `request`; core/precheck_withdraw.rs: `check`, `fetch`, `held`, `settle`; core/refit.rs: `plan`; core/trade_ops.rs: `sell_quote_of`, `sell_quote_source`, `trade_seen` |
| П6.1 | core/cash_accepted.rs: `Accepted`, `mark`, `new_attempt`; core/cash_return_attempt.rs: `claim`; core/cash_return_claim.rs: `claim`; core/cash_return_hold.rs: `held_except`, `of_deal`; core/cash_return_parts.rs: `get`, `key`, `put`; core/cash_return_state.rs: `UsdtReturn`; core/cash_return_state/doubt.rs: `settle`, `token`; core/cash_return_state/restart/press.rs: `past`; core/cash_return_state/search.rs: `credited`; core/deal_closed.rs: `ready`; core/deal_return_cost.rs: `in_progress`; core/deal_text.rs: `return_line`; core/deposit_warm_busy.rs: `snapshot`; core/fund_book_core.rs: `on_saved`; core/group_notice.rs: `take`; core/manual_cash.rs: `usdt_record`; core/manual_outcome.rs: `return_text`; core/net_hold.rs: `way`; core/relay_owner.rs: `suffix_ok`; core/route_pause.rs: `pause`; core/sell_slip.rs: `observe`; core/unsettled.rs: `keep`; core/withdraw_after.rs: `deal_key`, `from_trade`; сверх проекта — gateway/attempt_ms.rs: `next` (8 файлов venues/*/transfers.rs; order_rules.rs у bitget, htx, coinex — только вид «w»), core/cash_return_parts.rs: `Spot`, core/relay_owner.rs: `relay_id`, `spot` — причины в 6.8 |
| П6.2 | core/cash_order.rs: `cash_key`, `opening`; core/credit_event.rs: `on_change`; core/fills.rs: `trade`, `usdt`; core/ledger_now.rs: `save_now`, `tracked`; core/manual_own/late_sale.rs: `remember`; core/outcome_resolve.rs: `trade`; core/trade_ops.rs: `trade_seen`; gateway/contract.rs: `pending_for`, `resolve_trade`; из П6.4 перенесено (судья 30.12) в объёме строк WIRING: core/cash_return_deal.rs: `own_cap`, `sell_fee`, `single`; core/cash_return_parts.rs: `amount_at`, `sold_at`, `split`; сверх проекта — gateway/contract.rs: `find_order`, gateway/order_mark.rs: `scope`, `placed`; не меняются — core/outcome_resolve.rs, core/trade_ops.rs, core/manual_own/late_sale.rs; часть 2, новые файлы core/cash_swap/{mod, run, send, resolve, settle, qty, visible, wake}.rs и core/cash_return_state/change.rs; сверх карты, согласовано судьёй 30.12 — core/cash_route.rs: `traded`, `on_pair` (поиск пары отдельно от стакана, тексты прежние), core/cash_route_cost.rs: `fee_in` (видимость), core/rebuild.rs: `run` (толчок обменам), core/cash_return_state.rs: `SwapDone`, core/cash_return_state/converting.rs: `Swap`, `human`, core/cash_return_state/doubt.rs: `maybe_sent`, core/deal_cash.rs: `DealCash.steps`, `ReturnStep`, core/deal_return_cost.rs: `step`, `fold`, `known`, core/cash_return_parts.rs: `put`, core/free_cash.rs: `released`, `zero`, `note`, core/route_funds_hold.rs: `on_zero`, core/tick.rs: `schedule_book`, core/engine.rs: `secrets_changed`, core/ledger_load.rs: `load`, core/inner.rs: `swaps`, gateway/contract.rs и okx/mod.rs: `swap_account`, gateway/order_proof.rs: `same_id`, notify/{catalog, heads, journal_off}.rs: `usdt.swap_waits`. core/exec_book.rs не меняется |
| П6.3 | gateway/contract.rs: `pending_for` |
| П6.4 | core/cash_relay_retry.rs: `send`; core/cash_return.rs: `relay_try`, `route_asset`; core/cash_return_attempt.rs: `claim`, `send`; core/cash_return_deal.rs: `own_cap`, `sell_fee`, `single`; core/cash_return_job.rs: `drop`, `start`; core/cash_return_parts.rs: `amount_at`, `sold_at`, `split`; core/cash_return_pieces.rs: `ok`, `piece_id`; core/cash_return_quote.rs: `cost`; core/cash_return_retry.rs: `fail`, `run`; core/cash_return_state/restart.rs: `part`; core/cash_return_state/restart/close.rs: `close`; core/cash_return_state/restart/press.rs: `past`; core/cash_return_state/trace.rs: `coin`; core/cex_net.rs: `quote_of`; core/deal_return_cost.rs: `done`; core/ledger_load.rs: `load`; core/restart_resolve.rs: `one`; core/settlement_market.rs: `ticker` |
| П7.1 | core/coin_counter.rs: `check`; core/coin_group.rs: `Part`, `hold_parts`, `take_if_last`; core/coin_group_flush.rs: `flush`, `return_parts`; core/coin_group_left.rs: `unsent`; core/coin_ride.rs: `Ride`, `joinable`, `same_dir`; core/deal_group.rs: `DealGroup`, `PiecesDone`; core/ride_ahead.rs: `on_sell`; core/ride_quote.rs: `sell_ahead` |
| П7.2 | core/deal.rs: `result_if` — не меняется: все слагаемые уже в D (dev-notes); core/dust.rs: `is_dust`; core/partial.rs: `choose`; core/relay.rs: `run_as`, `targets`; core/relay_currency.rs: `block`; core/relay_part.rs: `here_in`; core/relay_reserve.rs: `params_at`; core/relay_value.rs: `value_at`, `value_parts_s`; core/sell.rs: `sell_or_stuck`; core/sell_range_run.rs: `branch_lot`; core/sell_rest.rs: `cost`; core/sell_split.rs: `cut`, `part`; core/trade_ops.rs: `sell_quote_of`, `sell_quote_source` |
| П7.3 | core/balance_sell.rs: `sell`; core/balance_sell_check.rs: `state`; core/manual_cash.rs: `take`, `usdt_records`; core/manual_cash_credit.rs: `parse`; core/manual_own/human_hold.rs: `slack`; core/manual_own/human_sale.rs: `sum_at`; core/manual_own/late_ask.rs: `first`; core/manual_own/sold.rs: `sold_manually`; core/manual_own/sold_back.rs: `numbers`; core/manual_own/sold_check.rs: `check`; core/manual_price.rs: `previous_cash`, `sale_cash`; core/manual_relay.rs: `pick`, `run`; core/manual_relay_targets.rs: `targets_for`; core/manual_return.rs: `return_to_bot`; core/sale_preview.rs: `manual_sale_preview` |
| П7.4 | core/cash_return.rs: `separate`; core/cash_transfer/record.rs: `guarded`; core/cash_transfer_plan.rs: `quote`; core/gas_buy_plan.rs: `plan`; core/manual_gas.rs: `probe` |
| П7.5 | core/executor.rs: `accepted_with_depth` |
| П8.2 | api/cash_transfer.rs: `quote`; api/wallets_dex.rs: `balances`; core/balances_cache.rs: `wallet_balances_on`; core/balances_view.rs: `WalletView`; core/card.rs: `build`; core/card_links.rs: `pair`; core/card_text.rs: `quote`; core/coins_view.rs: `settle_map`; core/deal_gas.rs: `usd`; core/proceeds_ledger.rs: `unit_in`; core/quote_unit.rs: `of`; core/start_reason.rs: `of`; notify/ctl/balances.rs: `wallet`; notify/ctl/transfer.rs: `from`; notify/human.rs: `usd`; notify/menu_day.rs: `of`; notify/press_event_money.rs: `send_step` |
| П8.3 | core/episode_snap.rs: `capture`; core/uncapped_recompute_ctx.rs: `prepare`; core/window_tap.rs: `tap`; replay/ctx.rs: `prepare`; replay/raw_bingx.rs: `decode`; replay/raw_filter.rs: `coins`; replay/raw_mexc.rs: `load`; replay/raw_signal.rs: `prices`; report/cap_deals.rs: `HDR`; report/missed_cands.rs: `candidates`; report/res_deals.rs: `HDR`; report/res_total.rs: `total`; report/rows_text.rs: `part`; report/snap_cached.rs: `cex`; report/snap_cex.rs: `place`; report/snap_dex.rs: `wallets`; report/snap_transit.rs: `transit_with_price` |

Файлы, которые читают рынок, тикер или цену покупки и в карту не попали (М6): dirctx_venue.rs, return_depth.rs, return_depth_book.rs, sell_band.rs, tip_reprice_source.rs, card_max.rs, gas_low.rs, uncapped.rs — П0.2, П0.3; fund_book_restart.rs, fund_book_restart/covers.rs, fund_book_legacy_check.rs — П5.1 (тикер берут из ключа книги); credit_apply.rs, credit_recover_try.rs — П8.1; manual_rows.rs — П7.3; exit_gap.rs — П8.3 (замер продажи в валюте сделки, доля от K не зависит).

### 12.5. Сборка вместе с папкой tests/
`tests/` — 1416 файлов, отдельные программы: видят только открытое (`pub`). Пакет сдан, когда собралось всё: `cargo test --no-run --all-targets` (библиотека, `src/bin`, `*_tests.rs` внутри `src`, `tests/`), затем полный прогон. Сам я сборку не запускал; числа ниже — поиск по тексту `tests/`,
это верхняя граница: файлы, где изменяемое имя встречается.

**Правила, чтобы пакет не оставлял tests/ сломанной:**
1. новое поле открытой структуры — только в П0.1; литералы правятся один раз, скриптом;
2. для тестов есть открытые `Pair::for_test`, `OwnPx::for_test`; в `src` их запрещает сторож;
3. меняется подпись открытой функции, которую зовут тесты, — эти тесты правит **тот же пакет**;
4. функцию, которую зовут тесты, не прячем в `pub(crate)`;
5. новый вариант перечисления (`Converting`, `SwapCex`, `SwapDex`, `Exclusion::NoChannel`, `ErrorCode::DuplicateOrderId`) — тесты с полным `match` правит пакет, который его добавил.

| Пакет | Что меняется для тестов | Файлов / мест | Чем чинится |
|---|---|---|---|
| П0-К | подписи прежние | — | — |
| П0.1 | литералы 12 структур, варианты `UsdtReturn`, тип `worst_price` | 251 / 576 | скрипт: `Cash::Base`, `None`, `OwnPx::for_test(…)` |
| П0.2 | контракт: площадки-подмены (`impl Venue`) и прямые вызовы методов; чтения рынка и снимков | 13 / 13; 29 / 57; 13 / 18 | `&Pair::for_test(&coin, Cash::Base)`; новые имена чтений |
| П0.3 | события, ключи очереди и памяти, методы и ответы надзора | 40 / 106 | `Cash::Base` в событии и ключе |
| П0.4 | `of_coin`, `by_kinds`, `of_venue`, `route_asset` | 9 / 38 | подписи прежние; меняется ожидание одного теста — core_usdt_chain_cexcex_base.rs |
| П1.1 | новые ключи каталога | 5 / 16 | сторож описаний — строки новых ключей |
| П2.1–П2.3 | разбор справочников и стаканов бирж | 60 / 142 | разбор с набором валют; прежний вызов — обёртка «одна валюта» |
| П3.1 | `Inputs`, сборка присутствия | 20 / 52 | `Inputs.quote` — список из одной |
| П3.2 | подписка | 6 / 10 | список `Pair` |
| П1.2 | нового кода тесты не знают | — | — |
| П4.1 | курсы, `Prices`, подбор | 37 / 65 | параметр `unit = None` |
| П3.3 | порядок прохода, паузы | 4 / 7 | подпись `order` прежняя: прошлые спреды берёт из ядра |
| П8.1 | проводки, газ | 11 / 27 | `unit = None` |
| П5.1, П5.2 | бронь, резерв, просадка | 2 / 35; 5 / 44 | валюта в вызове |
| П4.2 | контекст, виды затрат | 16 / 29 | полный `match` по `CostKind` |
| П4.3 | DEX: ветка `Cash::Token` | — | подписи уже сменил П0.2 |
| П2.4 | правила ордера бирж | 21 / 73 | новые методы контракта — с ответом по умолчанию, подмены не трогаем |
| П4.4 | предпроверка, граница покупки | 16 / 71 | `Px` вместо числа |
| П6.1 | состояние возврата, ID | 11 / 31 | новый вариант в `match`; функции с тикером и номером |
| П6.2, П6.3 | новые модули | — | — |
| П6.4 | возврат, перезапуск | 11 / 34 | подписи прежние; новые параметры берутся из сделки |
| П7.1, П7.2 | группа; продажа и перегон | 19 / 132; 51 / 252 | подписи прежние, где возможно; иначе тем же пакетом |
| П7.3, П7.4 | кнопки, переводы | 16 / 48; 1 / 1 | номер части — необязательный в команде |
| П7.5 | снятие замка | 1 тест удаляется | — |
| П1.3, П8.2, П8.3 | экраны, отчёты, реплей | по записям | поле валюты необязательное |

**Тесты, которые читают исходники как текст** — 44 файла: новое имя функции или новый вызов роняет их без ошибки сборки. Проверить в пакете, который меняет файл: core_save_copy_guard, core_lock_reentry_guard, order_requests_1223, sell_split_owner_guard, return_depth_guard_682, settings_before_send_guard,
size_bounds_rules_644, nocex_579_t7, sell_band_guard_521, closed_always_670, core_relay_reserve_417, return_wait_guard_681. Отдельно core_lock_reentry_guard: `wake::tracked` и порядок пар по `spreads` не берут замок, который уже держит вызывающий.

### 12.6. Памятка релиза: что изменится у ботов без списка валют
| Что | BSC | Base, Ethereum | Почему |
|---|---|---|---|
| Биржа ↔ биржа: сеть денег новых сделок | без изменений | сеть монеты вместо сети по умолчанию | С7; решение судьи по Б3 |
| Возврат с третьей биржи (куплено на бирже, план — DEX, продано на другой бирже) | без изменений | сеть монеты вместо сети по умолчанию; у бота Base раньше был отказ | условие 1 критика; `Deal.cash_net` |
| Биржа ↔ биржа, а валюты бирж в сети монеты нет (монета Base, биржи в USDT) | без изменений | новое направление отказано до сделки, на экране — сеть и валюта; раньше деньги ехали по BSC. Идущие и прежние сделки доводятся по BSC. Со списком [USDT, USDC] направление торгуется через USDC (П4.2) | С7 |
| Биржа ↔ биржа: сделки, открытые до обновления | без изменений | без изменений, и после «Вернуть боту» | `Deal.cash_net` (5.1) |
| Биржа ↔ биржа: до сделки бот смотрит, что биржа продажи выводит валюту по сети монеты, а биржа покупки её принимает | без изменений | закрыто или в справочнике биржи нет — новой сделки нет, причина на экране; раньше выяснялось после покупки | С5; решение судьи по М1 |
| Комиссия возврата биржа ↔ биржа | без изменений | у Ethereum дороже: по записи BingX 21.11.2026 USDT через ERC20 — комиссия 1, минимум 5, через BEP20 — 0,15 и 3; часть сделок не пройдёт порог прибыли | С7 |
| Докупка, пока идёт старая сделка по монете Base на биржах в USDT | без изменений | новую докупку бот не начнёт (докупка — новая сделка); идущую это не задевает | С7 |
| Откат на прежнюю сборку | без изменений | она не знает `cash_net` и при сохранении сделки его сотрёт: возвраты, начатые по новой сети, закончить до отката | раздел 7 |
| Бронь KuCoin перед покупкой (П0-К) | без изменений | только на пути с бронью: бот начнёт вычитать незавершённые возвраты — у **обоих**; обычную покупку и раньше закрывал limits.rs:124 | раздел 8 |
| Пауза «ждёт пополнения», разбор старых ID, сверка, источники ручного перевода | без изменений | без изменений | 5.2, 6.8, 5.1 |
| Откат после включения списка валют | — | прежняя сборка торгует одной `venue.quote_asset`. Не менять и не очищать её до возврата на новую сборку: иначе новые сделки этой биржи встанут, пока её не вернут | критик П1.1, М5 |
| До включения списка: ключ MEXC | — | пара торгуется, только если разрешена ключу («Trading Pairs» в кабинете, `selfSymbols`): пары к USDC проверить у каждого ключа, иначе они молча закрыты, причина — только в журнале | критик П2.1, М2 |
| Откат на прежнюю сборку сменил основную валюту биржи | — | новых сделок на бирже нет; возврат выручки, полученной в валюте отметки, стоит («ждёт повтора», причина на экране сделки), «Перегнать» отвечает той же причиной; вернули venue.quote_asset — всё идёт само | критик П2.1, М5 |
| Сборка между П3.2 и П7.5 со списком валют | живому боту не давать | живому боту не давать | до П4.1 цены второй пары — без K: сигналы, карточки, эпизоды и журнал по ней ложные (сделок нет — замок); критик П3.1, М5 |
| Phemex: монета без места в каналах | причина на экране «стакан не подписан: нет места в каналах» вместо «стакан не пришёл»; направления те же | то же | решение судьи 29.12 |
| Откат на прежнюю сборку: возвраты в пути | — | прежняя сборка подписи валюты части не знает и при сохранении сделки её сотрёт; новая тогда берёт валюту из истории `venue.quote_asset`, а если за время сделки она менялась — «не вернулись», решает человек. Возвраты закончить до отката | критик П2.2, О1 |
| Откат на прежнюю сборку: сделки, ждущие K | — | прежняя сборка их выручку в резерве не держит и отдаст другой покупке: перед откатом таких сделок быть не должно (карточка «Выручка записана, ждём K») — дождаться K или закрыть | критик П5.1, М6 |
| До включения списка (сверить чтением на живых ботах) | — | у каких включённых бирж известен адрес валюты сети: HTX отдаёт его только при `venue.contract_field`, CoinEx — при `venue.ethereum_contract_chain`; записей с адресом нет у Binance, OKX, Bybit, Bitget, HTX, Kraken, Phemex, CoinEx. Нет адреса — направления биржа ↔ биржа через эту биржу отказаны до сделки | критик П1.1, п. 1; судья |
| Всё остальное | без изменений | без изменений | К18, `multicur_guard_770` |

## 13. WIRING: 185 мест карты

Номера — из research.md. Все 379 ссылок карты открыты скриптом: файлы и строки существуют, содержимое строки совпадает с описанием. Тест указан как «файл: имя»; файл — `tests/multicur_<файл>_770.rs`,
кроме названных полностью. «**Не меняется**» — с причиной; таких строк 24, тест у них проверяет, что поведение верно и без правки. Места, которых в карте не было, — в 4.2, 4.3, 2.7, 6.1, 9.6 и 12.4. При сдаче пакета
разработчик добавляет к строке `файл:строка` новой версии и вызов из работы — форма из раздела 5 ROADMAP.md.

### П1
| № | Место | Что делаем | Пакет | Тест |
|---|---|---|---|---|
| П1-1 | `settings/catalog/base.rs:138` | список `venue.quote_list`; старый ключ — основная валюта | П1.1 | settings: no_list_is_single_currency |
| П1-2 | `settings/catalog/dex.rs:446` | только подсказка; смысл D прежний | П1.1 | settings_cases_guard |
| П1-3 | `settings/catalog/dex.rs:535`, `settings/settlement_pin.rs:18` | **не меняется**: адрес второй валюты берём из справочника сетей бирж (П3-15); у D ключ прежний | — | registry: address_of_second_currency |
| П1-4 | `core/net_cash_migrate.rs:41` | **не меняется**: перенос списка — правилом чтения, без записи в базу | П1.1 | settings: no_list_is_single_currency |
| П1-5 | `core/rebuild_rule.rs:18` | в список пересборки — `venue.quote_list`; K пересборки не требует | П1.1 | registry: list_change_rebuilds |
| П1-6 | `core/quote_switch.rs:26` | со списком сброса подписки нет; без списка — прежний сброс | П3.2 | subscribe: add_currency_keeps_books |
| П1-7 | `gateway/network_hint.rs:48` | подсказка сети — по каждой валюте | П1.1 | settings: network_hint_per_currency |
| П1-8 | `venues/bsc_dex/pools/graph_owner.rs:59`, `venues/bsc_dex/resubscribe.rs:215`, `venues/bsc_dex/resubscribe_rule.rs:11` | **не меняется**: ключ DEX одиночный, `venue.quote_list` у DEX не заводится | — | circles: dex_ignores_quote_list |
| П1-9 | `core/settlement_market.rs:34`, `core/cex_net.rs:113` | обёртки над settings/venue_quotes.rs; отказ «разные валюты» — только без списка; сеть биржа ↔ биржа — сеть монеты (Б3) | П0.4, П6.4 | quote_asset_reads_guard; net: legacy_base_uses_coin_net, old_deal_keeps_old_net; money |
| П1-10 | `core/frozen.rs:34`, `core/manual_own/late_sale.rs:28` | `Deal.cash`; в `Decided` — K и маршрут | П8.1, П4.1 | cases: setting_change_keeps_snapshot |
| П1-11 | `ui:lib/settings.svelte.js:114`, `ui:components/ExecutorDeploy.svelte:32` | функция списка; одиночная остаётся для DEX | П1.3 | ui: multicurKeys.test.js |
| П1-12 | `api/settings_io_venues.rs:28`, `api/settings_io_apply.rs:44` | таблица импорта 3.4 | П1.1 | settings: import_old_file, import_both_list_wins |
| П1-13 | `docs:SETTINGS_CASES.md:7436`, `docs:SETTINGS_CASES.md:8829` | описания пяти ключей, правка двух старых | П1.1 | settings_cases_guard |

### П2
| № | Место | Что делаем | Пакет | Тест |
|---|---|---|---|---|
| П2-1 | `gateway/symbols_quote.rs:26`, `gateway/symbols_quote.rs:58`, `gateway/symbols_quote.rs:72` | набор загруженных валют; его даёт ядро: список, D, USDT, незавершённые сделки | П2.1 | adapters: loaded_set_accepts_each, dropped_currency_keeps_swap_pair |
| П2-2 | `gateway/contract.rs:353`, `gateway/contract.rs:450`, `core/types/trade.rs:63`, `core/types/trade.rs:32` | `Pair` в котировке через дверь ask.rs, `cash` в запросе | П0.1, П0.2 | ask_door_guard; keys |
| П2-3 | `gateway/contract.rs:907`, `gateway/contract.rs:670` | `resolve_trade` с сохранённым `PendingRef` | П6.2 | swap: restart_after_send_adopts_result |
| П2-4 | `gateway/pending.rs:28` | поле `cash` | П0.1 | json: old_pending_reads |
| П2-5 | `gateway/own_op.rs:57` | **не меняется**: сверка по символу уже различает пару; зовём для обмена | П6.2 | swap: foreign_order_is_refused |
| П2 Binance | symbols.rs:127, book.rs:63, ctx.rs:133, account_update.rs:90, delist.rs:37, order_rules.rs:127; ещё mod.rs:135, settle.rs:38 | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.2 | adapters: binance_two_pairs; order_id: binance; swap: break_after_id_binance |
| П2 BingX | symbols.rs:87, book.rs:61, ctx.rs:118, account_update.rs:108, delist.rs:31, order_rules.rs:96; ещё symbols_qty.rs:112, transfers.rs:94 | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.1 | adapters: bingx_two_pairs; order_id: bingx; swap: break_after_id_bingx |
| П2 Bitget | symbols.rs:112, book.rs:70, records.rs:79, delist.rs:35, order_rules.rs:86; ещё symbols_parse.rs:98 (минимум не-USDT) | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.2 | adapters: bitget_two_pairs; order_id: bitget; swap: break_after_id_bitget |
| П2 Bybit | symbols.rs:86, book.rs:61, ctx.rs:144, user_stream.rs:1, delist.rs:35, order_rules.rs:83 | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.2 | adapters: bybit_two_pairs; order_id: bybit; swap: break_after_id_bybit |
| П2 CoinEx | symbols.rs:83, book.rs:64, delist.rs:29, order_rules.rs:91 | биржа закрыта, из 770 исключена: только правки сигнатур, без которых не соберётся | П0.1–П0.3 | сборка |
| П2 Gate | symbols.rs:102, book.rs:67, ctx.rs:123, account_update.rs:100, delist.rs:29, order_rules.rs:93 | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.2 | adapters: gate_two_pairs; order_id: gate; swap: break_after_id_gate |
| П2 HTX | symbols.rs:112, book.rs:70, account_update.rs:58, delist.rs:33, order_rules.rs:103 | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.3 | adapters: htx_two_pairs; order_id: htx; swap: break_after_id_htx |
| П2 Kraken | symbols.rs:82, book.rs:71, trade.rs:42, balance_event.rs:65; resolve.rs:36 — образец | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.3 | adapters: kraken_two_pairs; order_id: kraken; swap: break_after_id_kraken |
| П2 KuCoin | symbols.rs:83, book.rs:66, account_update.rs:46, delist.rs:36, order_rules.rs:100; ещё withdraw_quota.rs:39 | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.1 | adapters: kucoin_two_pairs; order_id: kucoin; swap: break_after_id_kucoin |
| П2 MEXC | symbols.rs:114, book.rs:63, ctx.rs:118, account_update.rs:97, delist.rs:40, order_rules.rs:120; ещё settle_order.rs:53, ws_sess.rs — поиск пары по символу | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.1 | adapters: mexc_two_pairs; order_id: mexc; swap: break_after_id_mexc |
| П2 OKX | symbols.rs:77, book.rs:74, deposit_event.rs:52, delist.rs:36, symbols_parse.rs:65; ещё market.rs:40, market.rs:70 | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.2 | adapters: okx_two_pairs; order_id: okx; swap: break_after_id_okx |
| П2 Phemex | symbols.rs:90, book.rs:72, wallet_update.rs:80, delist.rs:36, order_rules.rs:102; ещё fees.rs:128, networks_crawl.rs:89 | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.3 | adapters: phemex_two_pairs; order_id: phemex; swap: break_after_id_phemex |
| П2 Poloniex | symbols.rs:103, book.rs:63, account_update.rs:111, order_rules.rs:107; ещё order_rules.rs:115 («> 1 USDT»); пара обратная — `USDT_USDC` | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.3 | adapters: poloniex_two_pairs; order_id: poloniex; swap: break_after_id_poloniex |
| П2 XT | symbols.rs:114, book.rs:62, order_rules.rs:131; ещё symbols.rs:217 (ставка по тикеру) | карты по (тикер, `Cash`), фильтр по списку, комиссия в валюте пары, делистинг по списку | П2.3 | adapters: xt_two_pairs; order_id: xt; swap: break_after_id_xt |

### П3
| № | Место | Что делаем | Пакет | Тест |
|---|---|---|---|---|
| П3-1 | `core/types/market.rs:97` | `buy_cash`, `sell_cash` | П0.1 | cash_tests: old_direction_equals_base_and_hashes_same |
| П3-2 | `gateway/core_out_book.rs:117`, `gateway/core_out_book.rs:158`, `gateway/core_out_item.rs:26` | `Cash` в ключе | П0.3 | keys: kept_frame_of_other_pair_survives |
| П3-3 | `core/market_apply.rs:16`, `core/market_state.rs:38`, `core/market_state.rs:41` | `Cash` в ключе | П0.3 | keys: two_books_do_not_overwrite |
| П3-4 | `core/market_state.rs:65`, `core/market_state.rs:69` | `Cash` в ключе | П0.3 | keys: rules_are_per_pair |
| П3-5 | `core/market_state.rs:74`, `core/market_read.rs:131`, `core/market_read.rs:137` | `Cash` в ключе | П0.3 | keys: quiet_pair_is_per_currency |
| П3-6 | `core/market_read.rs:53`, `core/market_read.rs:59`, `core/market_read.rs:69`, `core/market_read.rs:79`, `core/market_read.rs:96`, `core/market_read.rs:107` | параметр `&Cash` у всех чтений | П0.3 | сборка; keys |
| П3-7 | `gateway/events.rs:58`, `gateway/events.rs:82`, `gateway/events.rs:120` | валюта в событиях; один список на все валюты | П0.3, П2.1 | keys: pairs_event_replaces_all_currencies_at_once |
| П3-8 | `core/types/market.rs:114` | поле `cash` | П0.1 | json |
| П3-9 | `core/registry_build.rs:31`, `core/registry_build.rs:53` | `Inputs.quote` — набор; адреса по (сеть, тикер) | П3.1 | registry: address_of_second_currency |
| П3-10 | `core/registry_build.rs:130` | исключаем весь список и D | П3.1 | registry: list_currency_is_not_a_coin |
| П3-11 | `core/registry_merge.rs:19` | сеть монеты одна, пары — в `Presence.more`; конфликт тикеров прежний | П3.1 | registry: two_pairs_are_not_conflict |
| П3-12 | `core/presence.rs:40`, `core/presence.rs:53` | открытость по каждой паре; причина основной — в `base_off` | П3.1 | registry: usdc_open_usdt_closed, usdt_only_coin_has_direction |
| П3-13 | `core/registry.rs:124` | направление на каждую пару | П3.1 | registry: two_directions_per_pair, cex_cex_is_product |
| П3-14 | `core/coin_book.rs:69`, `core/rebuild.rs:81`, `core/rebuild_build.rs:33` | набор валют в отпечатке | П3.1 | registry: list_change_rebuilds |
| П3-15 | `core/registry_chains.rs:110`, `core/registry_chains.rs:130`, `core/inner.rs:61` | новая карта `cash_addr`; `usdt_of` — прежний, для D | П3.1 | registry: address_of_second_currency |
| П3-16 | `core/subscribe.rs:29`, `core/sub_state.rs:34` | список `Pair`; порядок 9.1 | П0.2, П3.2 | subscribe: order_is_swap_deals_base_rest |
| П3-17 | `core/subscribe_assets.rs:124` | повтор — только при той же валюте | П3.2 | subscribe: two_pairs_of_one_coin |
| П3-18 | `core/ticker_index.rs:26`, `core/tick.rs:35` | кадр → монета и пара; считаем направления этой пары | П0.3, П3.3 | directions: tick_recounts_only_its_pair, two_pairs_one_dex_quote |
| П3-19 | `core/dirctx.rs:191`, `core/dirctx.rs:204` | со списком — выбор R вместо отказа, раньше поиска сети вывода | П4.2 | cases: d06_context_and_sieve_apply, single_currency_bsc_same_refusals |
| П3-20 | `core/dirctx.rs:209`, `core/dirctx.rs:236` | проверка по R; `cx.usdt` — D; `cx.usdt_b` — вывод R в D | П4.2 | cases: d13a, d13b, d06_context_and_sieve_apply |
| П3-21 | `core/net_ready.rs:64` | сеть по умолчанию проверяем только при списке | П4.2 | cases: single_currency_bsc_same_refusals |
| П3-22 | `core/net_cash.rs:72`, `core/net_cash.rs:91` | сеть и D: направление — по сети монеты, сделка — по `Deal.cash_net`; `gate` отдаёт D; сверка валюты — только без списка | П0.4, П4.2 | net: legacy_base_uses_coin_net, old_deal_keeps_old_net; core_net_cash_530; cases: d08_legacy_base_net |
| П3-23 | `core/cash_same.rs:22`, `core/settlement_market.rs:26`, `core/settlement_pool.rs:13` | `quotes::is_money`; сверка адреса D прежняя | П3.1 | registry: money_is_any_list_currency |
| П3-24 | `core/venue_ticker.rs:91`, `core/venue_ticker.rs:136` | `asset_back`, `is_quote` — все деньги биржи | П3.1 | events: own_return_of_second_currency_is_silent |
| П3-25 | `core/vol.rs:46`, `core/sigma_plan.rs:65` | `Cash` в ключе ряда | П0.3 | keys: sigma_of_two_flat_prices_is_zero |
| П3-26 | `core/evaluate.rs:65`, `core/prices.rs:112` | опорная цена — `ask::unit_best`, в D; у пар одной биржи одна | П4.1 | k_once: row_03_reference; directions: two_pairs_one_dex_quote |
| П3-27 | `core/feed_need.rs:28`, `core/feed_watch_logic.rs:108`, `core/feed_rest_book.rs:44` | `Pair` в ключе надзора; файлы feed_watch*.rs, feed_confirm*.rs (9.6) | П0.3, П3.2 | feed: по одному на метод; subscribe: silent_pair_does_not_touch_other |
| П3-28 | `core/delist_check.rs:48`, `core/delist.rs:39` | снятие пары — своя пара; вывод монеты — обе | П3.3 | directions: delisted_pair_leaves_other |
| П3-29 | `core/feed_hold.rs:43` | пара из сделки | П3.2 | subscribe: removed_currency_held_by_deal |
| П3-30 | `core/coins_view.rs:88` | карта валют биржи | П8.2 | show: coins_list_pairs |
| П3-31 | `core/signal.rs:99`, `core/inner.rs:81`, `core/signal_ripen.rs:27`, `core/size_bound_rec.rs:29`, `core/ticker_unit.rs:36`, `core/ride_cross_log.rs:26` | **файлы не меняются**: ключ расходится сам | П0.1 | directions: maps_do_not_collide |

### П4
| № | Место | Что делаем | Пакет | Тест |
|---|---|---|---|---|
| П4-1 | `core/convert.rs:62`, `core/convert.rs:77` | цена приведена до `Rates`; в `quote` остаётся D; `unit` — параметр | П4.1 | k_once: row_09_third_coin |
| П4-2 | `core/convert.rs:109`, `core/convert_at.rs:30` | цена биржи-источника × её отношение | П4.1 | k_once: row_09_third_coin |
| П4-3 | `core/costs.rs:128` | формула прежняя; худшая цена — `Px`: `unit` в план, `own` в `CashPlan.own` | П0.2, П4.1 | k_once: row_01, row_05, d03_budget_is_1001_unit |
| П4-4 | `core/costs_exit.rs:171` | **не меняется**: котировка уже в D — перевела дверь ask.rs | П4.1 | k_once: row_01_quote |
| П4-5 | `core/costs_types.rs:23`, `core/costs_types.rs:105` | виды `SwapCex`, `SwapDex`; ключ этапа прежний | П4.1, П4.2 | cases: план по статьям |
| П4-6 | `core/costs_withdraw.rs:90` | **не меняется**: при маршруте с R цену даёт cash_route_cost.rs, эта ветка — без списка | П4.2 | cases: d03, d06 |
| П4-7 | `core/costs_source.rs:196` | `ret`: есть `cx.cash` — цена маршрута | П4.2 | cases |
| П4-8 | `core/prices.rs:112`, `core/prices_math.rs:28`, `core/prices_math.rs:64` | предел в D; опорная цена и комиссия приведены | П4.1 | k_once: row_02, row_03 |
| П4-9 | `core/signal.rs:155` | формула не меняется; в ряд σ пишется своя цена | П4.1 | k_once: row_02_signal, k_change_keeps_sigma |
| П4-10 | `core/profit.rs:136`, `core/profit.rs:145`, `core/profit.rs:352` | лучшая цена × отношение; ветка бюджета — по D | П4.1 | k_once: row_04_best |
| П4-11 | `core/sieve.rs:103`, `core/size_market.rs:63`, `core/size_loss_judge.rs:36` | **не меняется**: валюты сторон равны после приведения | П4.1 | sieve_works_for_two_currencies, loss_proof_works_for_two_currencies |
| П4-12 | `core/bound_in.rs:87`, `core/bound_in_parts.rs:42`, `core/bound_in_parts.rs:120` | **не меняется**: стакан даёт дверь (sieve_side.rs, frozen.rs); цена возврата — из маршрута | П4.1, П4.2 | k_once: row_07_snapshot, sieve_sees_unit, size_point_sees_unit |
| П4-13 | `core/size_params.rs:69`, `core/signal_probe.rs:107` | своя пара; уровни B приведены | П4.1 | k_once: row_08_regions |
| П4-14 | `core/plan_costs.rs:135`, `core/reserve_check.rs:127` | единица — D, K в подписи | П8.1 | ledger: plan_check_in_unit |
| П4-15 | `core/precheck.rs:51` | R ещё раз по памяти | П4.4 | requests: closed_r_stops_before_order |
| П4-16 | `core/precheck_withdraw.rs:45`, `core/precheck_withdraw.rs:125`, `core/precheck_withdraw.rs:203` | удержание и бюджет — в V покупки, запрос прежний | П4.4 | requests: withdraw_hold_is_own_currency, two_currencies_same_calls |
| П4-17 | `core/precheck_sell.rs:60`, `core/precheck_dex_sell.rs:160`, `core/precheck_dex_cut.rs:86` | сравнение в R, прибыль в D | П4.4 | dex_out: minimum_is_in_r |
| П4-18 | `core/precheck_hint.rs:78`, `core/precheck_hint.rs:216`, `core/precheck_fast.rs:147` | валюта в отметке | П0.3, П4.4 | keys: hint_of_other_pair_is_stale |
| П4-19 | `core/tip_budget.rs:65`, `core/channel_cost_rate.rs:53`, `venues/bsc_dex/exec/swap_send.rs:253` | книги всех валют × отношение; swap_send.rs:253 сверяет D, как раньше | П4.3 | k_once: row_18_tips |
| П4-20 | `core/buy_bound_read.rs:58`, `core/buy_bound.rs:56` | уровни продажи × отношение; в ордер — сырая худшая цена; buy_bound.rs не меняется | П4.4 | k_once: row_19_buy_bound; requests: order_limit_is_own_price |
| П4-21 | `core/remeasure.rs:65` | в `floor_in` подаётся курс R | П4.3 | k_once: row_20_floor |
| П4-22 | `core/uncapped_recompute_ctx.rs:119`, `replay/ctx.rs:53` | валюты и K — из записи | П8.3 | replay: two_currency_window |
| П4-23 | `core/quote_cache.rs:26` | `Cash` в ключе | П0.3, П4.3 | dex_out: quote_for_r_is_not_cached_as_d |
| П4-24 | `venues/bsc_dex/tokens.rs:78`, `venues/bsc_dex/quote/mod.rs:365`, `venues/bsc_dex/quote/mod.rs:401` | якорь R; `Tokens::usdt` не меняется; подпись — `cash_label` | П4.3 | dex_out: minimum_is_in_r |
| П4-25 | `venues/bsc_dex/pools/market.rs:110` | **не меняется**: нет V в промежуточных — причина на экране | П4.2 | cases: missing_intermediate_is_explained |

### П5
| № | Место | Что делаем | Пакет | Тест |
|---|---|---|---|---|
| П5-1 | `core/limits.rs:107`, `core/limits.rs:120` | баланс V покупки | П5.1 | money: usdt_balance_does_not_buy_in_usdc |
| П5-2 | `core/limits.rs:33`, `core/ledger.rs:49` | **не меняется**: вложено и выручка уже в D | П8.1 | ledger: exposure_in_unit |
| П5-3 | `core/limits_parts.rs:60` | **не меняется**: пределы и занятое в D | П8.1 | ledger: exposure_in_unit |
| П5-4 | `core/cash_return_hold.rs:65`, `core/cash_return_hold.rs:167` | резерв по (место, валюта); у обмена — обе валюты | П5.1, П6.1 | money: hold_is_per_currency; swap: purchase_cannot_take_swapped_money, purchase_cannot_spend_waiting_r |
| П5-5 | `core/cash_return_hold.rs:149`, `core/cash_holds.rs:78` | валюта самой части | П0-К, П5.1 | money: kucoin_bucket_by_part_currency |
| П5-6 | `core/fund_book_core.rs:29` | резерв по тикеру вывода | П5.1 | money: withdraw_of_r_keeps_foreign_r |
| П5-7 | `gateway/fund_book_types.rs:14` | ключ **не меняется**: тикер в нём уже есть; `close` (fund_book_core.rs:97) получает тикер | П5.1 | money: fund_book_two_tickers |
| П5-8 | `core/cash_order.rs:36`, `core/cash_order.rs:151` | обмен идёт мимо брони, деньги держит состояние; ключ брони прежний; `opening` — валюта покупки | П5.1, П6.2 | money: swap_is_not_a_claim, kucoin_buy_in_second_currency |
| П5-9 | `core/cash_order.rs:229`, `core/cash_order.rs:239` | валюта — из запроса ордера, одним пакетом в пяти местах: cash_order.rs:41, 187, 195, 229, 239; предел — цена пары | П5.1 | money: kucoin_buy_in_second_currency, kucoin_cap_is_own_price |
| П5-10 | `core/cash_order_prepare.rs:50` | валюта — из запроса | П0-К, П5.1 | cash_order_tests: legacy_db_other_net_counts_pending_return |
| П5-11 | `storage/cex_funds.rs:23` | **не меняется**: валюта уже в корзине | — | money: kucoin_buy_in_second_currency |
| П5-12 | `core/route_funds.rs:42`, `core/route_funds.rs:130` | со списком — ключ (площадка, валюта), снимает и уменьшение резерва; без списка — прежний код | П3.3 | directions: empty_currency_waits_before_coin_lock, single_currency_hold_unchanged |
| П5-13 | `core/credit_event.rs:49`, `core/credit_event.rs:440` | все деньги биржи; будит свою валюту | П3.3, П5.1 | directions: other_currency_credit_does_not_wake |
| П5-14 | `core/low_cash.rs:30`, `core/reconcile.rs:175`, `core/inner.rs:196` | по каждой валюте | П5.2 | drawdown: second_currency_low_is_told |
| П5-15 | `core/balances_cache.rs:180`, `core/balances_view.rs:47` | список сумм; старое поле остаётся | П5.2, П8.2 | show: wallet_lists_currencies |
| П5-16 | `core/cash_sources.rs:45`, `core/cash_sources.rs:119` | источники по валютам — только при списке; без него прежний код | П5.2 | transfer: sources_per_currency; net: single_currency_sources_unchanged |
| П5-17 | `core/drawdown_fact.rs:101`, `core/drawdown_ledger.rs:53` | сумма валют через K; обмен — «своё в пути» | П5.2 | drawdown: sum_of_currencies, swap_gap_is_not_a_loss |
| П5-18 | `core/to_trading.rs:51`, `core/precheck_balance.rs:95` | **не меняется**: тикер подаёт вызывающий | П5.1 | money: usdt_balance_does_not_buy_in_usdc |
| П5-19 | `core/busy_budget.rs:54`, `core/drawdown_pending.rs:86` | **формула прежняя**: сделка уже в D; `plan_return` видит новые статьи | П5.2 | drawdown: pending_plan_includes_swap |

### П6
| № | Место | Что делаем | Пакет | Тест |
|---|---|---|---|---|
| П6-1 | `core/cash_return.rs:47`, `core/cash_return.rs:60`, `core/cash_return.rs:77` | R, адрес и сеть — из `Deal.cash`; без снимка — прежнее чтение | П6.4 | cases: list_change_does_not_change_return |
| П6-2 | `core/cash_return.rs:130` | зачислено → `Converting` или `Done` одной записью; кусок — своя часть | П6.4 | swap: restart_between_credit_and_swap, arrived_piece_is_swapped |
| П6-3 | `core/cash_return_state.rs:38` | вариант `Converting`, поля `cur`, `no`, `unasked`; чтение — только функциями 6.1 | П6.1 | state: every_state_round_trips, not_closed_until_swapped; return_state_guard |
| П6-4 | `core/cash_return_parts.rs:57`, `core/cash_return_parts.rs:66`, `core/cash_return_parts.rs:95` | ключ (площадка, номер части) | П6.1 | swap: two_currencies_two_parts |
| П6-5 | `core/cash_return_parts.rs:111`, `core/cash_return_parts.rs:122`, `core/cash_return_parts.rs:151` | по `request.cash` исполнения | П6.4 | cases: d12 |
| П6-6 | `core/cash_return_deal.rs:154`, `core/cash_return_deal.rs:164`, `core/cash_return_deal.rs:239` | комиссия — в валюте исполнения, не настройки | П6.4 | ledger: setting_change_between_sale_and_close |
| П6-7 | `core/cash_return_deal.rs:266` | потолок — сумма из записи части, в её валюте | П6.4 | swap: two_swaps_do_not_share_money |
| П6-8 | `core/cash_return_job.rs:77`, `core/cash_return_job.rs:146` | обрыв задачи в обмене → продолжение по записи | П6.4 | swap_fail: task_abort_resumes |
| П6-9 | `core/cash_return_retry.rs:71`, `core/cash_return_retry.rs:172` | повторяется только текущий шаг | П6.4 | cases: retry_repeats_only_current_step |
| П6-10 | `core/cash_return_attempt.rs:44`, `core/cash_return_attempt.rs:149` | ждём и выводим R | П6.4 | cases: d06 |
| П6-11 | `core/cash_return_pieces.rs:42`, `core/cash_relay_retry.rs:31` | пределы вывода R | П6.4 | cases: big_return_in_pieces_of_r |
| П6-12 | `core/cash_return_quote.rs:22`, `core/deal_return_cost.rs:49` | затраты: вывод в R и обмен — в D, поле `Done.cost` | П8.1, П6.4 | cases: факт по статьям |
| П6-13 | `core/cash_return_state/trace.rs:35` | валюта — из записи части; сеть — `Deal.cash_net`, нет поля — прежнее правило | П0.4, П6.4 | net: old_deal_keeps_old_net; cases: list_change_does_not_change_return |
| П6-14 | `core/cash_return_state/doubt.rs:88`, `core/cash_return_state/doubt.rs:103` | ключ с номером части | П6.1 | swap_fail: doubt_is_per_currency |
| П6-15 | `core/cash_return_state/restart/close.rs:23`, `core/cash_return_state/restart/press.rs:26` | найдено зачисление → обмен, если он в плане | П6.4 | swap: restart_between_credit_and_swap |
| П6-16 | `core/cash_accepted.rs:35`, `core/cash_return_state/search.rs:141` | `cur` и `no` в записи; снимается по номеру | П6.1 | state: every_state_round_trips; swap: two_parts_two_relays |
| П6-17 | `core/withdraw_after.rs:39`, `core/cash_sent_backfill.rs:93` | withdraw_after.rs: новые виды `v2`, `x{n}` после прежнего ответа; cash_sent_backfill.rs не меняется | П6.1 | state: old_ids_answer_same, new_ids_belong_to_deal |
| П6-18 | `core/credit_expect.rs:32`, `core/credit_expect.rs:65` | `quotes::is_money` | П5.1 | events: credit_of_r_is_expected |
| П6-19 | `core/transfer_tax.rs:93`, `core/transfer_tax.rs:112` | `quotes::is_money` | П5.1 | events: r_has_no_transfer_tax |
| П6-20 | `core/withdraw_wait.rs:59` | все деньги биржи | П5.1 | events: r_is_cash_in_withdraw_wait |
| П6-21 | `venues/bingx/transfers.rs:94` | деньги = любая валюта списка | П2.1 | adapters: bingx_return_does_not_jump_queue |
| П6-22 | `core/fills.rs:126`, `core/fills.rs:28` | покупка и продажа монеты — перевод в D; обмен учитывается своей проводкой cash_swap/settle.rs | П8.1, П6.2 | ledger: different_currencies_do_not_cancel |
| П6-23 | `core/trade_ops.rs:226`, `core/outcome_resolve.rs:70`, `core/manual_own/late_sale.rs:55` | ID в базе до отправки; обычные ордера — как сейчас | П6.2 | swap: break_after_id_<биржа>, live_process_only_searches |
| П6-24 | `gateway/contract.rs:907` | биржа — свой опрос cash_swap/resolve.rs по записи; DEX — `pending_for` | П6.2, П6.3 | swap: poll_runs_without_venue_pause; swap_wallet: restart_by_pending_for |
| П6-25 | `core/restart_convert.rs:25`, `core/proceeds_deal.rs:33`, `core/proceeds_settle.rs:34` | **не меняется**: взят как образец | — | swap_wallet: pot_and_circle_wallets_untouched |
| П6-26 | `venues/bsc_dex/venue_convert.rs:38`, `venues/bsc_dex/cycle_parts.rs:46` | **не меняется**: обмен 770 его не зовёт | — | swap_wallet: uses_market_settings_not_circles |
| П6-27 | `venues/bsc_dex/exec/trade.rs:217`, `venues/bsc_dex/exec/trade.rs:229`, `venues/bsc_dex/exec/presell.rs:131`, `venues/bsc_dex/exec/verify_gate.rs:66`, `venues/bsc_dex/exec/dry_swap.rs:78` | `cash_label` вместе с адресом | П4.3 | dex_out: minimum_is_in_r |
| П6-28 | `venues/bsc_dex/best_of/extra.rs:21`, `venues/bsc_dex/hashflow/routing.rs:408`, `venues/kyberswap/quote.rs:40`, `venues/kyberswap/coins.rs:21` | при R ≠ D источники исключены из выбора, причина в `pick` | П4.3 | dex_out: foreign_sources_are_skipped_with_reason |

### П7
| № | Место | Что делаем | Пакет | Тест |
|---|---|---|---|---|
| П7-1 | `core/coin_ride.rs:49`, `core/coin_ride.rs:138`, `core/coin_ride.rs:148` | валюты и R в `Ride` и сравнении | П7.1 | group: other_currency_is_other_group |
| П7-2 | `core/coin_group.rs:40`, `core/coin_group.rs:72`, `core/coin_group.rs:128` | `cur`, `back` в части; цена обмена в плане докупки | П4.2, П7.1 | group: sum_is_one_currency, top_up_plan_has_swap_price |
| П7-3 | `core/coin_group_flush.rs:41`, `core/coin_group_flush.rs:137`, `core/coin_group_flush.rs:139` | сумма — только одной валюты и одного R | П7.1 | group: flush_refuses_mixed |
| П7-4 | `core/coin_group_left.rs:124`, `core/deal_group.rs:27`, `core/deal_group.rs:51` | `cur` в записи группы | П7.1 | group: restart_text_names_currency |
| П7-5 | `core/coin_counter.rs:62`, `core/ride_quote.rs:132`, `core/ride_ahead.rs:37` | встречная — по площадкам, как сейчас; глубина биржи — по паре, DEX — вся группа | П7.1 | group: depth_is_per_pair_on_exchange, dex_depth_is_shared |
| П7-6 | `core/sell_turn.rs:83`, `core/sale_marks.rs:85` | **не меняется**: счёт монеты один | — | sell_band_guard_521 |
| П7-7 | `core/trade_ops.rs:432`, `core/trade_ops.rs:510` | валюта продажи — из сделки; лимит — `Px.own` | П4.4, П7.2 | requests: order_goes_to_own_pair, d06_limit_is_1_0100 |
| П7-8 | `core/exec_book.rs:61`, `core/exec_book.rs:112` | `Cash` в ключе | П0.3 | keys: order_book_key_has_currency |
| П7-9 | `core/sell.rs:92`, `core/sell_split.rs:166`, `core/relay_part.rs:110`, `core/dust.rs:33` | правила своей пары | П7.2 | relay: foreign_pair_minimum_is_not_used |
| П7-10 | `core/sell_rest.rs:49`, `core/deal.rs:336` | себестоимость, цена и граница продажи в D | П7.2 | k_once: row_22_rest_cost, row_24_split_border |
| П7-11 | `core/relay.rs:71`, `core/relay.rs:419` | цели сравниваются в D с ценой обмена | П7.2 | cases: d10 |
| П7-12 | `core/relay_currency.rs:19` | запрет → «есть ли R» | П7.2 | cases: d10 |
| П7-13 | `core/relay_value.rs:122`, `core/relay_value.rs:212`, `core/relay_reserve.rs:63` | валюта цели и её K | П7.2 | k_once: row_21_targets |
| П7-14 | `core/partial.rs:142`, `core/partial.rs:150` | стороны в D | П7.2 | k_once: row_21_targets |
| П7-15 | `core/manual_relay.rs:54`, `core/manual_relay.rs:124`, `core/manual_relay_targets.rs:28` | D и цена обмена | П7.3 | manual: relay_choice_counts_swap |
| П7-16 | `core/manual_price.rs:151`, `core/manual_price.rs:282`, `core/sale_preview.rs:97` | выручка — в D | П7.3 | manual: preview_sums_in_unit |
| П7-17 | `core/manual_cash.rs:37`, `core/manual_cash.rs:146`, `core/manual_cash_credit.rs:118` | валюта в вопросе; отдельные кнопки обмена | П7.3 | manual: returned_by_hand_in_r |
| П7-18 | `core/manual_return.rs:20` | валюты из записи | П7.3 | manual: return_to_bot_restores_currency |
| П7-19 | `core/manual_own/sold.rs:38`, `core/manual_own/sold_check.rs:47`, `core/manual_own/human_sale.rs:59`, `core/manual_own/sold_back.rs:73` | валюта — часть команды, по умолчанию валюта продажи сделки | П7.3 | manual: sold_by_hand_in_other_pair |
| П7-20 | `core/manual_own/late_ask.rs:89`, `core/manual_own/human_hold.rs:62` | валюта сделки | П7.3 | manual: late_sale_unit |
| П7-21 | `core/balance_sell.rs:95`, `core/balance_sell_check.rs:172` | запрет для всех валют списка | П7.3 | manual: cannot_sell_list_currency |
| П7-22 | `core/cash_transfer_plan.rs:91`, `core/cash_transfer_plan.rs:139`, `core/cash_transfer/record.rs:100` | валюта в команде и ключе | П7.4 | transfer: transfer_locks_by_currency |
| П7-23 | `core/cash_return.rs:217` | со списком — отказ с причиной | П7.4 | transfer: separate_refuses_with_list |
| П7-24 | `core/ledger_load.rs:101` | монета — прежнее правило; обмен доводится сам | П6.4 | swap: restart_after_send_adopts_result |
| П7-25 | `core/restart_resolve.rs:126`, `core/cash_return_state/restart.rs:68` | третий вид: обмен | П6.4 | swap: гонки 6.7 |
| П7-26 | `core/withdraw_closed_cash.rs:27`, `core/withdraw_closed.rs:57` | **не меняется**: закрытие вывода — на биржу целиком | — | cash_withdraw_closed_731 |
| П7-27 | `core/net_hold.rs:42`, `core/unsettled.rs:22` | `Converting` держит сеть и сделку | П6.1 | swap: net_is_held_while_converting |
| П7-28 | `core/withdraw_recovery.rs:104` | **не меняется**: снимок по монете | — | прежние тесты возврата BingX |
| П7-29 | `core/gas_buy_plan.rs:125`, `core/manual_gas.rs:129` | пара к D; нет — к любой валюте списка через K | П7.4 | transfer: gas_is_bought_in_named_pair |
| П7-30 | `core/executor.rs:207`, `core/executor.rs:339`, `core/buy_replan.rs:80`, `core/refit.rs:41` | валюты — из направления и снимка | П4.4 | requests: order_goes_to_own_pair |

### П8
| № | Место | Что делаем | Пакет | Тест |
|---|---|---|---|---|
| П8-1 | `core/deal.rs:41`, `core/ledger.rs:158` | числа в D; сырьё — в `cash_parts` | П8.1 | ledger: different_currencies_do_not_cancel |
| П8-2 | `core/deal.rs:236`, `core/proceeds_ledger.rs:37` | `add` пишет валюту, сырьё и D | П8.1 | ledger: cash_parts_written |
| П8-3 | `core/ledger.rs:140` | **не меняется**: предохранитель; K есть в снимке | — | ledger: k_is_always_in_snapshot |
| П8-4 | `core/daily_value.rs:44`, `core/daily.rs:41`, `core/daily_net.rs:65`, `core/daily_venue.rs:35` | **не меняется**: читают готовый итог | — | ledger: day_reads_ready_result |
| П8-5 | `core/day_pair.rs:37` | **не меняется**: лимит пары общий | — | ledger: day_pair_is_shared |
| П8-6 | `core/quote_unit.rs:19`, `core/proceeds_ledger.rs:107` | валюта — из суммы | П8.1, П8.2 | show: unit_from_amount |
| П8-7 | `core/card.rs:209`, `core/card_text.rs:55`, `core/card_links.rs:86`, `core/coins_view.rs:99` | валюта направления в карточке, ссылке, списке | П8.2 | show: card_link_is_own_pair |
| П8-8 | `core/deal_gas.rs:135`, `core/start_reason.rs:48` | валюта из сделки | П8.2 | show: texts_name_currency |
| П8-9 | `core/episode.rs:60`, `core/window.rs:42`, `core/window_dex.rs:79`, `core/uncapped_state.rs:102`, `core/busy_calc.rs:74` | **файлы не меняются**: ключ расходится сам | П0.1 | directions: maps_do_not_collide |
| П8-10 | `core/window_tap.rs:166`, `core/episode_snap.rs:46` | поток каждой пары | П8.3 | replay: window_has_both_books |
| П8-11 | `storage/uncapped_db.rs:43`, `storage/windows_db.rs:47`, `storage/episodes_db.rs:21` | **не меняется**: валюта внутри JSON | — | replay: old_rows_read |
| П8-12 | `replay/raw_bingx.rs:51`, `replay/raw_mexc.rs:116`, `replay/raw_signal.rs:112`, `replay/raw_filter.rs:46` | набор валют; старые записи — по снимку | П8.3 | replay: raw_two_currencies |
| П8-13 | `report/snap_cex.rs:45`, `report/snap_cached.rs:51`, `report/snap_dex.rs:132`, `report/snap_transit.rs:74` | все валюты через K | П8.3 | report: capital_counts_all |
| П8-14 | `report/rows_text.rs:48`, `report/res_total.rs:52`, `report/res_deals.rs:67`, `report/cap_deals.rs:38`, `report/missed_cands.rs:45` | валюта сети из записи | П8.3 | report: units_from_record |
| П8-15 | `notify/ctl/balances.rs:114`, `notify/ctl/transfer.rs:33`, `notify/press_event_money.rs:85`, `notify/menu_day.rs:28`, `notify/human.rs:83` | список, выбор валюты кнопкой | П8.2 | show: telegram_lists_currencies |
| П8-16 | `api/wallets_dex.rs:91`, `api/cash_transfer.rs:45` | список сумм; валюта в запросе | П8.2 | show: api_keeps_old_field |
| П8-17 | `ui:components/SignalCard.svelte:25`, `ui:components/SignalCard.svelte:73`, `ui:pages/Deals.svelte:100`, `ui:pages/Manual.svelte:223`, `ui:pages/Live.svelte:159` | валюта с сервера | П8.2 | ui: multicurKeys.test.js |
| П8-18 | `ui:components/BalancesPanel.svelte:143`, `ui:components/UsdtTransfer.svelte:94`, `ui:components/WalletRow.svelte:117`, `ui:components/WalletChain.svelte:78` | строка на валюту | П8.2 | ui: multicurKeys.test.js |
| П8-19 | `ui:lib/coreLabels.js:101`, `ui:lib/liveGrid.js:43`, `ui:components/WindowView.svelte:119` | валюта в ключе строки | П8.2 | ui: multicurKeys.test.js |
| П8-20 | `core/sell_slip.rs:50`, `core/route_pause.rs:55`, `core/cash_sent_backfill.rs:143` | sell_slip.rs: факт — в D, как план; пауза — по таблице 5.2; cash_sent_backfill.rs не меняется | П3.3, П8.1 | ledger: slip_of_equal_sale_is_zero; directions: route_failure_pauses_both |

## 14. Соответствие

### 14.1. Критерии К1–К34
| К | Где решено | Пакет | Тест (файл `multicur_…_770`) |
|---|---|---|---|
| К1 | 2.5, 9.1 | П0.3, П3.2 | keys, subscribe: two_pairs_of_one_coin |
| К2 | 2.7, 5.2 | П3.1, П3.3, П7.5 | registry: usdt_only_coin_has_direction, two_directions_per_pair; directions |
| К3 | 3.1, 9.4 | П1.1, П3.2 | settings: three_exchanges_have_own_lists |
| К4 | 3.3 | П1.1, П1.2 | settings: third_currency_without_code (тикер `ZUSD`) |
| К5 | 5.3, 5.4 | П4.2, П6.4, П7.2, П7.5 | cases: d01–d13b; base_bot: d03, d06, d08 |
| К6 | 5.1 | П4.2, П8.2 | cases: no_route_reason_is_shown |
| К7 | 6.3, п. 3 и 8 | П6.2 | swap: never_more_than_deal, rest_is_recorded |
| К8 | 3.3 | П1.2 | k_stop: second_currency_waits_for_k_and_main_does_not |
| К9 | 5.1, 6.4 | П4.2, П4.3 | cases: missing_intermediate_is_explained; dex_out |
| К10 | 2.5, 6.2 | П5.1, П6.1 | money; swap: purchase_cannot_take_swapped_money |
| К11 | 5.1, 5.2, 4.4 | П4.2, П8.1 | cases: план и факт по статьям; group: top_up_plan_has_swap_price |
| К12 | 6.2, 6.7 | П5.1, П6.2 | swap: two_swaps_do_not_share_money, release_by_commit_wakes_y, live_process_only_searches |
| К13 | 6.2, 6.6, 6.7 | П2.4, П6.1–П6.4 | swap: restart_*, break_after_id_* |
| К14 | 6.5 | П6.2 | swap_fail: по одному на строку таблицы; other_deals_go_on |
| К15 | 2.4 | П8.1, П6.4 | cases: list_change_does_not_change_return, k: running_deal_keeps_entry_k |
| К16 | 10.1, 10.2 | П4.4 | requests |
| К17 | 10.3 | П3.3, П9 | tick_bench (шум числом), replay-hot-bench.yml |
| К18 | 1, 2.6 | П0.x, П9 | json, guard; база сделок — на сервере перед релизом |
| К19 | 4.2, 4.4, 6.4 | П0.2, П8.1, П6.3 | circles: circle_contract_untouched, circle_fact_is_byte_equal_with_list; swap_wallet |
| К20 | 5.1, 7 | П0.4, П6.1, П6.4 | old_db: previous_returns_finish_after_update; net: old_deal_keeps_old_net |
| К21 | 12.3 | все | sell_band_guard_521, nocex_579_guard, guard |
| К22 | 7.2 | П7.4 | transfer: rollback_* |
| К23 | 4 | П0.2, П4.1, П8.1 | k_once; ask_door_guard, cash_base_guard, money_sums_guard |
| К24 | 6.2 | П6.1, П6.4 | swap: purchase_cannot_spend_waiting_r, card_after_swap |
| К25 | 6.6 | П2.4 | order_id; swap: break_after_id_* по 13 биржам; ссылки — 6.6 и cex-docs.md |
| К26 | 6.5 | П5.1 | events |
| К27 | 9.2, 9.7 | П2.x, П3.2, П9 | channels |
| К28 | 9.3 | П3.2 | channels: base_fees_warm_first; requests: no_rest_from_calc |
| К29 | 7.1 | П6.1 | old_db: kucoin_buy_on_previous_build_db |
| К30 | 5.2, 6.7 | П7.1 | group |
| К31 | 3.2, 9.4 | П2.x, П3.2 | subscribe: add_currency_keeps_books, removed_currency_held_by_deal; adapters: dropped_currency_keeps_swap_pair |
| К32 | 3.3 | П1.2, П1.3 | k: k_updates_on_start_and_by_period, manual_flag_stops_auto |
| К33 | 3.3 | П1.2 | k: failed_update_keeps_old, restart_restores_saved |
| К34 | 2.4, 11 | П8.1, П8.2 | k: running_deal_keeps_entry_k; show |

### 14.2. Замечания оппонента
| № | Решение | Раздел | № | Решение | Раздел |
|---|---|---|---|---|---|
| 1 | валюты в `Direction`; старая запись равна основной | 2.3, 2.6 | 24 | постоянная подписка пары обмена, ставка первой, REST 0 | 9.1, 9.3 |
| 2 | `Cash` в ключах ядра, надзора и 13 адаптеров; одно событие пар | 2.5, 9.4, 9.6 | 25 | условия годности R по худшей цене плана | 5.1 |
| 3 | обязательное поле; нет — ошибка сборки | 2.3 | 26 | не больше суммы; остаток записан; третья монета не останавливает | 6.3 |
| 4 | `Cash` в ключе ряда σ | 2.5 | 27 | видимость денег по событию, без срока | 6.3 |
| 5 | `Cash` в памяти котировок DEX | 2.5 | 28 | рыночное окружение площадки, не круги | 6.4 |
| 6 | исключаем весь список и D | 9.1 | 29 | снимок R, адреса, сети | 2.4 |
| 7 | валюта в ключе и тексте строки | 11 | 30 | проверка сети по умолчанию — только при списке | 5.1, 7 |
| 8 | первая прошедшая порог; порядок в проходе — по прошлым спредам | 5.2 | 31 | R ещё раз по памяти; иначе другой R или D | 5.1 |
| 9 | группа — одна V и один R, проверка дважды | 5.2 | 32 | Д10–Д12, цена обмена в сравнении целей | 5.3 |
| 10 | биржа — по паре, DEX — вся группа | 5.2 | 33 | K — цена в USDT этой биржи | 3.3 |
| 11 | таблица пауз | 5.2 | 34 | перевод один раз, в двери; цена газа — с валютой биржи | 4.2, 4.4 |
| 12 | ключ (биржа, валюта), до замка | 5.2 | 35 | ускорения работают после приведения | 1, 4.2, 5.1 |
| 13 | резерв и часть — по валюте | 2.5, 6.2 | 36 | предела нет, решение владельца; автообновление K | 3.3 |
| 14 | П0-К, первым, в общем релизе | 8 | 37 | порядок и таблица каналов | 9.2 |
| 15 | новое имя индекса | 7.1 | 38 | основная валюта сразу после пары обмена | 9.3 |
| 16 | обмен мимо брони; деньги держит состояние | 6.3 | 39 | добавление без сброса; убранную держат сделки | 9.4 |
| 17 | комиссия — по валюте исполнения | П8.1 | 40 | считаем только пару тика; замер прохода | 10.3 |
| 18 | вложено и выручка в D, сырьё рядом | 4.3, 4.4 | 41 | проверка отката, импорт | 3.4, 7.2 |
| 19 | сумма валют; одинаковый K с обеих сторон | 4.4 | 42 | записи репозитория; база — на сервере | 12 (П9) |
| 20 | все деньги биржи — деньги | 6.5 | 43 | К16, К17, К4, К5, К14, К21 — свои тесты | 10, 12.3 |
| 21 | ID до отправки, `prepare_order` | 6.3, 6.6 | 44 | Д10–Д13, перенос, откат, П0 первым | 5.3, 7, 12 |
| 22 | `Converting` с резервом на получателе | 6.1, 6.2 | 45 | делистинг по паре | 9.5 |
| 23 | доводит бот; человек — если исход не узнать | 6.5, 6.6 | 46 | валюта — из суммы | 11 |

### 14.3. Слова владельца
| С | Сделано |
|---|---|
| С1, С2 | свой список у каждой биржи; подписка на все пары; направление на каждую пару |
| С3, С11 | один K на валюту и биржу; авто раз в 3 часа; галочка по умолчанию выключена |
| С4 | автоперегонов нет; `separate` со списком — отказ с причиной |
| С5 | R выбран до сделки; меняется только сумма сделки |
| С6 | `venue.quote_asset` DEX одна; R на кошельке — проходом |
| С7 | возврат в сети сделки: `Back.asset.chain`; биржа ↔ биржа — сеть монеты, и на старой базе (5.1, шаг 0) |
| С8 | до двух обменов |
| С9 | сеть нигде не названа по имени; условия — по списку и D |

Расхождений со словами владельца не нашёл. Порядок двух пар в проходе решил судья (5.2, круг 2).

## 15. Что не проверено. Вопросы

**Не проверено**
1. Ничего не собирал и не запускал: `cargo` запрещён заданием. Числа Д1–Д13 посчитаны отдельным скриптом и совпали с пересчётом критика, замена индекса — опытом на SQLite в памяти, а не на базе бота.
2. **Доказательство «ордера не было» (6.6).** Окна подписи — из cex-docs.md и judge-2; страницы сам заново не сверял, кроме KuCoin, Bybit, Bitget. Запросы «исполнения пары» у Kraken, Phemex и XT в документации не смотрел: их адреса и поля — обязанность П2.4. Срок хранения своего ID у XT
   не назван так же, как у Kraken и Phemex.
3. Адаптеры бирж построчно не читал — только MEXC частично; у остальных открыты строки карты и строки, на которые ссылается проект. Обязанность пакетов П2.1–П2.3.
4. Источники RFQ DEX по одному не читал. Поэтому при R ≠ D они исключены из выбора, а не доработаны. Для Base, где R = D, это не мешает.
5. Какие сети и валюты сейчас открыты у бирж — записи старше месяца. Перед включением сверить живым справочником.
6. Живые настройки ботов (число пар, `exec.top_up`, соединения, пределы узла) не видел. Рост нагрузки на узел Base (9.7) числом не известен.
7. Место, где биржа помечает свои сделки по обеим валютам пары (К26), подтвердил только для MEXC по коду потока. У остальных — П2.x и тест events.
8. Время расчёта (К17) — рассуждение, замера нет.
9. Полноту списков «все вызовы» и «все `avg_price`» дал поиск по тексту. Вызов через макрос или псевдоним поиск не найдёт; для котировок это закрывает тип `Pair`, для худшей цены и уровней стакана — типы `OwnPx` и `UnitPx`, для `avg_price` исполнений — только сторож.
10. Числа таблицы 12.5 — поиск по тексту, а не ответ компилятора: настоящий список сломанных тестов покажет сборка пакета.

**Риски**
1. П0.1 и П0.2 правят сотни мест сразу. Риск — ошибка в механической правке. Защита: сборка вместе с tests/ (12.5), прежний набор тестов, сверка JSON; забытая основная валюта — список `cash_base.txt` (4.2).
2. Забытый вызов `tag` даёт «чужую» основную валюту: `Named("USDT")` ≠ `Base`. Защита — сторож и единственный конструктор.
3. Обмен заново после обрыва опирается на срок подписи биржи. Ошиблась документация — возможен второй обмен на сумму одной сделки. Поэтому живой процесс только ищет, после перезапуска нужны все условия 6.6 сразу, а биржа без подтверждённого признака — человеку.
4. Биржа ↔ биржа у ботов Base и Ethereum меняет сеть денег с сети по умолчанию на сеть монеты и **без списка** (5.1, шаг 0). Это исправление по С7; у бота BSC разницы нет. Сделки, открытые раньше, доводятся по прежней сети. Памятка — 12.6.
5. Продажа за R ≠ D идёт только по своим пулам — цена может быть хуже, чем с RFQ. Выбор по чистому итогу это учитывает.
6. Добавление валюты пересоздаёт соединения биржи, как сейчас любая новая монета: короткий разрыв потока.
7. Ответ на ордер обмена потерян, а биржа ордер не показывает: пока процесс жив, деньги этой сделки ждут кнопки человека. Так решил судья: двойной обмен хуже ожидания.

**Вопросы владельцу**
Торговых вопросов без ответа нет. Прежние четыре вопроса судье решены в judge-2.md и внесены: порядок двух пар — 5.2 (по второму решению судьи), допуск К17 — 10.3, срок П0-К — 8 и 12.1, CoinEx — 6.6, 9.2, 12.2.

## 16. Замечания критика, круги 1 и 2: где исправлено

Б — блокирующее, О — обязательное, М — мелкое. Номера в двух кругах свои.

### 16.1. Круг 1 — critique-1.md, 38 замечаний
Приняты все. Оспорена одна часть одного замечания (О11) — фактом из кода, судья возражение принял. Строки, которые поправил круг 2, описывают уже новое решение.

| № | Что сделано | Раздел и пакет | Тест |
|---|---|---|---|
| Б1 | дверь `core/ask.rs`, список всех вызовов, сторож обхода | 1, 2.1, 4.1, 4.2, 12.3; П0.2, П4.1 | ask_door_guard; k_once: size_point_sees_unit |
| Б2 | отсев и верх объёма берут снимок из двери; фиксированная часть — из маршрута R | 4.2, 4.4 (№ 7), 5.1; П0.2, П4.1, П4.2 | k_once: sieve_sees_unit, trim_sees_unit, size_live_sees_unit; cases: d06_context_and_sieve_apply |
| Б3 | сеть и D биржа ↔ биржа — по монете, и на старой базе; сделка помнит свою сеть; вызовы `of_venue` разобраны | 5.1 (шаг 0), 7; П0.4 | net: legacy_base_uses_coin_net, legacy_bsc_net_unchanged, old_deal_keeps_old_net; base_bot: d08 |
| Б4 | причины монеты и пары разделены; таблица всех чтений `excluded` | 2.3, 2.7; П3.1 | registry: usdt_only_coin_has_direction, usdt_only_coin_reaches_order |
| Б5 | резерв на обе валюты обмена: `amount − given` и `got + expect` | 6.1, 6.2; П6.1 | swap: purchase_cannot_take_swapped_money |
| Б6 | снятие резерва будит ждущих, из обеих функций сохранения; причина и «Проверить сейчас» у `Ready`; очередь ждущих | 6.2, 6.3 (п. 2), 6.7; П6.2, П7.3 | swap: release_by_commit_wakes_y, short_balance_does_not_deadlock; manual: release_by_hand_wakes_y, check_now_wakes_ready |
| Б7 | `Pair` во всех методах надзора и в `PairHealth`, `Resub` | 2.5, 9.6; П0.3 | feed: по одному на метод, confirmed_usdc_leaves_usdt_dead |
| О1 | валюта брони в пяти местах одним пакетом до открытия торговли; предел — цена пары | 4.4 (№ 5), 12.2 (П5.1), 13 (П5-9) | money: kucoin_buy_in_second_currency, kucoin_cap_is_own_price |
| О2 | каждое место критики — в таблицах 4.2, 4.3 и 4.4 (№ 4, 5, 16, 24–26); два типа цены; сторож сырых сумм | 2.1, 4.2–4.4, 12.3; П0.2, П8.1, П4.4, П7.2 | k_once: row_04, 05, 16, 24–26; ledger: slip_of_equal_sale_is_zero; money_sums_guard |
| О3 | в ряд σ пишется цена пары | 4.4 («Ряд σ»); П4.1 | k_once: k_change_keeps_sigma |
| О4 | одна опорная цена и объём, память прохода | 10.3; П3.3 | directions: two_pairs_one_dex_quote |
| О5 | сравнение двух готовых отменил судья в круге 2; порядок пар — по прошлым спредам | 5.2; П3.3 | directions: order_by_last_spread, first_to_pass_takes_coin |
| О6 | живой процесс только ищет; после перезапуска — доказательство по признаку биржи; код дубля | 6.5, 6.6; П2.4, П6.2 | swap: live_process_only_searches, break_after_id_<биржа>; order_id: duplicate_code_means_exists |
| О7 | свой опрос обмена, `order_id` пишется сразу | 6.3 (п. 6), 6.5; П6.2 | swap: poll_runs_without_venue_pause, order_id_saved_at_once |
| О8 | повтор по событию, без `usdt.return_*` и без предела | 6.5; П6.2 | swap_fail: zero_fill_tries_again_without_settings |
| О9 | функции состояния вместо прямого чтения; «закрыта» — после обмена | 6.1, 12.3; П6.1 | state: not_closed_until_swapped; return_state_guard |
| О10 | номер части во всех ключах; предел 64 байта проверен тестом | 2.5, 6.8; П6.1, П7.3 | swap: two_currencies_two_parts; manual: button_key_fits_64_bytes |
| О11 | номер части в ID перевода и `Accepted`; новые виды ID в двух разборах; `close` с тикером. **Оспорено в одной части:** «книга вывода ключа валюты не имеет» — имеет: `Key {relay, venue, ticker}`, core/fund_book_core.rs:46, 64, gateway/fund_book_types.rs:14. Без валюты только `close`, core/fund_book_core.rs:97 — исправлено | 6.8, 12.3; П5.1, П6.1 | swap: two_parts_two_relays; state: old_ids_answer_same, new_ids_belong_to_deal; money: fund_book_two_tickers |
| О12 | кусок — своя часть с обменом; «Перегнано вручную» при R ≠ V → обмен | 6.2, 6.7; П6.4, П7.3 | swap: arrived_piece_is_swapped; manual: returned_by_hand_is_swapped |
| О13 | формула возврата докупки из маршрута | 4.4 (№ 27), 5.2; П4.2, П7.1 | group: top_up_plan_has_swap_price, fixed_part_once |
| О14 | R выбирается раньше; `usdt` = D, `usdt_b` = вывод R; четыре читателя решены | 5.1 («Контекст»); П4.2 | cases: d06_context_and_sieve_apply |
| О15 | набор адаптера `loaded`: список, D, USDT, незавершённые сделки | 3.2, 9.1, 9.4; П2.1–П2.3, П3.2 | adapters: dropped_currency_keeps_swap_pair; subscribe: known_includes_usdt |
| О16 | отметка «список был», основная не меняется никогда | 2.2, 2.6, 3.1; П1.1 | settings: base_is_frozen_after_list_removed |
| О17 | прежние условия сохранены; у бирж со списком снимает и уменьшение резерва; ключ — (биржа, валюта); без списка — прежний код | 5.2, 6.7; П3.3, П6.2 | directions: no_balance_events_no_hold, single_currency_hold_unchanged |
| О18 | D передаётся явно, круги — прежний вызов | 4.4 («Газ»); П8.1 | circles: circle_fact_is_byte_equal_with_list |
| О19 | вторая пара — только по свежему стакану из памяти; состояние «обмен на месте» | 5.2, 6.2, 6.7; П7.2 | relay: best_pair_on_spot, no_extra_rest_before_sale; swap: restart_in_local_swap |
| О20 | `cash_unit.rs` — в П1.2, после подписки; таблица зависимостей; сквозной тест; включение — отдельным П7.5 | 3.5, 12.1, 12.2 | k_wired: frame_to_price |
| О21 | два места с REST названы, запрос — до записи ID | 6.3 (п. 5); П2.4 | order_id: prepare_failure_leaves_ready |
| О22 | отметка `unasked` | 2.3, 6.2, 6.7; П6.4 | swap: restart_before_withdraw_continues |
| О23 | монет 13 → 88 названо; остальных чисел нет — счёт в журнал и замер до включения | 9.7; П3.2, П9 | subscribe: old_coins_load_first; замер П9 |
| О24 | К17 по judge-2; П0-К в общем релизе; CoinEx убрана, бирж 13; Poloniex — обратная пара | 0, 6.3 (п. 3), 6.6, 8, 9.2, 10.3, 12.1, 12.2, 15 | adapters: poloniex_pair_is_inverse; tick_bench |
| М1 | Д10 = −1,93 | 5.3 | cases: d10 |
| М2 | нет K у D останавливает пары с V ≠ D; поле K для D вне списка | 3.1, 3.3, 11; П1.2, П1.3 | k: no_k_stops_pairs_that_need_it |
| М3 | возврат не «за сделку»: R и обмена нет | 5.1; П4.2 | cases: mode_off_needs_no_route |
| М4 | файлы 521 названы поимённо | 12.3 | sell_band_guard_521 |
| М5 | суффикс `x{n}` в обоих разборах, газ находит сделку | 6.4, 6.8; П6.1, П6.3 | swap_wallet: gas_of_swap_is_charged_to_deal |
| М6 | все названные файлы распределены по пакетам | 12.4 (последний абзац), 12.2 | по пакетам |
| М7 | тест шага 1 USDC для Binance и XT; таблица каналов по cex-docs.md | 5.3, 6.3 (п. 8), 9.2; П2.2, П6.2 | cases: step_of_one_leaves_up_to_one; channels: okx_books_ignore_account_limit |

### 16.2. Круг 2 — critique-2.md, 17 замечаний
Приняты все, возражений нет.

| № | Что сделано | Раздел и пакет | Тест |
|---|---|---|---|
| Б1 | счётчик пробуждения — в `ledger_now::tracked`, её зовут обе функции сохранения; прежний резерв — из своей памяти `wake` | 6.7; П6.2, П7.3 | swap: release_by_commit_wakes_y; manual: release_by_hand_wakes_y |
| Б2 | живой процесс только ищет; после перезапуска срок — от более позднего: запуск или последняя отправка ID | 6.5, 6.6; П6.2 | swap: live_process_only_searches, proof_starts_from_latest |
| О1 | `OwnPx` и `UnitPx` — разные типы; `worst_of` и `worst_price` отдают обе цены; таблицы «Худшая цена» и «Все чтения стакана» — по поиску в коде | 2.1, 4.2, 4.4 (№ 5, 24); П0.1, П0.2, П4.1, П4.4 | k_once: d03_budget_is_1001_unit, d06_limit_is_1_0100, refused_price_is_own; ask_door_guard |
| О2 | замок снимает отдельный пакет П7.5 после П7.1–П7.4; там же бот Base и факт всех Д | 5.4, 12.1, 12.2 | base_bot: d03, d06, d08; cases: факт Д1–Д13 |
| О3 | `cand_pair.rs` убран; порядок пар — до цикла, по прошлым спредам; идёт первая прошедшая | 5.2, 10.1, 10.3; П3.3 | directions: order_by_last_spread, deferred_directions_keep_order, first_to_pass_takes_coin |
| О4 | пауза: новое снятие — только при списке; ID: прежний ответ первым, новые виды — добавкой | 5.2, 6.7, 6.8; П3.3, П6.1 | directions: single_currency_hold_unchanged; state: old_ids_answer_same |
| О5 | reconcile.rs и cash_sources.rs без списка не меняются; со списком — описано отдельно | 5.1 (шаг 0); П0.4, П5.2 | net: single_currency_sources_unchanged |
| О6 | `Deal.cash_net`: нет поля — сделка доводится по прежнему правилу, и поиск вывода тоже | 2.3, 5.1 (шаг 0), 7; П0.4, П6.4 | net: old_deal_keeps_old_net |
| О7 | признак `order_proof()`, по умолчанию «нет» → человек; «сутки» убраны; таблица 13 бирж по cex-docs.md и judge-2; `deadline` и `x-gate-exptime` — только у ордеров обмена; Kraken, Phemex, XT — ещё и список исполнений | 6.6; П2.4 | swap: default_proof_is_human, break_after_id_<биржа>, unknown_memory_needs_fills; order_id: ordinary_order_body_unchanged |
| О8 | список `Cash::Base` с причиной у каждого; `Ask::dex_dex` — только круги; у двери свои имена; запрет любого `UsdtReturn::` вне разрешённых файлов, и псевдонимов | 4.2, 6.1, 12.3; П0.1, П0.2, П6.1 | cash_base_guard, ask_door_guard, return_state_guard |
| О9 | открытые `Pair::for_test` и `OwnPx::for_test`; таблица «что ломается в tests/» по каждому пакету | 2.1, 12.5 | `cargo test --no-run --all-targets` в каждом пакете |
| М1 | `book_version` — feed_watch.rs:210; семь файлов надзора названы | 9.6; П0.3 | feed: по одному на метод |
| М2 | K берёт контекст, дверь получает готовый `Unit` | 3.3, 4.2; П1.2, П4.1 | k: one_calc_one_k |
| М3 | `Ask::of_coin` с явными валютой и `Unit`; таблица, кто передаёт D; trade_ops.rs:510 — D | 4.2; П4.1 | k_once: row_09_third_coin |
| М4 | `asset.clone()` → `pair.asset().clone()`; объём П0.2 назван | 2.1, 12.2; П0.2 | сборка |
| М5 | памятка релиза: бронь KuCoin меняется и у Ethereum, и у Base | 12.6; П0-К | cash_order_tests: legacy_db_other_net_counts_pending_return |
| М6 | сравнение резерва — только при списке, вне замка учёта | 6.7, 10.1; П6.2 | swap: no_list_no_reserve_compare |
