//! Файл: core/ride_quote.rs
//! Что делает: котировки докупки (решение 394, t179; записка 269, п. 4: ликвидность, которую заберут идущие сделки
//! группы, вычитается с ОБЕИХ сторон) — пока идут сделки группы докупки той же монеты (coin_ride.rs):
//! - ПРОДАЖА на B: монеты идущих сделок группы будут проданы на той же B и заберут лучшую часть стакана / пула. Докупка
//!   считается так, будто они уже проданы: котировка на (их монеты + наш объём) минус котировка на их монеты — наша
//!   выручка после них (случай Я-2 / XPL 02.11: вторая сделка считала стакан / пул до первой). Затраты:
//!   пропорциональные (комиссия биржи, комиссия пула, налоги, влияние крючка) — разностью; газ, approve, обёртка,
//!   чаевые — одного нашего обмена.
//! - ПОКУПКА на A: идущие сделки группы уже купили — их ликвидность снята с A самой площадкой; докупка считается только
//!   по данным ПОСЛЕ их покупки (объём сверх купленного): у биржи — стакан получен позже конца её ордера; у DEX — маршрут
//!   через её пулы (пулы одного контракта — один пул, PoolRef::site) по блоку не раньше её блока. Котировка без маршрута
//!   (агрегатор) или покупка без маршрута / блока у DEX — «не доказуемо свежее» — отказ. Расчёт повторит следующий тик.
//!
//! Решение 405 (t191): идущие сделки ВСЕХ групп монеты (и других направлений) — продажа учитывает те, что продают на
//! той же площадке продажи, покупка — те, что купили на той же площадке покупки (фильтры sell_ahead / buy_fresh).
//! Только живой расчёт сделки (снимок рынка решения 217 и теневой замер решения 267 — без изменений, costs_source.rs)
//! и только сделки с группой докупки (exec.top_up = да): выключено — ничего не меняется.
//! Решение 464 (t238, Тигран 20.11): котировка продажи = пул как есть + сдвиг от ВСЕХ своих идущих сделок монеты,
//! которые ещё продадут на той же площадке (любой биржи покупки, любой группы — фильтр только sell_on; монеты, уже
//! проданные в блок котировки, — в состоянии пула и в остаток не входят: Deal.qty уменьшен, след ride_trail); наша
//! продажа в полёте или исполнившаяся за время котировки — отказ до её итога (ride_settled.rs).
//! Решение 712: в остаток входят и свои перегоны на ту же площадку, хотя по плану сделка продавала в другом месте, — ride_moved.rs.
//! Решение 594: ДРУГИЕ монеты, которые раньше нас продадут через те же пулы на той же площадке, — ride_cross.rs.
//! Решение 680: порядок двух котировок продажи (одновременно в подборе или подряд) — ride_pair.rs.
//! Решение 770: у биржи каждая пара монеты — свой стакан: впереди и «свежее покупки» — только сделки той же пары (coin_ride.rs same_pair); на DEX пулы общие — вся группа.
//! Кто вызывает: costs_source.rs (Live: quote — idle / live, fillable, worst), precheck_dex_sell.rs (sell_ahead).
//! От чего зависит: coin_ride.rs, costs_quote.rs, ride_cross.rs, ride_marginal.rs, ride_pair.rs, ride_trail.rs (sites), trade_ops.rs, engine.rs, core/types.
//! Настройки: нет (включатель — coin_ride.rs).

use rust_decimal::Decimal;

use crate::core::types::{Direction, Quote};
use crate::gateway::contract::VenueKind;

use super::coin_key::CoinKey;
use super::coin_ride::Ride;
use super::engine::{Core, lk};
use super::size::Fail;

pub use super::ride_marginal::marginal;

/// Идущие сделки ГРУПП докупки монеты (у сделок без группы — пусто: выключенная докупка ничего не меняет). Ошибок нет.
fn group_rides(core: &Core, d: &Direction) -> Vec<Ride> {
    let key = CoinKey::of(&d.asset);
    let r = lk(&core.inner.rides);
    match r.get(&key) {
        Some(v) if v.iter().any(|x| x.group.is_some()) => {
            v.iter().filter(|x| x.group.is_some()).cloned().collect()
        }
        _ => vec![],
    }
}

/// Что делает: решение 394 — котировки и затраты живого расчёта как раньше (costs_source.rs, быстрый выход без новых
/// будущих): нет ни докупки своей монеты (alone), ни идущих продаж других монет на той же площадке (решение 594,
/// ride_cross.rs none). Принимает: ядро, направление. Ошибок нет.
pub fn idle(core: &Core, d: &Direction) -> bool {
    alone(core, d) && super::ride_cross::none(core, d)
}

/// Своя монета: нет идущих сделок групп докупки и следов их продаж (счётчик inner.group_live — без замков), докупка
/// выключена или по монете направления групп нет. Ошибок нет.
fn alone(core: &Core, d: &Direction) -> bool {
    // Ревью 2 t179: групп и следов нет — без замков и ключа монеты; докупку выключили — идущие группы доводятся, но на
    // новые расчёты не действуют.
    if core
        .inner
        .group_live
        .load(std::sync::atomic::Ordering::Relaxed)
        == 0
        || !super::coin_ride::top_up_on(core)
    {
        return true;
    }
    let key = CoinKey::of(&d.asset);
    let none = lk(&core.inner.rides)
        .get(&key)
        .is_none_or(|v| v.iter().all(|x| x.group.is_none()));
    none && lk(&core.inner.trail).is_empty()
}

/// Что делает: живая котировка стороны при докупке (вызывает costs_source.rs Live, в куче): продажа — после монет
/// идущих сделок группы и по данным новее продаж сделок групп (ride_trail.rs); покупка — по данным новее их покупки.
/// Решение 594: продажа — ещё и после идущих продаж других монет (ride_cross.rs); без докупки — обычная котировка.
/// Принимает: ядро, направление, сторону (true — продажа на B), количество. Ошибки: как у costs_quote::fetch; Stop —
/// данные не доказуемо свежее; TooLarge — после чужих продаж объём не исполним.
pub async fn live(core: &Core, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
    let q = if alone(core, d) {
        super::costs_quote::fetch(core, d, sell, qty, None).await?
    } else {
        topped(core, d, sell, qty).await?
    };
    if sell {
        super::ride_cross::apply(core, d, q).await
    } else {
        Ok(q)
    }
}

/// Котировка стороны при докупке своей монеты (решения 394, 464). Принимает и ошибки: как live.
async fn topped(core: &Core, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
    // Решение 464 (t238): граница «наша продажа уже в пуле / ещё нет» (ride_settled.rs) — до и после котировки.
    let seq = if sell {
        Some(super::ride_settled::before(core, d).map_err(Fail::Stop)?)
    } else {
        None
    };
    let off = if sell {
        sell_ahead(core, d).map_err(Fail::Stop)?
    } else {
        Decimal::ZERO
    };
    let q = if off > Decimal::ZERO {
        sell_after(core, d, qty, off).await?
    } else {
        Box::pin(super::costs_quote::fetch(core, d, sell, qty, None)).await?
    };
    if let Some(seq) = seq {
        super::ride_settled::after(core, d, seq).map_err(Fail::Stop)?;
        super::ride_trail::check(core, &CoinKey::of(&d.asset), &d.sell_on, &q)
            .map_err(Fail::Stop)?;
    } else {
        buy_fresh(core, d, &q).map_err(Fail::Stop)?;
    }
    Ok(q)
}

/// Что делает: сколько монет идущих сделок группы будет продано на площадке продажи направления (остаток Deal.qty —
/// уже проданное отражает след продажи, ride_trail.rs). Решение 561, Р8: в единицах B — сделка ещё на A переводится
/// закреплёнными единицами своего плана (ride_ahead.rs). Принимает: ядро, направление. Возвращает: количество (0 —
/// нет). Ошибки: план идущей сделки не читается, перевод единиц не помещается (монеты на третьей площадке — 0).
/// Решение 712: перегоны на эту площадку входят (ride_moved.rs).
pub fn sell_ahead(core: &Core, d: &Direction) -> Result<Decimal, String> {
    // Решение 594: idle = «нет» бывает и из-за чужих монет — своя докупка от этого не включается.
    if alone(core, d) {
        return Ok(Decimal::ZERO);
    }
    let rides = group_rides(core, d);
    if rides.is_empty() {
        return Ok(Decimal::ZERO);
    }
    // Решение 712: и сделки, которые «Перегон» везёт сюда, хотя по плану продавали не здесь (до замка: он там свой).
    let mut sum = super::ride_moved::ahead(core, &rides, d)?;
    let deals = lk(&core.inner.deals);
    for x in rides
        .iter()
        .filter(|r| r.sell_on == d.sell_on && super::coin_ride::same_pair(&r.sell_cash, &d.sell_cash))
        .filter_map(|r| deals.get(&r.deal_id))
        .filter(|x| x.is_open())
    {
        sum += super::ride_ahead::on_sell(&x.direction, &x.at, x.qty, &x.plan)?;
    }
    Ok(sum)
}

/// Что делает: живая котировка продажи на B после монет идущих сделок (ahead > 0). Принимает: ядро, направление, наш
/// объём, ahead. Возвращает: marginal. Ошибки: как у costs_quote::fetch (на любой из двух котировок; сначала — полной).
/// Решение 680: в подборе объёма кандидата обе котировки считаются одновременно, иначе — подряд (ride_pair.rs).
pub async fn sell_after(
    core: &Core,
    d: &Direction,
    qty: Decimal,
    off: Decimal,
) -> Result<Quote, Fail> {
    let total = Box::pin(super::costs_quote::fetch(core, d, true, qty + off, None));
    let ahead = Box::pin(super::costs_quote::fetch(core, d, true, off, None));
    let (total, ahead) = if super::ride_pair::allowed(core, d).await {
        super::ride_pair::together(total, ahead).await?
    } else {
        super::ride_pair::one_by_one(total, ahead).await?
    };
    Ok(marginal(&total, &ahead, qty, off))
}

/// Что делает: данные покупки новее покупок идущих сделок группы на той же площадке A (см. шапку). Принимает: ядро,
/// направление, живую котировку покупки. Ошибки: текст причины (данные не доказуемо свежее покупки идущей сделки).
pub fn buy_fresh(core: &Core, d: &Direction, q: &Quote) -> Result<(), String> {
    let rides = group_rides(core, d);
    if rides.is_empty() {
        return Ok(());
    }
    let kind = super::trade_ops::kind(core, &d.buy_on)?;
    let deals = lk(&core.inner.deals);
    for r in rides.iter().filter(|r| r.buy_on == d.buy_on && super::coin_ride::same_pair(&r.buy_cash, &d.buy_cash)) {
        let Some(b) = deals.get(&r.deal_id).and_then(|x| x.buy.as_ref()) else {
            continue;
        };
        let stale = |why: String| {
            Err(format!(
                "{}: данные покупки не доказуемо свежее покупки сделки {} — {why}",
                d.buy_on.0, r.deal_id
            ))
        };
        match (kind, &q.route, &b.request.route) {
            (VenueKind::Cex, ..) => {
                if q.at <= b.finished_at {
                    return stale(format!(
                        "стакан получен {}, её ордер кончился {}; ждём кадр после неё",
                        q.at, b.finished_at
                    ));
                }
            }
            (VenueKind::Dex, Some(mine), Some(theirs)) => {
                let theirs = super::ride_trail::sites(theirs);
                if !super::ride_trail::sites(mine)
                    .iter()
                    .any(|p| theirs.contains(p))
                {
                    continue;
                }
                match b.chain.as_ref().and_then(|c| c.block) {
                    Some(bl) if mine.block >= bl => {}
                    Some(bl) => {
                        return stale(format!(
                            "маршрут по блоку {}, её покупка в блоке {bl} в тех же пулах",
                            mine.block
                        ));
                    }
                    None => return stale("блок её покупки неизвестен".into()),
                }
            }
            (VenueKind::Dex, None, _) => {
                return stale("у котировки нет маршрута и блока (агрегатор)".into());
            }
            (VenueKind::Dex, Some(mine), None) => {
                // Её покупка шла без маршрута (агрегатор) — её пулов не знаем: маршрут не раньше её блока.
                match b.chain.as_ref().and_then(|c| c.block) {
                    Some(bl) if mine.block >= bl => {}
                    _ => return stale("её покупка без маршрута, блок не доказуемо позже".into()),
                }
            }
        }
    }
    Ok(())
}
