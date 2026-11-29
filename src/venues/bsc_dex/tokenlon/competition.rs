//! Выбор между обычным DEX и конкурентной персональной ставкой в пределах срока обеих ног.
use super::*;
use crate::venues::bsc_dex::tokenlon;
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::hashflow,
};
use futures_util::FutureExt;
use std::{future::Future, time::Duration};
use tokio::time::Instant;

/// Обычная цепочка выбирает маршрут одновременно с личной котировкой. Таймер включает всю работу RFQ.
pub(in crate::venues::bsc_dex) async fn compete(
    p: &Parts,
    asset: &Asset,
    side: Side,
    qty: Decimal,
    ordinary: impl Future<Output = GatewayResult<Quote>>,
) -> GatewayResult<Quote> {
    if !tokenlon::enabled(&p.ctx)
        || !tokenlon::private_node::configured(&p.ctx)
        || qty <= Decimal::ZERO
        || quote_stage::settlement()
    {
        return ordinary.await;
    }
    let Ok(ms) = p.ctx.int("tokenlon.quote_budget_ms") else {
        return ordinary.await;
    };
    let budget = Duration::from_millis(ms);
    let Some(end) = Instant::now().checked_add(budget) else {
        return ordinary.await;
    };
    if !quote_stage::is_final() {
        let old = ordinary.await;
        if protected(&old) {
            return old;
        }
        return match indicative(p, asset, side, qty) {
            Ok(offer) => choose(p, side, qty, old, Some(offer), None),
            Err(why) => choose(p, side, qty, old, None, Some(why)),
        };
    }
    if !available(p, asset, side) {
        return ordinary.await;
    }
    // Аудит 28.11.2026, п. 6: причина отказа подписанной ставки — в заметку котировки (choose).
    let why = std::sync::Mutex::new(None::<String>);
    let firm = Box::pin(async {
        match candidate(p, asset, side, qty, true).await {
            Ok(offer) => Some(offer),
            Err(e) => {
                *why.lock().unwrap_or_else(|x| x.into_inner()) = Some(e);
                None
            }
        }
    });
    let (old, ready) = competition(ordinary, firm, end, |old| {
        if protected(old) {
            return Window::Veto;
        }
        let Some(q) = old.as_ref().ok().filter(|q| complete(q, qty)) else {
            return Window::Until(end);
        };
        let promising =
            indicative(p, asset, side, qty).is_ok_and(|(off, _)| better(p, side, &off, q));
        if !promising {
            return Window::Ready;
        }
        fallback_deadline(end, budget, quote_stage::calc_deadline())
            .map_or(Window::Ready, Window::Until)
    })
    .await;
    let why = why.into_inner().unwrap_or_else(|x| x.into_inner());
    let why = why.or_else(|| {
        ready
            .is_none()
            .then(|| "подписанная ставка не готова в срок tokenlon.quote_budget_ms".to_string())
    });
    choose(p, side, qty, old, ready, why)
}

enum Window {
    Veto,
    Ready,
    Until(Instant),
}

/// Когда обычный маршрут готов, защитный отказ прекращает гонку. Опоздавшая симуляция не участвует.
async fn competition<A, B>(
    ordinary: impl Future<Output = A>,
    firm: impl Future<Output = Option<B>>,
    end: Instant,
    window: impl FnOnce(&A) -> Window,
) -> (A, Option<B>) {
    let mut ordinary = std::pin::pin!(ordinary);
    let timed = tokio::time::timeout_at(end, async {
        if Instant::now() >= end {
            return None;
        }
        let offer = firm.await;
        offer.filter(|_| Instant::now() <= end)
    });
    let mut firm = std::pin::pin!(timed);
    // Если ordinary готов на первом опросе, слабая ставка не должна даже открывать STOMP-подписку.
    let mut started = false;
    let old = tokio::select! {
        biased;
        old=&mut ordinary=>old,
        ready=std::future::poll_fn(|cx| {
            started = true;
            firm.as_mut().poll(cx)
        })=>return (ordinary.await,ready.ok().flatten()),
    };
    let ready = match window(&old) {
        Window::Veto => None,
        Window::Ready if !started => None,
        Window::Until(t) if !started && t <= Instant::now() => None,
        Window::Ready => until_ready(None, &mut firm).await,
        Window::Until(t) => until_ready(Some(t), &mut firm).await,
    };
    (old, ready.and_then(Result::ok).flatten())
}

fn protected(old: &GatewayResult<Quote>) -> bool {
    old.as_ref().is_err_and(|e| e.code != ErrorCode::NoRoute)
}

/// Эти пути используют только локальную книгу и pinned decimals. Любое ожидание оставляет ordinary.
/// Ошибки: Err(причина) — как у candidate; «ждёт сети» — расчёт не готов без ожидания.
fn indicative(p: &Parts, asset: &Asset, side: Side, qty: Decimal) -> Result<Offer, String> {
    Box::pin(candidate(p, asset, side, qty, false))
        .now_or_never()
        .unwrap_or_else(|| Err("индикативная ставка ждёт сети".into()))
}

/// Что делает: причина, по которой Tokenlon не выбран, — в заметку котировки (Quote.pick или текст ошибки); пустая
/// причина (SILENT — пару Tokenlon не котирует) — без заметки. Ошибок нет.
fn noted(old: GatewayResult<Quote>, why: &str) -> GatewayResult<Quote> {
    if why == SILENT {
        return old;
    }
    match old {
        Ok(mut q) => {
            q.pick = Some(match q.pick.take() {
                Some(prev) => format!("{prev}; {} не выбран: {why}", tokenlon::LABEL),
                None => format!("{} не выбран: {why}", tokenlon::LABEL),
            });
            Ok(q)
        }
        Err(mut e) => {
            e.message.push_str(&format!("; {}: {why}", tokenlon::LABEL));
            Err(e)
        }
    }
}

fn total(p: &Parts, q: &Quote) -> Option<Decimal> {
    hashflow::routing::total(p, q).now_or_never().flatten()
}

/// Оставляем один настроенный бюджет следующей ноге и проверкам. Поздний вход принимает лишь готовую firm.
fn fallback_deadline(end: Instant, budget: Duration, outer: Option<Instant>) -> Option<Instant> {
    match outer {
        Some(t) => t.checked_sub(budget).map(|t| end.min(t)),
        None => Some(end),
    }
}

fn complete(q: &Quote, qty: Decimal) -> bool {
    q.qty == qty
        && q.fillable_qty == qty
        && (!quote_stage::is_final() || q.route.as_ref().is_none_or(|r| r.executable))
}

/// Обе оценки включают газ из текущих пулов и затраты вне цены. pinned decimals исключают RPC.
fn better(p: &Parts, side: Side, offer: &Quote, old: &Quote) -> bool {
    let Some(a) = total(p, offer) else {
        return false;
    };
    let Some(b) = total(p, old) else { return false };
    if side == Side::Buy { a < b } else { a > b }
}

/// Что делает: выбирает между обычным маршрутом и ставкой Tokenlon. Причина отказа ставки (why) или сравнения —
/// в заметку котировки (noted). Ошибок своих нет.
fn choose(
    p: &Parts,
    side: Side,
    qty: Decimal,
    old: GatewayResult<Quote>,
    ready: Option<Offer>,
    why: Option<String>,
) -> GatewayResult<Quote> {
    if protected(&old) {
        return old;
    }
    let Some((q, ticket)) = ready else {
        return noted(old, why.as_deref().unwrap_or("нет ставки"));
    };
    if let Some(other) = old.as_ref().ok().filter(|q| complete(q, qty)) {
        if !better(p, side, &q, other) {
            return noted(old, "с газом не лучше обычного маршрута");
        }
    } else if total(p, &q).is_none() {
        return noted(old, "полная стоимость ставки не посчитана");
    }
    if let Some(t) = ticket {
        if p.ctx.settings.generation() != t.revision || !tokenlon::timely(&p.ctx, t.proof.expiry) {
            return noted(old, "настройки сменились или срок ставки истекает");
        }
        p.tokenlon.save(t);
    }
    Ok(q)
}

/// На истёкшей границе один опрос забирает уже готовую котировку без ожидания сети.
async fn until_ready<F: Future>(deadline: Option<Instant>, work: F) -> Option<F::Output> {
    match deadline.filter(|t| *t > Instant::now()) {
        Some(t) => tokio::time::timeout_at(t, work).await.ok(),
        None => work.now_or_never(),
    }
}

#[cfg(test)]
#[path = "competition_tests.rs"]
mod competition_tests;
