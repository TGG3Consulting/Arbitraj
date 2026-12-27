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
    side_ready_memo(p, r, None)
}

/// Ключ памяти shallow_skip: пул и сторона (true — покупка).
type SkipKey = (PoolRef, bool);
/// Значение памяти shallow_skip: (поколение состояния пула, спит ли он, поколение настроек), пропускает ли сумма пробы.
type SkipSeen = ((u64, bool, u64), bool);

/// Память «почему мелкая сторона не сверяется» (shallow_skip) для side_ready цикла сверки (задача settle-base-quoter2):
/// shallow_skip считает обмены пробы по локальной математике пула (quote/side_fit.rs side_usd — ряд сумм check.probe_usdt,
/// /2, /4, …), а side_ready зовётся на каждый проверенный пул с мелкой стороной без итога при КАЖДОМ сигнале «пул готов»
/// (check/fresh.rs due), который с ee7cc69ea подаётся и при каждом возврате достоверности (progress.rs restored —
/// «в обновлении» Algebra Integral, LB и перечитывания по событию) — тысячи одинаковых расчётов на сигнал. Итог помнится
/// по (поколение состояния пула, спит ли он, поколение настроек): что-то сменилось — считается заново. Сон в поколение не
/// входит (state_gen.rs), а ответ меняет: без него проснувшийся пул ждал бы полного прохода (решение 694). Глубина (deep_side —
/// кэш книги глубины, она же подаёт «пул готов» при росте) считается как раньше, без памяти. Один владелец (задача цикла).
/// Ключ — (пул, сторона: true — покупка); значение — SkipSeen.
#[derive(Default)]
pub struct SkipMemo(std::cell::RefCell<std::collections::HashMap<SkipKey, SkipSeen>>);

/// То же, что side_ready; `memo` — память shallow_skip (None — без памяти, как раньше). Ошибок нет.
pub fn side_ready_memo(p: &Pools, r: &PoolRef, memo: Option<&SkipMemo>) -> bool {
    // Вызывается на каждый проверенный пул при каждом сигнале «пул готов» (check/fresh.rs due): сначала дешёвое — есть
    // ли сторона без итога (обычно нет), и только потом запись (без копии) и глубина.
    let facts = p.checks.pool_arc(r);
    let q = &facts.quoter;
    if q.buy.is_some() && q.sell.is_some() {
        return false;
    }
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
    // Решение 393: и мелкая сторона, которую пропускает сумма пробы (не спящий пул) — она тоже сверяется
    // (check/quoter_one.rs).
    [Side::Buy, Side::Sell].into_iter().any(|s| {
        q.side(s).is_none()
            && match select::deep_side(&p.ctx, &p.reg, &p.tokens, &e, dec, select::Need::Side(s)) {
                Ok(None) => true,
                Ok(Some(why)) => match memo {
                    None => shallow_skip(p, &e, dec, s, &why).is_none(),
                    Some(m) => {
                        let gens = (
                            e.state_gen,
                            e.asleep && !p.ctx.universe,
                            p.ctx.settings.generation(),
                        );
                        let key = (r.clone(), s == Side::Buy);
                        let known = m.0.borrow().get(&key).copied();
                        match known {
                            Some((seen, fit)) if seen == gens => fit,
                            _ => {
                                let fit = shallow_skip(p, &e, dec, s, &why).is_none();
                                m.0.borrow_mut().insert(key, (gens, fit));
                                fit
                            }
                        }
                    }
                },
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
