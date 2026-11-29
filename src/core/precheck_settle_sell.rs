//! Файл: core/precheck_settle_sell.rs
//! Что делает: сторона продажи DEX денежного круга в предпроверке (дополнение арбитра к аудиту ядра Base, 28.11.2026) —
//! так же, как precheck_dex_sell.rs у обычной сделки BSC (решения 234, 380):
//! - симуляция продажи (контракт dex_presell) прошла — сверка с ценой и объёмом плана и с книгой конверсии на бирже
//!   (как раньше); строка core.precheck и квитанция предпроверки (время расчёта и ответа адаптера);
//! - пополнить кошелёк в симуляции на весь объём нечем (PresellOutcome::Short) — план пересчитывается на объём продажи
//!   не больше проверяемого (precheck_dex_cut::replan — для круга его контекст, settlement_limits.rs) и симулируется
//!   снова на точном новом объёме; второй раз мало — отказ. Раньше — сразу отказ причиной адаптера;
//! - адаптер симуляцию не умеет (NotApplicable) — строка core.precheck и сделка по котировке, как у BSC. Раньше — отказ.
//!
//! Кто вызывает: core/precheck_sell.rs (план с денежным кругом: Calc.size.settlement).
//! От чего зависит: precheck_sell.rs (запрос продажи), precheck_dex_sell.rs (журнал core.precheck), precheck_dex_cut.rs
//! (пересчёт, note, mark), settlement.rs (sell_within), settlement_market.rs (ensure), dex_account.rs.
//! Настройки: нет своих (через адаптер — exec.dex_slippage_pct и др.).

use rust_decimal::Decimal;

use crate::core::types::{DexPresell, Direction, PresellOutcome, PresellShort};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::costs::Calc;
use super::engine::Core;

/// Что делать с ответом адаптера на симуляцию продажи — как precheck_dex_sell.rs у BSC.
#[derive(Debug, PartialEq)]
pub(super) enum Next {
    /// Симуляция прошла — сверка с планом и книгой конверсии.
    Sim(Box<DexPresell>),
    /// Пополнить кошелёк на весь объём нечем — пересчёт на проверяемый объём (решение 380).
    Short(PresellShort),
    /// Адаптер симуляцию не умеет (NotApplicable) — журнал и сделка по котировке (причина).
    Skip(String),
    /// Отказ симуляции — сделки нет (текст отказа).
    Fail(String),
}

/// Что делает: разбор ответа адаптера. Принимает: ответ dex_presell, площадку продажи (для текста). Ошибок нет.
pub(super) fn next(r: GatewayResult<PresellOutcome>, venue: &str) -> Next {
    match r {
        Ok(PresellOutcome::Done(x)) => Next::Sim(x),
        Ok(PresellOutcome::Short(s)) => Next::Short(s),
        Err(e) if e.code == ErrorCode::NotApplicable => Next::Skip(e.message),
        Err(e) => Next::Fail(format!(
            "продажа на {venue} не пройдёт: {} ({:?})",
            e.message, e.code
        )),
    }
}

/// Итог одной симуляции: план прошёл (или симуляция неприменима) / пополнить нечем.
enum Once {
    Done(Calc),
    Short(Calc, PresellShort),
}

/// Что делает: проверка продажи DEX плана круга с пересчётом на проверяемый объём (решение 380). Принимает: ядро,
/// направление, план, место квитанции. Возвращает: план для сделки. Ошибки: текст отказа.
pub(super) async fn check(
    core: &Core,
    d: &Direction,
    plan: Calc,
    receipt: &mut Option<String>,
) -> Result<Calc, String> {
    let (plan, short) = match Box::pin(once(core, d, plan, receipt)).await? {
        Once::Done(c) => return Ok(c),
        Once::Short(plan, short) => (plan, short),
    };
    let fail = |why: &str| format!("продажа на {} не пройдёт: {why} (NoRoute)", d.sell_on.0);
    if !cuttable(&short) {
        return Err(fail(&short.why));
    }
    let cut = match Box::pin(super::precheck_dex_cut::replan(core, d, &plan, &short)).await {
        Ok(c) => c,
        Err(e) => {
            super::presell_seen::record(core, d, &plan, &short, None).await;
            return Err(fail(&format!("{}; {e}", short.why)));
        }
    };
    let cut_qty = cut.sell_qty;
    match Box::pin(once(core, d, cut, receipt)).await? {
        Once::Done(mut c) => {
            let unit = super::precheck_dex_cut::unit(core, &plan);
            let text = super::precheck_dex_cut::note(&plan, &short, cut_qty, &unit);
            super::precheck_dex_cut::mark(&mut c, &plan, &short, &unit);
            super::precheck_dex_sell::log(core, d, text).await;
            super::presell_seen::record(core, d, &plan, &short, Some(&c)).await;
            Ok(c)
        }
        Once::Short(_, again) => {
            super::presell_seen::record(core, d, &plan, &short, None).await;
            Err(fail(&format!(
                "{}; после пересчёта на {} монет (проверяемо {}) пополнить снова нечем: {}",
                short.why,
                cut_qty.normalize(),
                short.fundable.normalize(),
                again.why
            )))
        }
    }
}

/// Что делает: пересчитывать ли на проверяемый объём: есть чем проверить (fundable > 0), как у BSC. Ошибок нет.
pub(super) fn cuttable(short: &PresellShort) -> bool {
    short.fundable > Decimal::ZERO
}

/// Что делает: одна симуляция продажи на объёме плана и сверка с книгой конверсии. Принимает: ядро, направление, план,
/// место квитанции. Возвращает: Once. Ошибки: план без рынка круга, отказ симуляции, сверка не сошлась.
async fn once(
    core: &Core,
    d: &Direction,
    plan: Calc,
    receipt: &mut Option<String>,
) -> Result<Once, String> {
    let m = plan
        .size
        .as_ref()
        .and_then(|s| s.settlement.as_deref())
        .cloned()
        .ok_or("план денежного круга без рынка конверсии")?;
    let req = super::precheck_sell::request(core, d, &plan)?;
    let gw = super::dex_account::venue_dir(&core.inner.deps, d, &d.sell_on).await?;
    let result = gw.dex_presell(&req).await;
    let trace = format!(
        "Предпроверка продажи DEX (денежный круг): расчёт {}, ответ адаптера {}",
        plan.at.to_rfc3339(),
        chrono::Utc::now().to_rfc3339()
    );
    let actual = match next(result, &d.sell_on.0) {
        Next::Sim(x) => x,
        Next::Short(s) => return Ok(Once::Short(plan, s)),
        Next::Skip(why) => {
            let text = format!("симуляция продажи до покупки не выполнена: {why}; {trace}");
            super::precheck_dex_sell::log(core, d, text).await;
            *receipt = Some(trace);
            return Ok(Once::Done(plan));
        }
        Next::Fail(why) => return Err(why),
    };
    m.ensure(core)?;
    let floor = req
        .qty
        .checked_mul(req.worst_price)
        .ok_or("Лимит продажи вне диапазона")?;
    if actual.coins != req.qty || actual.out < floor {
        return Err("Симуляция DEX не покрывает исходную цену или объём конверсии".into());
    }
    let converted = super::settlement::sell_within(core, &m, actual.out).await?;
    if converted.net_quote < plan.proceeds {
        return Err("Симуляция и книга конверсии не подтверждают выручку плана".into());
    }
    let text = format!(
        "симуляция продажи до покупки (денежный круг): продажа {} монет, выход {} {}, после конверсии {} {}; {trace}",
        actual.coins.normalize(),
        actual.out.normalize(),
        m.asset.ticker,
        converted.net_quote.normalize(),
        m.quote
    );
    super::precheck_dex_sell::log(core, d, text).await;
    *receipt = Some(trace);
    Ok(Once::Done(plan))
}

#[cfg(test)]
#[path = "precheck_settle_sell_tests.rs"]
mod tests;
