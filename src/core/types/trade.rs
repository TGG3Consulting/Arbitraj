//! Файл: core/types/trade.rs
//! Что делает: типы торговли — сторона сделки, котировка на объём, запрос и результат покупки/продажи.
//! Кто вызывает: ядро (расчёт, исполнение), шлюз и адаптеры через контракт.
//! От чего зависит: core/types/market.rs, cost.rs (затраты, маршрут DEX), send.rs (транзакция в сети), fee.rs (часть
//! комиссии ордера), cash.rs и px.rs (валюта пары и цена в ней, решение 770).
//! Настройки: нет.
//!
//! Покупка и продажа описываются одинаково для биржи и DEX:
//! у биржи это лимитный ордер, у DEX — своп с минимально допустимым результатом.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::cash::Cash;
use super::cost::{Cost, DexRoute};
use super::market::{Asset, VenueId};
use super::px::{OwnPx, Unit};
use super::send::ChainTx;

/// Часть фактической комиссии — core/types/fee.rs (вынесена: файл вырос; путь types::trade::Fee сохранён).
pub use super::fee::Fee;

/// Сторона сделки.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Buy,
    Sell,
}

/// Котировка на объём: сколько заплатим или получим за заданное количество монет
/// с учётом реальной ликвидности (стакан — по уровням, пул — по его содержимому).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Quote {
    pub venue: VenueId,
    pub asset: Asset,
    pub side: Side,
    /// Запрошенное количество монет.
    pub qty: Decimal,
    /// Количество, которое площадка реально может исполнить (меньше qty, если не хватает ликвидности).
    pub fillable_qty: Decimal,
    /// Средняя цена исполнения в расчётной монете площадки (venue.quote_asset; USDT на BSC). Проскальзывание уже внутри (уровни стакана / математика пула);
    /// у DEX внутри и всё, что помечено в costs как in_price (комиссия пула, налог, влияние крючка).
    pub avg_price: Decimal,
    /// Затраты этой стороны сделки, известные площадке (CostKind): торговая комиссия, комиссия пула,
    /// газ, approve, чаевые канала, налоги, влияние крючка, остаток от округления.
    pub costs: Vec<Cost>,
    /// DEX: маршрут, на который посчитана котировка (прямой пул или умный). Биржа — None.
    pub route: Option<DexRoute>,
    /// DEX, граф-режим (решения 80, 84): лучший НАЙДЕННЫЙ маршрут, если он лучше того, что идёт на сделку (`route`),
    /// но неисполним как есть (мульти-роутер) — для карточки сигнала. None — лучший найденный и есть `route`.
    #[serde(default)]
    pub signal_route: Option<DexRoute>,
    /// DEX, режим «лучший из двух» (решение 123, exec.dex_best_of): кто дал финальную котировку и почему — текст
    /// адаптера («KyberSwap 24.15 vs свой 24.21 USDT за 10 CAKE → свой (+0.06)»). Ядро его не разбирает, только
    /// показывает («Кандидаты», план и хронология сделки). None — выбора не было.
    #[serde(default)]
    pub pick: Option<String>,
    /// Время, на которое рассчитана котировка.
    pub at: DateTime<Utc>,
    /// Решение 770: валюта цены.
    #[serde(default, skip_serializing_if = "Cash::is_base")]
    pub cash: Cash,
    /// Решение 770: цена до перевода через K. None — перевода не было.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Box<RawQuote>>,
}

impl Quote {
    /// Решение 770: по какому курсу котировка переведена в валюту сети: 1 — перевода не было. None — переведена, а курсов не помнит. Ошибок нет.
    pub fn rate(&self) -> Option<Decimal> {
        let Some(raw) = &self.raw else { return Some(Decimal::ONE) };
        raw.unit.as_ref()?.ratio(&self.venue, &raw.cash).ok().map(|x| x.unwrap_or(Decimal::ONE))
    }

    /// Решение 770: котировка помнит курсы своего перевода. Перевода не было — та же. Ошибок нет.
    pub fn by(mut self, unit: Option<&Unit>) -> Quote {
        if let Some(raw) = self.raw.as_mut() {
            raw.unit = unit.cloned();
        }
        self
    }

    /// Решение 770: средняя цена в валюте пары — для правил пары и ордера. Перевода через K не было — та же цена. Ошибок нет.
    pub fn own_price(&self) -> OwnPx {
        OwnPx::new(self.raw.as_ref().map_or(self.avg_price, |r| r.avg_price))
    }
}

/// Решение 770: цена котировки в валюте пары — до перевода в валюту сети через K.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawQuote {
    pub cash: Cash,
    pub avg_price: Decimal,
    /// Тикер валюты пары: по нему в `costs` видно комиссию в ней.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cur: String,
    /// Затраты, как их назвала площадка.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub costs: Vec<Cost>,
    /// Курсы, по которым переведено, — только у котировки продажи сделки: K, которого в её снимке ещё нет, запишется из них до ордера
    /// (core/deal_cash.rs keep_rate). В запись не идёт.
    #[serde(skip)]
    pub unit: Option<Unit>,
    /// Почему продаём не за валюту плана (core/sell_for.rs): строка хронологии. None — за неё. В запись не идёт.
    #[serde(skip)]
    pub why: Option<String>,
    /// Котировка в другой паре биржи (core/sell_pair.rs): сколько из выручки ещё вычтет тот, кто считает путь домой своей пары; 0 — ничего, путь вычтен весь. None — пара своя. В запись не идёт.
    #[serde(skip)]
    pub home: Option<Decimal>,
}

/// Запрос на покупку или продажу.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeRequest {
    pub venue: VenueId,
    pub asset: Asset,
    pub side: Side,
    /// Количество монет.
    pub qty: Decimal,
    /// Худшая допустимая средняя цена: для биржи — цена лимитного ордера,
    /// для DEX — из неё считается минимально допустимый результат свопа. Решение 770: в валюте пары (px.rs).
    pub worst_price: OwnPx,
    /// Идентификатор сделки ядра, для связи с журналом.
    pub deal_id: String,
    /// DEX: маршрут из котировки — адаптер перепроверяет его (eth_call) перед отправкой. Биржа — None.
    pub route: Option<DexRoute>,
    /// Решение 177: продажа ВЫХОДА из позиции — монета уже куплена и продаётся (авто-продажа сделки, застрявшая монета,
    /// «Продать сейчас», «Продать и перегнать», «Продать» в «Балансах»). Ставит ядро (core/trade_ops.rs), адаптер не
    /// угадывает. DEX: расхождение локального расчёта с квотером — не отказ, а продажа по выходу квотера (ответ сети),
    /// минимум и худшая цена — от него. false — покупка, вход в сделку, циклы DEX ↔ DEX, сухая сделка: как раньше.
    #[serde(default)]
    pub exit_position: bool,
    /// Решение 247 (Тигран 10.11: согласовано): продажа DEX — пере-замер выхода при откате пробы по minOut (Remeasure).
    /// None — пере-замера нет (покупки, сухая сделка, предпроверка, «Продать» в «Балансах»): откат — ошибка, как раньше.
    /// t78 (дополнение 10.11): у первой продажи сделки — есть (граница «итог ≥ 0»; t81 — core/remeasure.rs PROFITABLE_OPEN).
    #[serde(default)]
    pub remeasure: Option<Remeasure>,
    /// Решение 770: в какой паре торговать.
    #[serde(default, skip_serializing_if = "Cash::is_base")]
    pub cash: Cash,
    /// Решение 770: свой ID ордера, выданный ядром до отправки (только обмен валют). None — ID даёт адаптер, как раньше.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
}

impl TradeRequest {
    /// Решение 770 (критик П4.3, П1): итог прежнего ордера сделки отдаётся новому запросу, но валюта выручки — та, которой заплатил тот ордер: бот мог успеть
    /// выбрать другую. Принимает: записанное поручение. Возвращает: этот же запрос с валютой поручения. Ошибок нет.
    pub fn paid_as(mut self, order: &TradeRequest) -> TradeRequest {
        self.cash = order.cash.clone();
        self
    }
}

/// Решение 247: условия пере-замера продажи DEX (ставит ядро — core/remeasure.rs). Адаптер после отката пробы по
/// minOut симулирует ту же продажу на текущем блоке с наименьшим допустимым minOut и берёт реальный выход R; граница
/// выхода — наименьшее из R и выхода модели при налоге, наблюдённом в сети (`tax_seen_pct`; пересчёт пропорционально
/// входу — нижняя граница выхода: выход пула вогнут по входу); minOut = граница × (1 − exec.dex_slippage_pct).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Remeasure {
    /// Наименьший выход продажи (расчётная монета площадки, валюта котировки), при котором держится порог убытка, по которому ядро решило
    /// продать; у кнопки человека — 0 (решение 235). Граница выхода ниже — повтора нет.
    pub floor: Decimal,
    /// Налог перевода монеты, наблюдённый в сети в этой сделке, % (недостача зачисления вывода: отправлено минус
    /// комиссия вывода из ответа биржи, если она в монете, иначе вся недостача). None — не наблюдался.
    #[serde(default)]
    pub tax_seen_pct: Option<Decimal>,
    /// t81 (дополнение к 247 п. Г, Тигран 10.11: согласовано): да — продажу можно исполнить любым исполнителем DEX
    /// (агрегатор, если адаптер так настроен и его маршрут лучше, — без пере-замера; свой сборщик — с ним). Ставит ядро
    /// только на путях, где пере-замер добавил t78 (core/remeasure.rs PROFITABLE_OPEN). Нет — только свой сборщик.
    #[serde(default)]
    pub any_executor: bool,
    /// Решение 751: цена порога биржи — дешевле неё лимит продажи по самому полному стакану не ставится (при ней убыток равен
    /// порогу). Ставит ядро (core/remeasure.rs of_at) и только когда котировка порог прошла; None — порога нет (кнопка, вложенное
    /// 0), не прошла или DEX. Адаптеры не читают — кроме показанной цены (shown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Decimal>,
    /// Решение 770: `limit` — цена, дешевле которой человек продавать не соглашался (кнопка по показанной цене, core/shown_net.rs). Не второе поле с ценой: порога биржи у такой продажи нет, а запрос
    /// копируется в кадрах продажи сотни раз, и лишние байты углубляли её стек.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shown: bool,
}

impl Remeasure {
    /// Решение 770: наименьший выход и цена порога посчитаны в валюте сети, а площадка сверяет их в своей — перевод один раз, перед ордером (core/sell.rs).
    /// Принимает: сколько валюты сети стоит единица её валюты, больше нуля. Ошибок нет.
    pub fn paid_in(mut self, rate: Decimal) -> Remeasure {
        if rate != Decimal::ONE {
            self.floor /= rate;
            self.limit = self.limit.map(|p| p / rate);
        }
        self
    }

    /// Решение 770: цена, на которую согласился человек: ниже неё не ставится ни худшая цена ордера DEX, ни minOut после пере-замера. None — такого предела нет. Ошибок нет.
    pub fn least(&self) -> Option<Decimal> {
        self.limit.filter(|_| self.shown)
    }
}

/// Итоговое состояние исполнения.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TradeStatus {
    Filled,
    PartiallyFilled,
    NotFilled,
}

/// Фактический результат покупки или продажи.
/// Решение 219: комиссия — СПИСОК частей (любое число монет: Bitget BGB + монета, Gate GT + монета, сделки ордера в
/// разных монетах). Старые записи (одна комиссия: поля fee и fee_asset) читаются — `TradeResultRaw` ниже.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "TradeResultRaw")]
pub struct TradeResult {
    pub request: TradeRequest,
    pub status: TradeStatus,
    pub filled_qty: Decimal,
    pub avg_price: Decimal,
    /// Фактическая комиссия по монетам (у DEX — газ в нативной монете сети, подробности в chain). Пусто — комиссии нет.
    pub fees: Vec<Fee>,
    /// Идентификатор ордера на бирже или хеш транзакции свопа.
    pub venue_ref: String,
    /// DEX: транзакция в сети (каналы, блок, газ). Биржа — None.
    pub chain: Option<ChainTx>,
    pub finished_at: DateTime<Utc>,
    /// Кто исполнил своп DEX (решение 121, часть B7) — текст для журнала и хронологии сделки: «свой сборщик: прямой /
    /// умный / бандл» или «KyberSwap»; решение 177 — через «; » пометка исполнения («… — продажа по квотеру»). Ядро его
    /// не разбирает, только показывает. Биржа — None.
    #[serde(default)]
    pub executor: Option<String>,
}

impl TradeResult {
    /// Что делает: сколько комиссии взято в этой монете (сумма частей с тем же тикером).
    /// Принимает: тикер. Возвращает: сумму (0 — в этой монете не брали). Ошибок нет.
    pub fn fee_in(&self, asset: &str) -> Decimal {
        self.fees
            .iter()
            .filter(|f| f.asset == asset)
            .map(|f| f.amount)
            .sum()
    }
}

/// Вид записи TradeResult при чтении (сделки в БД, JSON): новый формат — `fees`; старый (до решения 219) — одна
/// комиссия `fee` + `fee_asset`. Пишется всегда новый формат (derive Serialize у TradeResult).
#[derive(Deserialize)]
struct TradeResultRaw {
    request: TradeRequest,
    status: TradeStatus,
    filled_qty: Decimal,
    avg_price: Decimal,
    #[serde(default)]
    fees: Option<Vec<Fee>>,
    #[serde(default)]
    fee: Option<Decimal>,
    #[serde(default)]
    fee_asset: Option<String>,
    venue_ref: String,
    chain: Option<ChainTx>,
    finished_at: DateTime<Utc>,
    #[serde(default)]
    executor: Option<String>,
}

impl From<TradeResultRaw> for TradeResult {
    /// Старая запись: fee + fee_asset → список из одной части (ноль — пусто). Ошибок нет.
    fn from(r: TradeResultRaw) -> Self {
        let fees = r.fees.unwrap_or_else(|| {
            Fee::single(r.fee.unwrap_or_default(), r.fee_asset.unwrap_or_default())
        });
        TradeResult {
            request: r.request,
            status: r.status,
            filled_qty: r.filled_qty,
            avg_price: r.avg_price,
            fees,
            venue_ref: r.venue_ref,
            chain: r.chain,
            finished_at: r.finished_at,
            executor: r.executor,
        }
    }
}
