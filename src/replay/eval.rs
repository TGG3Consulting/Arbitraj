//! Файл: replay/eval.rs
//! Что делает: этап 7, один момент — пересчёт текущим кодом: ближайший записанный расчёт направления (calcs.rs),
//! стороны (биржа — стакан момента; DEX — только приблизительно, dex_side.rs), настройки на момент (settings_at.rs),
//! контекст и параметры (ctx.rs), подбор объёма size_search::search над costs::evaluate_with (size_curve.rs
//! SourceCurve, источник source.rs Offline) → нормализованная строка (row.rs) с категорией:
//! - exact — обе стороны биржи, стаканы момента записаны, все входы модели из записи (правил пары нет — ctx.rs);
//!   если найденный объём выбрал ВСЕ записанные уровни стакана эпизода (10), строка — no_input «глубина записи»;
//! - approx — есть сторона DEX (постоянная цена записанной котировки);
//! - no_input — чего-то нет (текст «нет входа: <что>»), ничем не подменяется.
//!
//! Кто вызывает: replay/run.rs.
//! От чего зависит: replay/{calcs,ctx,dex_side,moments,row,settings_at,source}.rs, core (size_search, size_curve,
//! card_max, plan_costs), settings/evm_profiles.rs (сеть площадки DEX).
//! Настройки: через ctx.rs.

use rust_decimal::Decimal;

use crate::core::plan_costs::PlanCosts;
use crate::core::size_curve::SourceCurve;
use crate::core::types::{OrderBook, Quote, Side};

use super::calcs::{CalcRec, Index};
use super::moments::{Feed, Moment};
use super::row::{self, APPROX, EXACT, NO_INPUT, Row};
use super::settings_at::SettingsAt;
use super::sides::{Got, fallback_kinds, kind_text, net_of, side};
use super::source::{Leg, Offline};

/// Что делает: строка по моменту (см. шапку). Принимает: момент, индекс записанных расчётов (calcs.rs Index),
/// настройки на момент.
/// Возвращает: Row. Ошибок нет — всё, чего нет, становится категорией no_input с причиной.
pub async fn one(m: &Moment, calcs: &Index<'_>, sa: &mut SettingsAt) -> Row {
    let d = &m.dir;
    let mut r = Row {
        id: m.id.clone(),
        net: net_of(m, sa.legacy()),
        dir: "?".into(),
        coin: d.asset.ticker.clone(),
        buy_on: d.buy_on.0.clone(),
        sell_on: d.sell_on.0.clone(),
        t: m.t.to_rfc3339(),
        category: NO_INPUT.into(),
        note: None,
        result: None,
        fail: None,
        rec_qty: None,
        rec_profit: None,
    };
    if let Feed::Ep { rec, .. } = &m.feed {
        (r.rec_qty, r.rec_profit) = (Some(row::num(rec.qty)), Some(row::num(rec.profit_usd)));
    }
    let Some(c) = calcs.nearest(d, m.t) else {
        r.dir = kind_text(fallback_kinds(m));
        r.note =
            Some("нет входа: записанного расчёта (Calc) направления не позже момента нет".into());
        return r;
    };
    let dex = (
        c.plan.buy_quote.route.is_some(),
        c.plan.sell_quote.route.is_some(),
    );
    r.dir = kind_text(Some(dex));
    match calc_row(m, c, dex, sa).await {
        Ok((cat, note, res, fail)) => {
            (r.category, r.note, r.result, r.fail) = (cat.into(), note, res, fail);
        }
        Err(e) => r.note = Some(format!("нет входа: {e}")),
    }
    r
}

/// Итог расчёта момента: категория, пометка, итог, причина отказа подбора.
type Done = (
    &'static str,
    Option<String>,
    Option<row::Res>,
    Option<String>,
);

/// Стороны, настройки, контекст, подбор. Ошибки: текст «чего нет».
async fn calc_row(
    m: &Moment,
    c: &CalcRec,
    dex: (bool, bool),
    sa: &mut SettingsAt,
) -> Result<Done, String> {
    if dex.0 && dex.1 {
        return Err("цикл DEX ↔ DEX — состояний пулов цикла в записи нет".into());
    }
    let d = &m.dir;
    let buy = side(m, false, dex.0)?;
    let sell = side(m, true, dex.1)?;
    let s = sa.at(m.t).await?;
    let (bb, sb) = (buy.as_book(), sell.as_book());
    let price = match (&buy, bb) {
        (_, Some(b)) => b
            .asks
            .first()
            .map(|l| l.price)
            .ok_or("в стакане покупки нет продавцов")?,
        (Got::Dex(p, _), None) => *p,
        _ => return Err("цены покупки нет".into()),
    };
    if sb.is_some_and(|b| b.bids.is_empty()) {
        return Err("в стакане продажи нет покупателей".into());
    }
    let p = super::ctx::prepare(&s, c, dex, (bb, sb), price)?;
    let leg = |g: &Got, side: Side, q: &Quote, qa: &str| -> Result<Leg, String> {
        match g {
            // Единственная копия стакана на точку: Leg владеет стаканом (source.rs).
            Got::Book(b) => Leg::book(d, (*b).clone(), side, q, qa),
            Got::Dex(price, _) => super::dex_side::approx(q, *price).map(|q| Leg::Dex(Box::new(q))),
        }
    };
    let pl = &c.plan;
    let src = Offline {
        buy: leg(&buy, Side::Buy, &pl.buy_quote, p.cx.quote[0].as_str())?,
        sell: leg(&sell, Side::Sell, &pl.sell_quote, p.cx.quote[1].as_str())?,
        plan: PlanCosts::new(&d.asset.ticker, &pl.costs, pl.arrive, pl.transfer_sent_a),
    };
    let mut curve = SourceCurve {
        cx: &p.cx,
        src: &src,
    };
    let found = crate::core::size_search::search(&mut curve, &p.params).await;
    let approx_note = [&buy, &sell].iter().find_map(|g| match g {
        Got::Dex(_, why) => Some(format!(
            "приблизительно: DEX — постоянная цена записанной котировки; {why}"
        )),
        _ => None,
    });
    let mut cat = if approx_note.is_some() { APPROX } else { EXACT };
    let mut note = approx_note;
    let found = match found {
        Ok(f) => f,
        Err(e) => return Ok((cat, note, None, Some(e.to_string()))),
    };
    let calc = found.best.data;
    // Стакан эпизода — только верхние уровни: объём, выбравший их все, мог быть больше при полном стакане.
    if matches!(m.feed, Feed::Ep { .. }) {
        let full = |b: Option<&OrderBook>, side: Side, q: Decimal| {
            b.is_some_and(|b| {
                let lv = if side == Side::Buy { &b.asks } else { &b.bids };
                q >= lv.iter().map(|l| l.qty).sum::<Decimal>()
            })
        };
        if full(bb, Side::Buy, calc.qty) || full(sb, Side::Sell, calc.sell_qty) {
            cat = NO_INPUT;
            note = Some("нет входа: объём выбрал все записанные уровни стакана эпизода (полной глубины в записи нет)".into());
        }
    }
    let passes = crate::core::card_max::passes(&calc, p.min_usd, p.min_pct);
    Ok((cat, note, Some(row::res(&calc, passes)), None))
}
