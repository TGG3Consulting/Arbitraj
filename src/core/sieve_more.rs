//! Файл: core/sieve_more.rs
//! Что делает: решение 602 (t159 рев.1) — усиленный отсев кандидата, которого отсев 372 пропустил: тот же верх прибыли
//! (sieve.rs), но ещё с наименьшим газом обмена DEX и ветвью доли закрытия (size_upper.rs). Отсекает, только если
//! доказано, что ни один объём не проходит порог USDT или порог %. Действует ТОЛЬКО при size.bound_mode = search и
//! sieve.audit_share > 0 (Р5 критики: это единственное место, где ошибка верха отнимает сделку, — нужен живой контроль);
//! и достаточной записи (size_ready.rs); иначе — прежний ответ. В режиме record такой кандидат только считается (sieve_more, size_topup.rs).
//! Кто вызывает: core/sieve.rs (check — последним), core/size_live.rs (verdict).
//! От чего зависит: core/{size_upper, gas_low, size_mode, size_ready, sieve_side}.rs.
//! Настройки: size.bound_mode, sieve.audit_share (через size_mode.rs).

use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::gateway::rate_bound::DexBound;

use super::bound::Bound;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::sieve::Sieve;
use super::sieve_side::Got;
use super::size_upper::Upper;

/// Что делает: усиленная проверка (см. шапку). Принимает: ядро, контекст, границу 372, стороны, пороги (USDT, %),
/// данные строки отсева. Возвращает: Cut — доказано, что сделки нет; иначе Pass. Ошибок нет: верх не посчитать — Pass.
pub(super) fn check(
    core: &Core,
    cx: &DirCtx,
    bound: Bound,
    (a, b): (&Got, &Got),
    (min_usd, min_pct): (Decimal, Decimal),
    mut data: Value,
) -> Sieve {
    let on = super::size_mode::sieve_on(&core.inner.deps.settings);
    if !on || super::size_bound_rec::excluded(&cx.dir) {
        return Sieve::Pass;
    }
    let usd = |v, x: &DexBound| super::gas_low::usd(core, cx, v, x.gas);
    let (sell, kinds, gas) = match (a, b) {
        (Got::Dex(x), _) => (Some(false), x.kinds.clone(), usd(&cx.dir.buy_on, x)),
        (_, Got::Dex(x)) => (Some(true), x.kinds.clone(), usd(&cx.dir.sell_on, x)),
        _ => (None, vec!["book"], Decimal::ZERO),
    };
    // Сверок (и живого отсева) на эти виды пулов мало или было нарушение — не отсекать (причина — в сводке, size_ready.rs).
    let rule = super::size_mode::rule(&core.inner.deps.settings);
    let way = super::size_bound_rec::way(sell);
    if rule.is_none_or(|r| super::size_ready::lack_sieve(&r, way, &kinds).is_some()) {
        return Sieve::Pass;
    }
    let Some((why, by)) = verdict(bound, cx, gas, (min_usd, min_pct)) else {
        return Sieve::Pass;
    };
    super::sieve_log::bump("sieve_more");
    data["by"] = json!(by);
    data["more"] = json!({ "gas": gas, "closure_share": cx.closure_share });
    let reason = format!(
        "усиленный отсев по границе: {why}; A: {}; B: {}",
        a.describe(),
        b.describe()
    );
    Sieve::Cut { reason, data }
}

/// Что делает: доказательство «ни один объём не проходит пороги» с газом и долей закрытия. Принимает: границу 372,
/// контекст, газ (валюта сети), пороги. Возвращает: (текст, «usd» / «pct»); None — не доказано. Ошибок нет.
pub fn verdict(
    bound: Bound,
    cx: &DirCtx,
    gas: Decimal,
    (min_usd, min_pct): (Decimal, Decimal),
) -> Option<(String, &'static str)> {
    let up = Upper::new(bound, cx, gas)?;
    let top = up.max(Decimal::ZERO, up.q_hi()?, Some(min_pct))?;
    if !top.fails(min_usd) {
        return None;
    }
    let r = |v: Decimal| v.round_dp(6).normalize();
    let with = format!(
        "газ обмена {}, доля закрытия {}",
        r(gas),
        cx.closure_share.map_or("нет".into(), |d| r(d).to_string())
    );
    Some(if top.u < min_usd {
        let (u, q) = (r(top.u), r(top.q));
        (
            format!("прибыль не больше {u} (на {q} монет) < порога {min_usd} ({with})"),
            "usd",
        )
    } else {
        (
            format!("прибыль ниже порога {min_pct}% на любом объёме ({with})"),
            "pct",
        )
    })
}
