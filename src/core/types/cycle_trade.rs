//! Файл: core/types/cycle_trade.rs
//! Что делает: типы ИСПОЛНЕНИЯ цикла DEX ↔ DEX (решение 124; направление — решение 85): расчёт цикла на заданный вход
//! (для подбора размера ядром — core/cycle_plan.rs), запрос сделки цикла (вход и граница minOut ядра) и её итог (факт
//! свопа и курсы для учёта в USDT). Сам цикл — DexCycle (сигнал, core/types/dex_cycle.rs): маршрут по пулам; адаптер
//! пересобирает его по своему реестру и свежему состоянию пулов.
//! Кто вызывает: ядро (core/cycle_plan.rs, core/cycle_deal.rs, core/cycle_watch.rs), адаптер DEX (Venue::dex_cycle_quote,
//! Venue::dex_cycle_trade, Venue::dex_dry_cycle), api/dex_dry.rs.
//! От чего зависит: core/types/{dex_cycle, trade}.rs, rust_decimal, serde.
//! Настройки: нет.
//!
//! Решение 566 (стык этапа 0): необязательные поля займа — CycleQuote.loan_fee_base / loan_cap, CycleTradeResult.loan_fee
//! / lender; у режима кошелька — 0 и None и в JSON не пишутся (записи и ответы байт в байт прежние). Заполняет адаптер
//! с этапа 6 (dexdex/6-flash-exec).
//!
//! Это стык: менять только через запрос на изменение стыка (docs/AGENTS.md).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::dex_cycle::DexCycle;
use super::market::VenueId;
use super::trade::TradeResult;

/// Расчёт цикла на один вход (базовая монета) по состоянию пулов в памяти адаптера. Все суммы — в базовой монете,
/// затраты BNB — отдельно и переведённые в базовую (курс из графа, как у сигнала).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CycleQuote {
    /// Вход цикла (базовая монета).
    pub input: Decimal,
    /// Ожидаемый выход (комиссии пулов, крючки, проскальзывание уже внутри).
    pub output: Decimal,
    /// Затраты в BNB: газ свопов + газ разрешения (если его нет у кошелька) + чаевые канала.
    pub cost_bnb: Decimal,
    /// Те же затраты в базовой монете.
    pub cost_base: Decimal,
    /// Чистая прибыль в базовой = выход − вход − cost_base.
    pub net_base: Decimal,
    /// Курс: USDT за 1 базовой (базовая USDT — 1).
    pub base_usdt: Decimal,
    /// Курс: USDT за 1 BNB (газ в учёте сделки).
    pub bnb_usdt: Decimal,
    /// Свободно базовой монеты у кошелька — только если просили (with_wallet), иначе None.
    pub wallet_base: Option<Decimal>,
    /// Форма исполнения: «исполнитель 0x…» или «бандл свопов».
    pub form: String,
    /// Решение 566: комиссия займа в базовой монете (режим займа); 0 — режим кошелька.
    #[serde(default, skip_serializing_if = "Decimal::is_zero")]
    pub loan_fee_base: Decimal,
    /// Решение 566: сколько базовой монеты можно занять у выбранного кредитора сейчас (потолок входа режима займа);
    /// None — режим кошелька.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loan_cap: Option<Decimal>,
    /// Решение 603: пределы («доступно») всех принятых кредиторов по книге займа — на них комиссия меняется скачком:
    /// изломы входа подбора; пусто — режим кошелька. В JSON не пишется.
    #[serde(skip)]
    pub loan_limits: Vec<Decimal>,
    /// Решение 603: можно ли доказывать верх цикла по секущим (адаптер); None — нет. В JSON не пишется.
    #[serde(skip)]
    pub proof: Option<CycleProof>,
}

/// Решение 603: выход цикла вогнут и не убывает по входу; расчёт отстаёт от вещественной модели не больше чем на slack.
#[derive(Debug, Clone, PartialEq)]
pub struct CycleProof {
    /// Допуск, базовая монета.
    pub slack: Decimal,
    /// Отпечаток состояний пулов цикла: секущие — только по точкам с одним отпечатком.
    pub stamp: u64,
    /// Виды пулов цикла (для счётчиков сверки).
    pub kinds: Vec<&'static str>,
}

/// Запрос сделки цикла: вход и граница выхода, посчитанные ядром (core/cycle_plan.rs).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CycleTradeRequest {
    pub venue: VenueId,
    /// Идентификатор сделки ядра (журнал).
    pub deal_id: String,
    /// Цикл из сигнала (маршрут по пулам, базовая монета).
    pub cycle: DexCycle,
    /// Вход цикла, базовая монета.
    pub input: Decimal,
    /// Наименьший допустимый выход, базовая монета: вход + затраты + порог прибыли (не ниже ожидаемого × (1 − допуск)).
    /// У исполнителя ArbExecutor — его minOut (контракт откатывает транзакцию, если вернулось меньше).
    pub min_out: Decimal,
}

/// Итог сделки цикла.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CycleTradeResult {
    /// Своп «базовая → базовая» в формате ядра: сторона Sell, qty = вход, avg_price = выход / вход, fee = газ BNB,
    /// chain — транзакция (бандл — сводно), executor — кто исполнил.
    pub trade: TradeResult,
    /// Вход и выход по факту (события Transfer базовой монеты кошелька), базовая монета.
    pub input: Decimal,
    pub output: Decimal,
    /// Курсы на момент сделки (из графа адаптера): USDT за 1 базовой и за 1 BNB.
    pub base_usdt: Decimal,
    pub bnb_usdt: Decimal,
    /// Решение 566: комиссия займа по факту, базовая монета; 0 — режим кошелька.
    #[serde(default, skip_serializing_if = "Decimal::is_zero")]
    pub loan_fee: Decimal,
    /// Решение 566: кредитор займа («вид адрес»); None — режим кошелька.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lender: Option<String>,
}
