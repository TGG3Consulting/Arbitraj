//! Файл: core/side_quote.rs
//! Что делает: одна сторона котировки сигнала на тике (вынесено из prices.rs — решение 582, часть D). Биржа — котировка
//! шлюза, как раньше. DEX: при signal.book_same_skip = да — из памяти по отпечатку входов (signal_dex.rs, решение 352);
//! иначе — память signal.dex_quote_cache_ms (quote_cache.rs, решение 109), потом шлюз (и в память).
//! Решение 582: котировка DEX — будущее с клонами ядра и направления под сроком прохода монеты (signal_deadline.rs):
//! срок вышел — она доживает отвязанной задачей. Итог отвязанной — в память ТОЛЬКО при тех же входах, что возьмёт
//! следующий проход (Б7-3): signal_dex — отпечаток на конце равен снятому до котировки; quote_cache — то же поколение
//! пулов, возраст от НАЧАЛА котировки ≤ signal.dex_quote_cache_ms, запись с моментом начала и без затирания записи с
//! более поздним началом (put_at, Н24). Иначе итог выбрасывается. Без срока и без отвязки — побайтно прежний путь.
//! Решение 770: две пары монеты на бирже — вторая берёт котировку DEX первой из памяти прохода (pass_quote.rs).
//! Кто вызывает: core/prices_quotes.rs (tick_quotes).
//! От чего зависит: engine.rs, dex_account.rs, venue_ticker.rs, signal_dex.rs, quote_cache.rs, signal_deadline.rs,
//! no_price.rs, gateway (котировка, виды площадок), settings.
//! Настройки: signal.dex_quote_cache_ms, signal.book_same_skip (через signal_dex.rs).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use rust_decimal::Decimal;

use crate::core::types::{Direction, Quote, Side, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;

use super::engine::{Core, lk, rd};
use super::no_price::{NoPriceReason, OwnKind};
use super::pass_quote::{self, PassQuotes};

/// Одна сторона на тике (см. шапку). Принимает: ядро, направление, сторону, объём, котировки DEX прохода (None — пара одна). Возвращает: котировку.
/// Ошибки: причина «нет цены» (кошелёк, шлюз); срок прохода вышел — причина-заглушка (проход видит отвязку или «поздно»
/// по своему итогу и направление откладывает — эта причина в строку экрана не попадает).
pub(super) async fn side_quote(
    core: &Core,
    dir: &Direction,
    side: Side,
    qty: Decimal,
    seen: Option<&PassQuotes>,
) -> Result<Quote, NoPriceReason> {
    let venue = if side == Side::Buy { &dir.buy_on } else { &dir.sell_on };
    let dex = rd(&core.inner.kinds)
        .iter()
        .any(|(v, k)| v == venue && *k == VenueKind::Dex);
    if !dex {
        return plain(core, dir, venue, side, qty).await;
    }
    if let Some(q) = seen.and_then(|s| s.get(core, dir, side, qty)) {
        return Ok(q);
    }
    let before = seen.and_then(|_| pass_quote::generation(core, dir, side));
    let cut = Arc::new(AtomicBool::new(false));
    let work = dex_side(core.clone(), dir.clone(), venue.clone(), side, qty, cut.clone());
    let owner = super::signal_deadline::owner(core);
    let over = || Err(NoPriceReason::from("срок пересчёта монеты (profit.calc_timeout_ms) вышел — направление отложено"));
    let q = super::signal_deadline::dex(owner, dir, side == Side::Buy, work, cut, over).await;
    if let (Some(s), Ok(q)) = (seen, &q) {
        s.put(dir, side, qty, before, q.clone());
    }
    q
}

/// Котировка шлюза: кошелёк строки маппинга направления (решение 132), тикер площадки (решение 211). Ошибки: нет
/// кошелька DEX в маппинге, ошибка шлюза.
async fn plain(
    core: &Core,
    dir: &Direction,
    venue: &VenueId,
    side: Side,
    qty: Decimal,
) -> Result<Quote, NoPriceReason> {
    let a = super::dex_account::venue_dir(&core.inner.deps, dir, venue)
        .await
        .map_err(|text| NoPriceReason::own(OwnKind::NoVenue, Some(side), Some(venue), text))?;
    let on = super::venue_ticker::on_venue(core, &dir.asset, venue);
    let q = super::ask::Ask::of(a.as_ref(), on, dir, side == Side::Sell)
        .price_own(side, qty)
        .await
        .map_err(|e| NoPriceReason::gateway(side, venue, &e))?;
    Ok(super::venue_ticker::quote_back(core, &dir.asset, venue, q))
}

/// Сторона DEX: память по отпечатку (352), память по сроку (109), шлюз. Владеет клонами — может дожить отвязанной.
/// Принимает: ядро, направление, площадку, сторону, объём, флаг отвязки. Ошибки: как у plain.
async fn dex_side(
    core: Core,
    dir: Direction,
    venue: VenueId,
    side: Side,
    qty: Decimal,
    cut: Arc<AtomicBool>,
) -> Result<Quote, NoPriceReason> {
    let (core, dir, venue) = (&core, &dir, &venue);
    // Решение 352: signal.book_same_skip = да — котировка DEX из памяти по отпечатку входов (signal_dex.rs); у площадки
    // без эпохи (KyberSwap, голова не свежая) — прежний путь ниже с signal.dex_quote_cache_ms (ревью t160 Б5).
    if let Some(token) = dir.asset.contract
        && super::signal_dex::on(core)
        && let Some(q) = super::signal_dex::quote(core, dir, venue, token, side, qty, &cut).await
    {
        return q.map_err(Into::into);
    }
    let ttl = core
        .inner
        .deps
        .settings
        .integer("signal.dex_quote_cache_ms", At::default())
        .ok()
        .filter(|ms| *ms > 0)
        .map(std::time::Duration::from_millis);
    let cached = match (ttl, dir.asset.contract) {
        (Some(ttl), Some(token)) => {
            let key = (venue.clone(), token, side == Side::Buy, super::ask::cash_of(dir, side == Side::Sell).clone());
            let cache = lk(&core.inner.quote_cache);
            let generation = cache.generation(venue, token);
            match cache.get(&key, qty, generation, ttl) {
                Some(q) => return Ok(q),
                None => Some((key, generation, ttl)),
            }
        }
        _ => None,
    };
    let started = Instant::now();
    let q = plain(core, dir, venue, side, qty).await?;
    if let Some((key, generation, ttl)) = cached {
        let mut cache = lk(&core.inner.quote_cache);
        if cut.load(Ordering::Acquire) {
            // Решение 582 (Б7-3, Н24): отвязанная — только те же входы, возраст от начала, без затирания более поздней.
            cache.put_at(key, qty, q.clone(), generation, ttl, started);
        } else {
            cache.put(key, qty, q.clone(), generation, ttl);
        }
    }
    Ok(q)
}
