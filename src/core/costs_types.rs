//! Файл: core/costs_types.rs
//! Что делает: типы полного расчёта направления (core/costs.rs): строка затрат и расчёт на объём — с тем, как
//! подобран объём (решение 66). Вынесены из costs.rs, чтобы файл расчёта оставался коротким. Calc::pick_note — выбор
//! исполнителя DEX из котировок (решение 123) для хронологии сделки (executor.rs). Решение 219: комиссия покупки в
//! котируемой монете по худшей цене (spend_fee) — часть списания spend_max; предел цены ордера под неё (order_cap).
//! Решение 262: худшая цена покупки плана (buy_worst) — лимит ордера покупки на бирже.
//! Решение 770: план денег (Calc::cash, CashPlan) — границы плана в валюте пары, из сырой котировки, и курсы расчёта; None — K нет, границы —
//! прежние поля.
//! Решение 358: sigma_check — сравнение σ запаса только для журнала (core/reserve_check.rs), на прибыль не влияет.
//! Кто вызывает: core/costs.rs (собирает), profit.rs, candidates.rs, executor.rs, partial.rs, интерфейс (JSON).
//! От чего зависит: core/types, core/size.rs (SizeChoice), core/reserve_check.rs (SigmaCheck).
//! Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::core::types::{Cost, CostKind, Direction, OwnPx, Quote, RouteStep, Unit, UnitPx};

use super::size::SizeChoice;

/// Этап строк «возврат USDT» расчёта (costs.rs; читают plan_costs.rs, precheck.rs, uncapped_replay_plan.rs, отчёт
/// «Итоги сделок» report/rows_text.rs — решение 257: одна строка на всех). Значение — ключ этапа в сохранённых планах
/// сделок: не меняется (возврат выручки идёт только в валюте учёта USDT — settlement::direct_return).
pub const RETURN_STAGE: &str = "возврат USDT";

/// Одна строка затрат расчёта.
#[derive(Debug, Clone, Serialize)]
pub struct CostLine {
    pub kind: CostKind,
    /// Где возникла: «A» (покупка), «перевод», «B» (продажа), «возврат USDT», «ядро» (запас r).
    pub stage: &'static str,
    pub amount: Decimal,
    pub asset: String,
    /// В USDT по живым ценам. None — только у затраты «в цене» без живой цены её валюты (показ;
    /// в итог она не входит — уже в средней цене котировки).
    pub usdt: Option<Decimal>,
    /// Уже в средней цене котировки — повторно не вычитается.
    pub in_price: bool,
    /// Затрата в монете: уменьшает количество (до продажи доходит меньше) — повторно не вычитается.
    pub in_qty: bool,
    /// Шаг маршрута обмена (решение 52): «USDT → BNB», «BNB → монета»; None — не шаг обмена.
    pub step: Option<RouteStep>,
}

/// Расчёт направления на объём.
#[derive(Debug, Clone, Serialize)]
pub struct Calc {
    pub direction: Direction,
    /// Единицы площадок на момент входа. Архивный пересчёт использует тот же коэффициент.
    #[serde(skip_serializing_if = "ordinary_units")]
    pub units_b_per_a: super::settlement_unit::UnitRatio,
    /// Количество вывода A до удержания комиссии вывода и до округления в атомы контракта.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer_sent_a: Option<Decimal>,
    /// Сколько покупаем на A.
    pub qty: Decimal,
    /// Сколько дойдёт до B.
    pub arrive: Decimal,
    /// Сколько продаём на B: приход вниз до шага пары биржи B (у DEX — весь приход).
    pub sell_qty: Decimal,
    pub buy_avg: Decimal,
    pub sell_avg: Decimal,
    /// Вложено: qty × buy_avg.
    pub invested: Decimal,
    /// Выручка: sell_qty × sell_avg (остаток меньше шага B в выручку не входит).
    pub proceeds: Decimal,
    pub costs: Vec<CostLine>,
    /// Затраты, вычитаемые из прибыли (не в цене и не в количестве), USDT.
    pub costs_usdt: Decimal,
    pub profit_usd: Decimal,
    pub profit_pct: Decimal,
    pub transit_s: Decimal,
    pub sigma: Decimal,
    /// Входы отдельной записи core.sigma_check. В план сделки не сериализуются.
    #[serde(skip)]
    pub sigma_check: Option<Box<super::reserve_check::Pending>>,
    /// Котировки — для худшей цены ордеров и маршрута DEX при исполнении.
    pub buy_quote: Quote,
    pub sell_quote: Quote,
    pub at: DateTime<Utc>,
    /// Наибольшее списание по бюджету (решение 66): qty × худшая цена покупки — лимитная цена биржи (столько
    /// замораживает ордер) или средняя DEX с допуском exec.dex_slippage_pct (больше обмен не возьмёт) — плюс
    /// spend_fee (решение 219). Не больше бюджета.
    pub spend_max: Decimal,
    /// Решение 262: худшая цена покупки плана (worst_a расчёта, costs.rs) — у биржи самый глубокий уровень стакана
    /// расчёта, нужный на qty (у DEX — средняя с допуском). По ней посчитан spend_max. Лимит ордера покупки на бирже —
    /// ровно она (executor.rs → trade_ops.rs, ТЗ «Покупка на A»: «с ценой не выше худшего уровня из плана»). Решение 770: здесь —
    /// в валюте сети; в ордер идёт own_buy_worst.
    pub buy_worst: UnitPx,
    /// Решение 392 (ревью t180, Б2): худшая цена покупки посчитана внутри прочитанного ценового коридора биржи A
    /// (DirCtx.band_a был). Только тогда отказ покупки PriceOutOfRange — «цена сдвинулась после чтения» и паузы
    /// направления нет (executor.rs buy_refusal_pauses); иначе — пауза, как до решения 392.
    pub buy_band: bool,
    /// Решение 219: торговая комиссия покупки, которую биржа берёт (и блокирует под ордер) в котируемой монете A, по
    /// худшей цене. Живой бот 08.11, MEXC 30004 «Insufficient position»: 76 из 78 отказов — объём подогнан ровно под
    /// свободный остаток (решение 103) без комиссии в USDT. Комиссия в монете или монетой скидки (paid_in) — 0.
    pub spend_fee: Decimal,
    /// Как подобран объём (решение 66): пределы, прибыль на бюджете, почему этот лучший. None — расчёт на заданный
    /// объём без подбора (partial.rs).
    pub size: Option<SizeChoice>,
    /// Решение 770: план денег. None — валюта одна: обмена и K нет.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cash: Option<Box<CashPlan>>,
}

/// Решение 770: план денег сделки, у которой валюта пары — не валюта сети.
#[derive(Debug, Clone, Serialize)]
pub struct CashPlan {
    pub own: OwnPlan,
    /// Маршрут возврата выручки (cash_route.rs attach). None — возврат не нужен или маршрута у плана нет.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<Box<super::cash_route::Route>>,
    /// Курсы, по которым посчитан план: по ним же считается всё, что идёт от плана (frozen.rs). В запись плана не входят.
    #[serde(skip)]
    pub unit: Unit,
}

/// Решение 770: границы плана в валюте пары — для ордера, брони и удержания.
#[derive(Debug, Clone, Serialize)]
pub struct OwnPlan {
    /// Худшая цена покупки (как Calc::buy_worst).
    pub buy_worst: OwnPx,
    /// Наибольшее списание (как Calc::spend_max).
    pub spend_max: Decimal,
    /// Комиссия покупки в валюте пары (как Calc::spend_fee).
    pub spend_fee: Decimal,
    /// Худшая цена продажи.
    pub sell_worst: OwnPx,
}

/// Что делает: комиссия покупки в котируемой монете по худшей цене (решение 219): затраты котировки покупки не «в
/// цене», в котируемой монете `quote` и не монетой скидки (paid_in), пересчитанные с средней цены на худшую
/// (комиссия биржи — доля суммы сделки: по худшей цене ордер может списать столько).
/// Принимает: котировку покупки, тикер котируемой монеты A, худшую цену. Возвращает: сумму ≥ 0. Ошибок нет.
pub fn quote_fee_at_worst(q: &Quote, quote: &str, worst: Decimal) -> Decimal {
    fee_at_worst(&q.costs, q.avg_price, quote, worst)
}

/// Решение 770: та же комиссия в валюте пары — по затратам и цене, как их назвала биржа. Принимает: котировку покупки, тикер валюты сети (пары,
/// если перевода не было), худшую цену в валюте пары. Ошибок нет.
pub fn own_fee_at_worst(q: &Quote, quote: &str, worst: OwnPx) -> Decimal {
    match &q.raw {
        Some(r) => fee_at_worst(&r.costs, r.avg_price, &r.cur, worst.get()),
        None => quote_fee_at_worst(q, quote, worst.get()),
    }
}

/// Счёт quote_fee_at_worst по числам. Ошибок нет.
fn fee_at_worst(costs: &[Cost], avg: Decimal, quote: &str, worst: Decimal) -> Decimal {
    let fee: Decimal = costs
        .iter()
        .filter(|c| !c.in_price && c.paid_in.is_none() && c.asset == quote)
        .map(|c| c.amount)
        .sum();
    if fee.is_zero() || avg.is_zero() || worst <= avg {
        return fee;
    }
    fee * worst / avg
}

/// Что делает: то же, что Calc::order_cap, по числам. Принимает: предел, списание плана, комиссию в котируемой монете.
/// Возвращает: cap × (spend_max − spend_fee) / spend_max; без комиссии или без списания — cap. Ошибок нет.
pub fn order_cap(cap: Decimal, spend_max: Decimal, spend_fee: Decimal) -> Decimal {
    if spend_fee.is_zero() || spend_max.is_zero() {
        return cap;
    }
    cap * (spend_max - spend_fee) / spend_max
}

fn ordinary_units(units: &super::settlement_unit::UnitRatio) -> bool {
    *units == super::settlement_unit::UnitRatio::IDENTITY
}

impl Calc {
    /// Решение 770: худшая цена покупки в валюте пары. Без плана денег валюта одна — прежнее поле. Ошибок нет.
    pub fn own_buy_worst(&self) -> OwnPx {
        self.cash.as_ref().map_or(OwnPx::new(self.buy_worst.get()), |p| p.own.buy_worst)
    }

    /// Решение 770: наибольшее списание в валюте пары (как own_buy_worst). Ошибок нет.
    pub fn own_spend_max(&self) -> Decimal {
        self.cash.as_ref().map_or(self.spend_max, |p| p.own.spend_max)
    }

    /// Решение 770: комиссия покупки в валюте пары (как own_buy_worst). Ошибок нет.
    pub fn own_spend_fee(&self) -> Decimal {
        self.cash.as_ref().map_or(self.spend_fee, |p| p.own.spend_fee)
    }

    /// Что делает: предел суммы ордера «количество × худшая цена» для проверки исполнителя (trade_ops::trade) при
    /// пределе списания `cap` (решение 219): из предела вычитается доля комиссии в котируемой монете — так ордер с
    /// комиссией не выходит за cap и при пересчитанной перед ордером худшей цене (комиссия растёт с ценой).
    /// Принимает: предел списания. Возвращает: cap × (spend_max − spend_fee) / spend_max; без комиссии — cap.
    /// Ошибок нет.
    pub fn order_cap(&self, cap: Decimal) -> Decimal {
        order_cap(cap, self.spend_max, self.spend_fee)
    }

    /// Решение 770: тикер валюты пары покупки и её цена в валюте сети. None — это одна валюта: переводить нечего. Ошибки: валюта вторая, а курса у плана
    /// нет — границы ордера в ней не посчитать.
    pub fn own_rate(&self) -> Result<Option<(&str, Decimal)>, String> {
        let d = &self.direction;
        let Some(money) = &self.cash else {
            return if d.buy_cash.is_base() { Ok(None) } else { Err(format!("{}: у плана нет курса валюты покупки", d.buy_on.0)) };
        };
        let no = |e: super::cash_unit::NoRate| e.to_string();
        let k = money.unit.ratio(&d.buy_on, &d.buy_cash).map_err(no)?;
        let name = money.unit.name(&d.buy_on, &d.buy_cash).map_err(no)?;
        Ok(k.map(|k| (name, k)))
    }

    /// Решение 770: order_cap в валюте пары — с ним сверяется ордер, его цена тоже в ней. Принимает: предел списания в валюте сети, свободно на счёте в
    /// валюте пары (None — не прочитано). Валюта одна — order_cap. Ошибки: как у own_rate — предела нет, ордер ставить нельзя.
    pub fn own_order_cap(&self, cap: Decimal, free: Option<Decimal>) -> Result<Decimal, String> {
        let Some((_, k)) = self.own_rate()? else { return Ok(self.order_cap(cap)) };
        let own = cap / k;
        Ok(order_cap(free.map_or(own, |f| own.min(f)), self.own_spend_max(), self.own_spend_fee()))
    }

    /// Выбор исполнителя DEX (решение 123, «лучший из двух»): тексты адаптера из обеих котировок — для хронологии
    /// сделки («; DEX покупка: KyberSwap … → свой»). Ядро текст не разбирает. Возвращает: строку (пусто — выбора не
    /// было). Ошибок нет.
    pub fn pick_note(&self) -> String {
        [("покупка", &self.buy_quote), ("продажа", &self.sell_quote)]
            .iter()
            .filter_map(|(side, q)| q.pick.as_ref().map(|p| format!("; DEX {side}: {p}")))
            .collect()
    }
}
