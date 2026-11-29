//! Файл: venues/bsc_dex/check/quoter_side.rs
//! Что делает: сверка с квотером по сторонам (решение 73) — части цикла check/quoter_cycle.rs: когда сторону без итога
//! пора сверить по сигналу «пул готов» (side_ready: она стала глубокой или её пропускает сумма пробы — решение 393 — не ждать полного прохода dex.quoter_check_s),
//! сменился ли итог стороны так, что стоит записать (changed), запись о смене (log_change); почему мелкая сторона не
//! сверяется (shallow_skip — заметка стороны, аудит 28.11.2026, п. 8).
//! Кто вызывает: check/quoter_cycle.rs.
//! От чего зависит: quote/select.rs (deep_side), check/state.rs, pools/listen.rs (Pools), pools/progress.rs (reason_key).
//! Настройки: через quote/select.rs — dex.min_pool_liquidity_usd, dex.depth_band_pct, dex.depth_hysteresis_pct.

use crate::core::types::{PoolRef, Side};
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::super::pools::progress::reason_key;
use super::super::pools::registry::Entry;
use super::super::quote::{select, shallow_pick, side_fit};

/// Начало причины «не задана настройка» — такие причины пишутся одной строкой на причину (Signals::once).
const NOT_SET: &str = "Не задана настройка";

/// У пула есть сторона без итога сверки, которая сейчас глубокая (глубина — из кэша, pools/depth_book.rs): её пора
/// сверить, не дожидаясь полного прохода (решение 73). Знаки USDT ещё не известны — false. Ошибок нет.
pub fn side_ready(p: &Pools, r: &PoolRef) -> bool {
    // Без копии записи (с картами тиков): вызывается на каждый пул при каждом сигнале «пул готов» (check/fresh.rs due).
    let Some(e) = p.reg.entry(r) else {
        return false;
    };
    let Some(dec) = p
        .tokens
        .usdt(&p.ctx)
        .ok()
        .and_then(|u| p.tokens.decimals_known(u))
    else {
        return false;
    };
    let facts = p.checks.pool_arc(r);
    let q = &facts.quoter;
    // Решение 393: и мелкая сторона, которую пропускает сумма пробы (не спящий пул) — она тоже сверяется
    // (check/quoter_one.rs).
    [Side::Buy, Side::Sell].into_iter().any(|s| {
        q.side(s).is_none()
            && match select::deep_side(&p.ctx, &p.reg, &p.tokens, &e, dec, select::Need::Side(s)) {
                Ok(None) => true,
                Ok(Some(why)) => shallow_skip(p, &e, dec, s, &why).is_none(),
                Err(_) => false,
            }
    })
}

/// Мелкая сторона (решение 393): сверяется ли она с квотером, а если нет — почему (аудит 28.11.2026, п. 8: раньше
/// сторона оставалась без итога молча, и котировка писала только «сторона пула ещё не сверена с квотером» — тысячи
/// повторов dex.router_graph без причины). Сверяется, если пул не спит, он в отборе своей пары (dex.shallow_pools_per_pair,
/// quote/shallow_pick.rs admitted) и сторону целиком пропускает сумма пробы check.probe_usdt или её доля
/// (quote/side_fit.rs side_usd). Принимает: пулы, запись, знаки USDT, сторону, причину мелкости (select::deep_side).
/// Возвращает: None — сверять; Some(причина без итога сверки — заметка стороны, видна на экране и в котировке).
/// Ошибок нет.
pub fn shallow_skip(p: &Pools, e: &Entry, dec: u8, side: Side, why: &str) -> Option<String> {
    if e.asleep {
        return Some(select::ASLEEP.to_string());
    }
    if !shallow_pick::admitted(&p.ctx, &p.reg, &p.tokens, dec, e) {
        return Some(format!(
            "мелкая сторона без сверки ({why}): пул не в отборе мелких пулов своей пары — {} = {} (решение 393)",
            shallow_pick::NAME,
            shallow_pick::limit(&p.ctx)
        ));
    }
    if side_fit::side_usd(&p.ctx, &p.reg, &p.tokens, dec, e, side).is_none() {
        return Some(format!(
            "мелкая сторона без сверки ({why}): ни check.probe_usdt, ни её доля 1/2, 1/4, … не проходит сторону целиком \
             по локальной математике пула (решение 393)"
        ));
    }
    None
}

/// Запись о смене итога стороны пула. Ошибок нет.
pub async fn log_change(p: &Pools, e: &Entry, side: Side, res: &Result<(), String>) {
    let what = if side == Side::Buy {
        "покупка"
    } else {
        "продажа"
    };
    let msg = match res {
        Ok(()) => format!(
            "{} {}: сверка с квотером ({what}) снова проходит — сторона в котировках",
            e.family.title, e.ticker
        ),
        Err(why) => format!(
            "{} {} ({what}): {why} — сторона исключена",
            e.family.title, e.ticker
        ),
    };
    let level = if res.is_ok() {
        Level::Info
    } else {
        Level::Warn
    };
    p.ctx.log(level, "dex.quoter", msg, None).await;
}

/// Сменилось ли состояние пула так, что это стоит записать (см. шапку). Ошибок нет.
pub fn changed(prev: Option<&Result<(), String>>, new: &Result<(), String>) -> bool {
    match (prev, new) {
        (_, Err(why)) if why.starts_with(NOT_SET) => false,
        (None, Ok(())) | (Some(Ok(())), Ok(())) => false,
        (Some(Err(a)), Err(b)) => reason_key(a) != reason_key(b),
        _ => true,
    }
}
