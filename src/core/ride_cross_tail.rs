//! Файл: core/ride_cross_tail.rs
//! Что делает: решение 594 — «хвост» продаж: учёт сделки уменьшается сразу по итогу ордера, а пулы в памяти ядра её
//! обмена могут ещё не показать; проданное остаётся впереди других монет, пока пулы не догонят. Снимается:
//! - блок продажи известен — все пулы её маршрута в памяти на блоке не раньше него (sell_turn_last::pools_fresh);
//! - блок неизвестен — пришёл первый блок после конца продажи (first_after; время получения самих пулов не годится:
//!   событие продажи обычно приходит раньше ответа ордера, у тихого пула второго не будет);
//! - в любом случае не дольше feed.stale_after_ms площадки; не задана — хвоста нет.
//!
//! Просроченный снимает любой проход tails (его зовёт и ride_cross::none — «идущих нет» не залипает). На диске ничего.
//! Кто вызывает: ride_trail.rs (note_fill → sold), ride_cross.rs (tails), inner.rs (Book).
//! От чего зависит: sell_turn_last.rs, trade_ops.rs (kind), coin_key.rs, engine.rs, gateway/quote_ahead.rs, settings.
//! Настройки: feed.stale_after_ms [площадка] — предел хвоста (существующая).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use crate::core::types::{Direction, TradeResult, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::quote_ahead::AheadSell;
use crate::settings::read::At;

use super::coin_key::CoinKey;
use super::deal::Deal;
use super::engine::{Core, lk};
use super::sell_turn_last::{Last, first_after, pools_fresh};

/// Проданное сделкой, чего пулы в памяти ещё не показали.
#[derive(Clone)]
struct Tail {
    venue: VenueId,
    last: Last,
    since: Instant,
    sold: AheadSell,
}

/// Хвосты продаж и память журнала (поле inner.cross).
#[derive(Default)]
pub struct Book {
    tails: Mutex<Vec<Tail>>,
    /// Сколько хвостов — 0: горячий путь замок не берёт.
    live: AtomicUsize,
    pub(super) log: super::ride_cross_log::Log,
    pub(super) plans: super::ride_cross::Plans,
}

impl Book {
    /// Хвостов нет (атомарно, без замка). Ошибок нет.
    pub fn is_empty(&self) -> bool {
        self.live.load(Ordering::Acquire) == 0
    }
}

/// Что делает: ордер продажи исполнился — проданное в хвост. Принимает: ядро, сделку, итог ордера. Ошибок нет; биржа,
/// продажа без маршрута или не задана feed.stale_after_ms — ничего.
pub fn sold(core: &Core, deal: &Deal, r: &TradeResult) {
    let v = &r.request.venue;
    let Some(route) = r.request.route.as_ref().filter(|x| !x.legs.is_empty()) else {
        return;
    };
    if r.filled_qty <= Decimal::ZERO
        || super::trade_ops::kind(core, v) != Ok(VenueKind::Dex)
        || limit(core, v).is_none()
    {
        return;
    }
    let b = &core.inner.cross;
    lk(&b.tails).push(Tail {
        venue: v.clone(),
        last: Last::of(r, true),
        since: Instant::now(),
        sold: AheadSell {
            deal: deal.id.clone(),
            asset: deal.direction.asset.clone(),
            qty: r.filled_qty,
            route: Arc::new(route.clone()),
        },
    });
    b.live.fetch_add(1, Ordering::AcqRel);
}

/// feed.stale_after_ms площадки; не читается — None. Ошибок нет.
fn limit(core: &Core, v: &VenueId) -> Option<Duration> {
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    let ms = core.inner.deps.settings.integer("feed.stale_after_ms", at);
    ms.ok().map(Duration::from_millis)
}

/// Ещё ли держать хвост (шапка). Ошибок нет.
fn holds(core: &Core, t: &Tail) -> bool {
    limit(core, &t.venue).is_some_and(|ms| t.since.elapsed() <= ms)
        && match t.last.block {
            Some(_) => !pools_fresh(core, &t.venue, &t.last),
            None => first_after(core, &t.venue, t.last.at).is_none(),
        }
}

/// Что делает: хвосты других монет на площадке продажи направления; снятые удаляются из книги. Принимает: ядро,
/// направление. Замки — по одному. Ошибок нет.
pub fn tails(core: &Core, d: &Direction) -> Vec<AheadSell> {
    let b = &core.inner.cross;
    if b.is_empty() {
        return vec![];
    }
    let all = lk(&b.tails).clone();
    let (keep, gone): (Vec<Tail>, Vec<Tail>) = all.into_iter().partition(|t| holds(core, t));
    if !gone.is_empty() {
        let mut g = lk(&b.tails);
        let was = g.len();
        g.retain(|t| {
            !gone
                .iter()
                .any(|x| x.since == t.since && x.sold.deal == t.sold.deal)
        });
        b.live.fetch_sub(was - g.len(), Ordering::AcqRel);
    }
    let key = CoinKey::of(&d.asset);
    keep.into_iter()
        .filter(|t| t.venue == d.sell_on && CoinKey::of(&t.sold.asset) != key)
        .map(|t| t.sold)
        .collect()
}
