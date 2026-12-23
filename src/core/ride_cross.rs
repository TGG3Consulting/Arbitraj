//! Файл: core/ride_cross.rs
//! Что делает: решение 594 — котировка продажи на DEX считается после своих идущих продаж ДРУГИХ монет через те же пулы
//! (правило 464 — на другие монеты): пул как есть + остаток сделок других монет, которые продадут на той же площадке.
//! - pending: сделка на шаге Transfer / Selling, продаёт на той же площадке, остаток > 0, маршрут — sell_quote.route её
//!   плана. Застрявшая и отданная человеку не в счёт: одна сделка не держит другие (как coin_ride.rs joinable).
//!   Маршрута по пулам нет (агрегатор, RFQ) — не учитывается.
//! - хвост (ride_cross_tail.rs): проданное, чего пулы в памяти ещё не показали, остаётся впереди.
//! - apply: общих пулов нет — котировка та же; есть — контракт quote_after (память площадки, запросов нет): цена не лучше
//!   прежней. После чужих обмен не исполним — TooLarge (меньший объём) и строка core.ride_cross.
//! - held: частичная покупка (partial.rs) — отказ сдвига не закрывает «довезти»: котировка прежняя, строка в хронологию.
//!
//! Двойной учёт (продажа в блоке, итога ещё нет) возможен — цена ниже, безопасная сторона. Докупка своей монеты сюда не
//! входит (ride_quote.rs). На диске ничего: перезапуск теряет хвост.
//! Кто вызывает: ride_quote.rs (idle → none, live → apply), partial.rs (held).
//! От чего зависит: ride_cross_tail.rs, ride_cross_log.rs, ride_ahead.rs, ride_trail.rs (sites), costs_quote.rs
//! (classify), trade_ops.rs (kind), engine.rs, gateway (quote_after, quote_ahead).
//! Настройки: через ride_cross_tail.rs.

use std::cell::RefCell;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rust_decimal::Decimal;

use crate::core::types::{DexRoute, Direction, Quote};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::ErrorCode;
use crate::gateway::quote_ahead::AheadSell;

use super::coin_key::CoinKey;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::ride_cross_tail::tails;
use super::ride_trail::sites;
use super::size::Fail;

tokio::task_local! {
    /// Расчёт «довезти» частичной покупки: сюда — текст отказа сдвига, который не применён.
    static HELD: RefCell<Option<String>>;
}

/// ID идущих сделок других монет, продающих на той же площадке. Ошибок нет.
fn riders(core: &Core, d: &Direction) -> Vec<String> {
    if core.inner.rides_live.load(Ordering::Acquire) == 0 {
        return vec![];
    }
    let key = CoinKey::of(&d.asset);
    lk(&core.inner.rides)
        .iter()
        .filter(|(k, _)| **k != key)
        .flat_map(|(_, v)| v.iter())
        .filter(|r| r.sell_on == d.sell_on)
        .map(|r| r.deal_id.clone())
        .collect()
}

/// Сделка на пути к продаже (не застряла, не у человека) и ещё продаст. Ошибок нет.
fn on_path(x: &Deal) -> bool {
    matches!(x.step, Step::Transfer | Step::Selling) && x.qty > Decimal::ZERO
}

/// Что делает: идущих продаж других монет на площадке продажи направления нет — котировки и затраты как раньше.
/// Принимает: ядро, направление. Ошибок нет. Сделок и хвостов нет — без замков.
pub fn none(core: &Core, d: &Direction) -> bool {
    let c = &core.inner;
    if c.rides_live.load(Ordering::Acquire) == 0 && c.cross.is_empty() {
        return true;
    }
    if super::trade_ops::kind(core, &d.sell_on) != Ok(VenueKind::Dex) {
        return true;
    }
    if !tails(core, d).is_empty() {
        return false;
    }
    let ids = riders(core, d);
    let deals = lk(&c.deals);
    !ids.iter().any(|id| deals.get(id).is_some_and(on_path))
}

/// Что делает: продажи других монет, которые пройдут на площадке раньше нашей (шапка), по порядку ID сделки. Принимает:
/// ядро, направление. Ошибок нет: план не читается — сделка не учтена, строка журнала один раз.
pub fn pending(core: &Core, d: &Direction) -> Vec<AheadSell> {
    let mut out = tails(core, d);
    for id in riders(core, d) {
        let read = lk(&core.inner.deals).get(&id).filter(|x| on_path(x)).map(|x| {
            let qty = super::ride_ahead::on_sell(&x.direction, &x.at, x.qty, &x.plan);
            let route = x.plan["sell_quote"]["route"].clone();
            (x.direction.asset.clone(), qty, route)
        });
        let Some((asset, qty, route)) = read else {
            continue;
        };
        // Плана с маршрутом нет (агрегатор, ручная сделка) — пулов не знаем: не учитывается.
        if route.is_null() {
            continue;
        }
        let route = serde_json::from_value::<DexRoute>(route).map_err(|e| e.to_string());
        match qty.and_then(|q| route.map(|r| (q, r))) {
            Ok((qty, route)) if qty > Decimal::ZERO && !route.legs.is_empty() => {
                out.push(AheadSell {
                    deal: id,
                    asset,
                    qty,
                    route: Arc::new(route),
                });
            }
            Ok(_) => {}
            Err(why) => core.inner.cross.log.unread(&id, &why),
        }
    }
    out.sort_by(|a, b| a.deal.cmp(&b.deal));
    out
}

/// Что делает: котировка продажи `q` после продаж других монет (шапка). Принимает: ядро, направление, живую котировку
/// продажи. Возвращает: её же или с ценой не лучше. Ошибки: TooLarge — после них объём не исполним; Stop — нет площадки.
pub async fn apply(core: &Core, d: &Direction, q: Quote) -> Result<Quote, Fail> {
    let Some(route) = q.route.as_ref() else {
        return Ok(q);
    };
    let ahead = pending(core, d);
    super::ride_cross_log::unread(core, d).await;
    let mine = sites(route);
    if !ahead.iter().any(|a| sites(&a.route).iter().any(|p| mine.contains(p))) {
        return Ok(q);
    }
    let gw = core.inner.deps.gw.get(&d.sell_on).await;
    let gw = gw.map_err(|e| Fail::Stop(e.message))?;
    let r = gw.quote_after(&q, &ahead);
    super::ride_cross_log::note(core, d, &ahead, &q, &r).await;
    match r {
        Err(e) if e.code == ErrorCode::NoRoute && keep(&e.message) => Ok(q),
        r => r.map_err(|e| super::costs_quote::classify(&d.sell_on.0, &e)),
    }
}

/// Расчёт под held: текст отказа — в хронологию, котировка прежняя (true). Ошибок нет.
fn keep(why: &str) -> bool {
    HELD.try_with(|c| *c.borrow_mut() = Some(why.to_string())).is_ok()
}

/// Что делает: расчёт уже купленного («довезти» частичной покупки) — отказ сдвига не применяется. Принимает: работу.
/// Возвращает: её итог и текст неприменённого отказа (None — не было). Ошибок нет.
pub async fn held<F: Future>(work: F) -> (F::Output, Option<String>) {
    HELD.scope(RefCell::new(None), async move {
        let out = work.await;
        (out, HELD.with(|c| c.borrow_mut().take()))
    })
    .await
}
