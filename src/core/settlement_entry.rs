//! Файл: core/settlement_entry.rs.
//! Что делает: сравнивает размеры при реальной конверсии и передаёт лучший чистый результат общему исполнителю.
//! Кто вызывает: штатный расчёт кандидата и предпроверка.
//! От чего зависит: та же сетка поиска, резерв, правила пары и пороги прибыли.
//! Финал сверх бюджета (книга сдвинулась за подбор) — один пересчёт на уменьшенный объём (final_fit), как profit.rs final_budgeted.
//! Отказ порогов — с числами (thresholds). План из модели — settlement_max::calc_of.
//! Настройки: money.*, size.*, ограничения исходной биржи.
use super::{
    costs::Calc,
    dirctx::DirCtx,
    dry::Mode,
    engine::{Core, rd},
    settlement_model::{self, Model},
    size::{Curve, Fail, Point},
    types::{Direction, Side},
};
use rust_decimal::Decimal;

struct CashCurve<'a> {
    core: &'a Core,
    dir: &'a Direction,
    /// Пределы предпроверки (коридор цены, предел продажи); None — расчёт кандидата.
    lim: Option<&'a super::settlement_limits::Limits>,
}
#[async_trait::async_trait]
impl Curve for CashCurve<'_> {
    type Data = Model;
    async fn at(&mut self, qty: Decimal) -> Result<Point<Model>, Fail> {
        let p = settlement_model::point_in(self.core, self.dir, qty, self.lim).await?;
        Ok(Point {
            qty,
            invested: p.capital_quote,
            arrive: p.credited_target,
            profit: p.profit_quote,
            data: p,
        })
    }
    fn pct(x: &Model) -> Option<Decimal> {
        x.profit_quote
            .checked_div(x.invested_quote)?
            .checked_mul(Decimal::ONE_HUNDRED)
    }
    fn pct_base(x: &Model) -> Option<Decimal> {
        Some(x.invested_quote)
    }
}

/// Что делает: пороги решения о сделке круга — списание (capital_quote) не больше предела `cap`, прибыль больше 0, не
/// меньше money.min_profit_usd, процент не меньше money.min_profit_pct. Принимает: ядро, модель, предел списания.
/// Ошибки: текст с прежним началом и числами — какая часть не прошла (живой бот 29.11.2026, VVV bingx → base_dex: в
/// записи core.precheck не было видно, бюджет это или порог).
pub(super) fn thresholds(core: &Core, m: &Model, cap: Decimal) -> Result<(), String> {
    let (usd, pct) = super::venue_dir::thresholds(
        &core.inner.deps.settings,
        super::venue_dir::of(core, &m.direction),
    )?;
    let got = CashCurve::pct(m);
    let mut why = Vec::new();
    if m.capital_quote > cap {
        why.push(format!(
            "списание {} больше предела {}",
            m.capital_quote.round_dp(4),
            cap.round_dp(4)
        ));
    }
    if m.profit_quote <= Decimal::ZERO || m.profit_quote < usd {
        why.push(format!(
            "прибыль {} ниже порога {usd} (money.min_profit_usd)",
            m.profit_quote.round_dp(4)
        ));
    }
    match got {
        Some(x) if x < pct => why.push(format!(
            "прибыль {}% ниже порога {pct}% (money.min_profit_pct)",
            x.round_dp(4)
        )),
        None => why.push("процент прибыли не вычисляется".into()),
        _ => {}
    }
    if why.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Расчёт с конверсией и всеми расходами не проходит бюджет или порог чистой прибыли: {} (объём {}, \
         вложено {}, выручка {}, прочие расходы {}, запас {})",
        why.join("; "),
        m.buy.qty.normalize(),
        m.invested_quote.round_dp(4),
        m.proceeds_quote.round_dp(4),
        m.other_costs_quote.round_dp(4),
        m.reserve_quote.round_dp(4)
    ))
}

pub(super) async fn decide(
    core: &Core,
    d: &Direction,
    mode: &Mode,
    cap: Option<Decimal>,
    from: Option<std::time::Instant>,
    pre: Option<Box<DirCtx>>,
) -> Result<Calc, String> {
    let mut cx = DirCtx::for_settlement(core, d)?;
    // Дополнение к аудиту 28.11.2026: пределы предпроверки (коридор цены биржи, предел продажи по симуляции) — из её
    // контекста (price_band::context, precheck_dex_cut::replan, refit::plan) в контекст и в модель каждого объёма.
    let lim = pre.as_deref().map(super::settlement_limits::Limits::of);
    if let Some(l) = &lim {
        l.apply(&mut cx);
    }
    let market = super::settlement_market::Market::direction(core, d)?;
    let cex = &market.cex;
    if market.cex_symbol() == super::venue_ticker::ticker_on(core, &d.asset, cex) {
        return Err("Целевой и расчётный активы имеют одинаковый тикер биржи".into());
    }
    // Лимиты сделки заданы в валюте учёта. Оценка начального размера берётся с той же биржи в её котируемой валюте.
    let ticker = super::venue_ticker::ticker_on(core, &d.asset, cex);
    let price = crate::market_rd!(core.inner.market)
        .best(cex, &ticker, Side::Buy)
        .filter(|v| *v > Decimal::ZERO)
        .ok_or("Нет цены целевой монеты на исходной бирже")?;
    let budget = super::limits::budget(core, &cx, mode).await?;
    let budget = cap.map_or(budget, |c| budget.min(c));
    let mut params = super::size_params::params(core, &cx, budget, price, None)?;
    let min =
        super::venue_dir::thresholds(&core.inner.deps.settings, super::venue_dir::of(core, d))?;
    super::size_extra::apply(&core.inner.deps.settings, &mut params, min, from);
    let mut curve = CashCurve {
        core,
        dir: d,
        lim: lim.as_ref(),
    };
    let found = Box::pin(super::size_search::search(&mut curve, &params))
        .await
        .map_err(|e| e.to_string())?;
    let m = final_fit(
        core,
        &cx,
        d,
        found.choice.qty,
        budget,
        params.step,
        lim.as_ref(),
    )
    .await?;
    thresholds(core, &m, budget)?;
    let mut choice = found.choice;
    choice.why = format!(
        "{} объёмов по полной книге конверсии и целевой сделки",
        choice.evals
    );
    choice.profit = m.profit_quote;
    choice.settlement = Some(Box::new(market));
    let mut c = super::settlement_max::calc_of(m, &cx)?;
    c.size = Some(choice);
    Ok(c)
}

/// Что делает: финальная котировка круга на выбранном объёме; списание по ней больше бюджета (книга исходной биржи
/// сдвинулась за время подбора) — один пересчёт на объём, уменьшенный пропорционально до шага, как у обычной сделки
/// (profit.rs final_budgeted). Принимает: ядро, контекст круга, направление, объём, бюджет, шаг, пределы предпроверки.
/// Возвращает: модель (бюджет и пороги проверяет вызывающий — thresholds). Ошибки: текст модели и сетки шага.
async fn final_fit(
    core: &Core,
    cx: &DirCtx,
    d: &Direction,
    qty: Decimal,
    budget: Decimal,
    step: Decimal,
    lim: Option<&super::settlement_limits::Limits>,
) -> Result<Model, String> {
    let eval = |q: Decimal| {
        crate::gateway::quote_stage::final_scope(settlement_model::evaluate_in(core, d, q, lim))
    };
    let m = eval(qty).await?;
    if m.capital_quote <= budget || step <= Decimal::ZERO || m.capital_quote <= Decimal::ZERO {
        return Ok(m);
    }
    let q = super::size_unit_grid::floor_buy(cx, qty * budget / m.capital_quote, step)?;
    if q <= Decimal::ZERO || q >= qty {
        return Ok(m);
    }
    eval(q).await
}
