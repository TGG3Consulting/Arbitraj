//! Файл: core/relay_part.rs
//! Что делает: решение 528 (живая PWT 20261215043458007PWT: на KuCoin глубины хватало на 3195.37 из 4233.93 PWT,
//! котировка полной продажи отброшена целиком → «здесь — нет котировки» → перегон на DEX «+42.07» при вложенных
//! 286.93) — продажа ДОСТУПНОЙ части здесь:
//! • here — глубина здесь F_h (исполнимое количество котировки площадки, вниз до шага пары; у биржи без правил пары
//!   — части нет, «не вслепую»; часть — пыль по правилам пары — части нет) и котировка продажи F_h кошельком сделки;
//! • scoped / qty — предел количества продажи этой сделки на время решения: котировка сделки (trade_ops::deal_quote)
//!   и ордер продажи (sell.rs) берут min(F_h, deal.qty), пока deal.qty равно количеству на момент решения. После
//!   исполнения (fills::trade уменьшил deal.qty) предел не действует — остаток идёт прежним путём (Partial, решение 177;
//!   у кнопки — решение 235). deal.qty здесь не меняется: учёт только по факту биржи (И3).
//! Без предела (scoped(None, …)) — поведение байт в байт прежнее.
//! Кто вызывает: core/relay.rs, core/manual_relay.rs (here, scoped); core/trade_ops.rs, core/sell.rs,
//! core/sell_turn_fresh.rs (qty).
//! От чего зависит: шлюз (quote_fills), dex_account.rs, venue_ticker.rs, costs_quote.rs (floor_step), dust.rs
//! (below_order), sell_turn_fresh.rs (котировка-решение), tokio (task_local, как gateway/calc_meter.rs).
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::Side;
use crate::gateway::contract::VenueKind;

use super::deal::Deal;
use super::engine::{Core, rd};

/// Доступная часть продажи здесь.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Количество части F_h (вниз до шага пары).
    pub qty: Decimal,
    /// Выручка продажи части чистыми (в единице учёта, как deal_quote → settled).
    pub net: Decimal,
    /// Средняя цена котировки части.
    pub avg: Decimal,
}

/// Предел продажи: (сделка, её количество на момент решения, предел).
#[derive(Debug, Clone, PartialEq)]
pub struct Cap {
    id: String,
    q0: Decimal,
    cap: Decimal,
}

impl Cap {
    /// Предел части F_h. Ошибок нет.
    pub fn limit(&self) -> Decimal {
        self.cap
    }

    /// Предел части для сделки на момент решения. Принимает: сделку, количество части. Ошибок нет.
    pub fn of(deal: &Deal, cap: Decimal) -> Self {
        Cap {
            id: deal.id.clone(),
            q0: deal.qty,
            cap,
        }
    }
}

tokio::task_local! {
    static CAP: Cap;
}

/// Глубина здесь меньше количества сделки — часть и её котировка. Принимает: ядро, сделку. Возвращает: Part; None —
/// глубины хватает на всё, глубины нет, нет правил пары биржи, часть — пыль, котировки части нет. Ошибок нет.
pub fn here<'a>(
    core: &'a Core,
    deal: &'a Deal,
) -> Pin<Box<dyn Future<Output = Option<Part>> + Send + 'a>> {
    // Будущее в куче, собирается вне кадра вызывающего (стек CI core_manual_sell_235).
    Box::pin(here_in(core, deal))
}

/// Решение 528 (Б1): «здесь» на количестве s — котировка продажи s кошельком сделки (непроданное = 0). Принимает:
/// ядро, сделку, s. Возвращает: выручку чистыми; None — котировки нет. Ошибок нет.
pub async fn quote_at(core: &Core, deal: &Deal, s: Decimal) -> Option<Decimal> {
    let mut part = deal.clone();
    part.qty = s;
    let raw = Box::pin(super::sell_turn_fresh::once(core, &part)).await;
    Box::pin(super::sell_turn_fresh::settled(core, &part, raw))
        .await
        .ok()
        .map(|(net, _, _)| net)
}

/// Тело here. Принимает и возвращает: как here. Ошибок нет.
async fn here_in(core: &Core, deal: &Deal) -> Option<Part> {
    let (v, a) = (&deal.at, deal.held_asset());
    let acc = super::dex_account::of(core, deal).ok()?;
    let gw = core.inner.deps.gw.get_as(v, acc.as_ref()).await.ok()?;
    let on = super::venue_ticker::on_venue(core, a, v);
    let fill = gw.quote_fills(&on, Side::Sell, deal.qty).await.ok()?;
    if fill >= deal.qty || fill <= Decimal::ZERO {
        return None;
    }
    let cex = rd(&core.inner.kinds)
        .iter()
        .any(|(id, k)| id == v && *k == VenueKind::Cex);
    let ticker = super::venue_ticker::ticker_on(core, a, v);
    let pair = crate::market_rd!(core.inner.market)
        .pair(v, &ticker)
        .cloned();
    if cex && pair.is_none() {
        return None;
    }
    let qty = super::costs_quote::floor_step(fill, pair.as_ref());
    if qty <= Decimal::ZERO {
        return None;
    }
    let mut part = deal.clone();
    part.qty = qty;
    let raw = Box::pin(super::sell_turn_fresh::once(core, &part)).await;
    let (net, q, _) = Box::pin(super::sell_turn_fresh::settled(core, &part, raw))
        .await
        .ok()?;
    if pair
        .as_ref()
        .is_some_and(|p| super::dust::below_order(p, qty, q.avg_price))
    {
        return None;
    }
    Some(Part {
        qty,
        net,
        avg: q.avg_price,
    })
}

/// Выполнить работу с пределом продажи сделки (None — без предела, как раньше). Принимает: предел (Cap::of), работу.
/// Возвращает: её результат. Ошибок нет.
pub async fn scoped<F: Future>(cap: Option<Cap>, work: F) -> F::Output {
    match cap {
        Some(c) => CAP.scope(c, work).await,
        None => work.await,
    }
}

/// Продажа кнопкой (sell::market, BUTTON) под пределом части — будущее в куче, собирается вне кадра вызывающего (стек
/// CI core_manual_sell_235). Принимает: ядро, сделку, предел. Возвращает: будущее продажи. Ошибок нет.
pub fn market(
    core: &Core,
    deal: Deal,
    cap: Decimal,
) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
    let c = Some(Cap::of(&deal, cap));
    Box::pin(scoped(
        c,
        super::sell::market(core, deal, super::sell::BUTTON),
    ))
}

/// Количество продажи сделки: предел части, если он задан для этой сделки и её количество не менялось после решения;
/// иначе deal.qty. Принимает: сделку. Ошибок нет.
pub fn qty(deal: &Deal) -> Decimal {
    CAP.try_with(|c| (c.id == deal.id && c.q0 == deal.qty).then_some(c.cap.min(deal.qty)))
        .ok()
        .flatten()
        .unwrap_or(deal.qty)
}
