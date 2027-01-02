//! Файл: core/relay_part_target.rs
//! Что делает: решение 528 (Б1 критика, решение Тиграна 15.12: «продавать то, что берёт стакан — для всех бирж»; живая
//! PWT 20261215043458007PWT: Bitget «не оценён: глубины хватает на 3114.93 из 4228.93») — оценка цели перегона по
//! доступной части и сравнение с «здесь» на ОДНОМ количестве:
//! • F_t — глубина цели для прихода всего количества Q (quote_fills цели), в единицах отправителя (UnitRatio::to_buy;
//!   затраты перевода вычтены из прихода всего Q — второй раз не учитываются, решение 661);
//! • S = min(F_h, F_t) (F_h — глубина здесь, relay_part.rs; полная глубина — Q);
//! • цель — relay_value::value_parts_s(S): затраты перевода на всё Q, продаётся S, непроданное = 0;
//! • «здесь» на S — котировка продажи S кошельком сделки (непроданное = 0).
//! S = Q (глубины хватает везде) — оценки нет (None): вызывающий идёт прежним путём, байт в байт.
//! Решение 682: туда уже едут или там продаются наши монеты — цель оценивается после них (after, return_depth.rs). Глубины на
//! всех нет — S из того, что осталось; соседи забрали всё — выручка ≤ 0 с отметкой crowded (оценена, не лучшая, не пыль). Каждая
//! такая оценка — строкой core.relay с ID соседей. Соседа нет или с ним не посчиталось — прежний путь.
//! Решение 770: всё это — в паре, за которую монету там продадут, и по курсам сделки (relay_target.rs Leg).
//! Кто вызывает: core/relay_target.rs.
//! От чего зависит: relay_value.rs (arrival, value_parts_s), шлюз (quote_fills), deep_book.rs (fill, решение 751), venue_ticker.rs, sell_turn_fresh.rs.
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::{Asset, DexAccountId, Side, VenueId};
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::Core;
use super::relay_target::Leg;
use super::relay_value::{Parts, value_in};
use super::return_depth::Near;

/// Оценка цели на одном количестве.
#[derive(Debug, Clone, PartialEq)]
pub struct AtS {
    /// S — сколько монет продаётся и здесь, и на цели.
    pub s: Decimal,
    /// Оценка цели (продажа S, затраты перевода всего Q).
    pub there: Parts,
    /// «Здесь» на S (чистыми).
    pub here: Decimal,
}

/// S = min(F_h, F_t) (чистая функция). Принимает: количество Q, глубину здесь (None — на всё), глубину цели (None — на
/// всё). Возвращает: S; None — S = Q (глубины хватает везде). Ошибок нет.
pub fn s_of(q: Decimal, here: Option<Decimal>, there: Option<Decimal>) -> Option<Decimal> {
    let s = here.unwrap_or(q).min(there.unwrap_or(q)).min(q);
    (s < q).then_some(s)
}

/// Оценка цели на S (см. шапку), будущее в куче. Принимает: ядро, сделку (Q = deal.qty), цель, монету, кошелёк цели,
/// глубину здесь F_h (None — на всё). Возвращает: AtS; None — S = Q (прежний путь) или глубину / оценку / котировку
/// здесь на S не получить.
/// Ошибок нет.
pub fn eval<'a>(
    core: &'a Core,
    deal: &'a Deal,
    to: &'a VenueId,
    a: &'a Asset,
    acc: Option<&'a DexAccountId>,
    f_h: Option<Decimal>,
    leg: &'a Leg,
) -> Pin<Box<dyn Future<Output = Option<AtS>> + Send + 'a>> {
    Box::pin(async move {
        let q = deal.qty;
        let f_t = depth(core, deal, to, a, acc, leg).await;
        let s = s_of(q, f_h, f_t)?;
        let there = value_in(core, &deal.at, to, a, q, acc, Some(s), None, leg)
            .await
            .ok()?
            .0;
        // Котировки здесь на S нет — сравнивать не с чем: оценки нет (цель не оценена, не «лучше вслепую»).
        let here = super::relay_part::quote_at(core, deal, s, !leg.open).await?;
        Some(AtS { s, there, here })
    })
}

/// Глубина цели F_t в монетах отправителя (None — на всё количество или не получить). Ошибок нет.
async fn depth(
    core: &Core,
    deal: &Deal,
    to: &VenueId,
    a: &Asset,
    acc: Option<&DexAccountId>,
    leg: &Leg,
) -> Option<Decimal> {
    let q = deal.qty;
    let (arrive, _, units) = leg.arrival(core, (&deal.at, to), a, q).await.ok()?;
    let gw = core.inner.deps.gw.get_as(to, acc).await.ok()?;
    let on = super::venue_ticker::on_venue(core, a, to);
    let fill = super::ask::Ask::of_coin(gw.as_ref(), on, &leg.cash, None).fillable(Side::Sell, arrive).await.ok()?;
    // Решение 751: у биржи — лучший стакан.
    let fill = super::deep_book_rule::for_deal(deal, super::deep_book::fill(core, to, a, &leg.cash, arrive, fill)).await;
    if fill >= arrive || arrive <= Decimal::ZERO {
        return None;
    }
    // Решение 661 (Ф5): комиссия и налог уже вычтены из прихода всего Q — глубина переводится только единицами, без
    // доли «вывод / приход» (она завышала S: DEOD 36 363,16 при глубине 36 352,592).
    units.to_buy(fill).ok()
}

/// Оценка цели для выбора (автомат и кнопка): глубины здесь (F_h) или на цели не на всё — на S (eval), иначе — как
/// раньше value_parts на всё количество. Принимает: ядро, сделку, цель, монету, кошелёк цели, F_h (None — здесь на
/// всё), пару цели. Возвращает: (оценка или причина, (S, «здесь» на S) — если на части). Ошибок сверх оценки нет.
pub async fn parts(
    core: &Core,
    deal: &Deal,
    to: &VenueId,
    a: &Asset,
    acc: Option<&DexAccountId>,
    f_h: Option<Decimal>,
    leg: &Leg,
) -> (Result<Parts, String>, Option<(Decimal, Decimal)>) {
    if let Some(near) = super::return_depth::near(core, leg.deal(deal), to, a)
        && let Some(x) = after(core, deal, to, a, acc, f_h, near, leg).await
    {
        return x;
    }
    let r = value_in(core, &deal.at, to, a, deal.qty, acc, None, None, leg);
    let r = Box::pin(r).await.map(|(p, _)| p);
    if f_h.is_none() && r.is_ok() {
        return (r, None);
    }
    match eval(core, deal, to, a, acc, f_h, leg).await {
        Some(x) => (Ok(x.there), Some((x.s, x.here))),
        None if f_h.is_some() => (
            Err("оценка на доступной части не получена (решение 528)".to_string()),
            None,
        ),
        None => (r, None),
    }
}

type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Оценка цели: (части или причина, (S, «здесь» на S)) — ответ parts.
type Priced = (Result<Parts, String>, Option<(Decimal, Decimal)>);

/// Что делает: оценка цели после соседей, в куче. Принимает: как parts и соседей. Возвращает: None — прежним путём.
#[allow(clippy::too_many_arguments)]
pub fn after<'a>(core: &'a Core, deal: &'a Deal, to: &'a VenueId, a: &'a Asset, acc: Option<&'a DexAccountId>, f_h: Option<Decimal>, near: Near, leg: &'a Leg) -> Boxed<'a, Option<Priced>> {
    Box::pin(async move {
        let x = near.off.clone().map(|off| super::return_depth::Ahead::new(off, leg));
        let first = match &x { Ok(x) => priced(core, deal, to, a, acc, f_h, x, leg).await, Err(e) => Err(e.clone()) };
        let (got, text) = match first {
            Ok((Ok(p), at)) => {
                let left = if p.crowded { ", нам там ничего не осталось".to_string() } else { format!(", наших {} из {}", at.map_or(deal.qty, |x| x.0), deal.qty) };
                let text = format!("выручка после них {}{left}", leg.d().map_or_else(|| super::quote_unit::amount(core, to, p.net), |d| crate::notify::human::amount(p.net, d)));
                (Some((Ok(p), at)), text)
            }
            Ok((Err(e), at)) => (Some((Err(e.clone()), at)), format!("оценки нет: {e}")),
            Err(e) => {
                // Снимок биржи уже взят — оценка без соседей по нему же, второго запроса нет.
                let same = match x.ok().filter(|x| !x.no_book()) {
                    Some(x) => Some(priced(core, deal, to, a, acc, f_h, &x.alone(), leg).await.unwrap_or_else(|e| (Err(e), None))),
                    None => None,
                };
                (same, format!("посчитать с ними не вышло ({e}) — оценка как без них"))
            }
        };
        let off = near.off.map_or("?".into(), |x| x.normalize().to_string());
        let text = format!("{}: на {} раньше нас продадут наши сделки {} — {off} {}; {text}", deal.id, to.0, near.ids, a.ticker);
        core.inner.deps.log(Level::Info, "core.relay", Some(&to.0), text, None).await;
        got
    })
}

/// Тело after. Ошибка — посчитать не вышло.
#[allow(clippy::too_many_arguments)]
async fn priced(core: &Core, deal: &Deal, to: &VenueId, a: &Asset, acc: Option<&DexAccountId>, f_h: Option<Decimal>, x: &super::return_depth::Ahead, leg: &Leg) -> Result<Priced, String> {
    let (mut p, part) = match value_in(core, &deal.at, to, a, deal.qty, acc, f_h, Some(x), leg).await {
        Ok(got) => got,
        // Биржа без снимка (сеть, минимум, стакана нет): причина та же, что без соседей, второго запроса нет.
        Err(e) if x.no_book() && super::trade_ops::kind(core, to) == Ok(VenueKind::Cex) => return Ok((Err(e), None)),
        Err(e) => return Err(e),
    };
    if p.net <= Decimal::ZERO {
        // Виноваты ли соседи: та же оценка по тому же снимку без них.
        let (own, _) = value_in(core, &deal.at, to, a, deal.qty, acc, f_h, Some(&x.alone()), leg).await?;
        p.crowded = own.net > Decimal::ZERO;
        return Ok((Ok(p), None));
    }
    let Some(s) = part.or(f_h).filter(|s| *s < deal.qty) else { return Ok((Ok(p), None)) };
    let here = super::relay_part::quote_at(core, deal, s, !leg.open).await.ok_or("котировки здесь на доступной части нет")?;
    Ok((Ok(p), Some((s, here))))
}

/// Выбор кнопки на S (чистая функция, порога нет — решение судьи В2): лучшая цель с выручкой > 0 — по разнице
/// «цель − здесь» (здесь — на её S, иначе общая); цель лучше, если «здесь» нет или выручка цели больше. Без S у всех —
/// то же, что manual_relay::pick. Принимает: «здесь» (общая), цели (площадка, выручка, «здесь» на S). Ошибок нет.
pub fn pick_s(
    here: Option<Decimal>,
    targets: &[(VenueId, Decimal, Option<Decimal>)],
) -> super::manual_relay::Pick {
    let key = |v: Decimal, h: Option<Decimal>| v - h.or(here).unwrap_or(Decimal::ZERO);
    let best = targets
        .iter()
        .filter(|(_, v, _)| *v > Decimal::ZERO)
        .max_by(|a, b| key(a.1, a.2).cmp(&key(b.1, b.2)));
    match best {
        Some((to, v, h)) if h.or(here).is_none_or(|x| *v > x) => {
            super::manual_relay::Pick::There(to.clone(), *v)
        }
        _ => super::manual_relay::Pick::Here,
    }
}
