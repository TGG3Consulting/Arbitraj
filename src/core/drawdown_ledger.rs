//! Файл: core/drawdown_ledger.rs
//! Что делает: решение 414 — своё и чужое по учёту сделок для слепка направления (плановые затраты возврата и «не
//! вернулось» — drawdown_pending.rs). Смотрит только сделки набора unsettled.rs (не закрытые, кроме «Беру на себя», или с
//! незаконченным возвратом USDT / выручкой, ждущей общего возврата группы докупки) — те же, что резерв возвратов
//! (cash_return_hold.rs) и монеты других сделок на счёте (remain_others.rs). Пара сделки — по направлению (day_pair.rs).
//!
//! СВОЁ (сделки этой пары) — деньги, ушедшие с площадки покупки и ещё не вернувшиеся на неё:
//! - закрыта / «Беру на себя» с незаконченным возвратом: выручка, ждущая общего возврата группы (Deal.group.wait) +
//!   незаконченные части возврата («идёт», «ждёт повтора», «не вернулись» — без принятых площадкой выводов; решения
//!   138, 227; drawdown_pending.rs unreturned) — её итог уже в итоге дня; обмен валют на площадке покупки (решение 770) — нет: деньги на счёте;
//! - остановлена (Halted): вложено + её оценка в итоге дня (решения 53, 152) − выручка продаж на самой площадке
//!   покупки (она уже на счёте);
//! - идёт (покупка, перевод, продажа, застрявшая, ждёт человека): вложено − выручка продаж на площадке покупки (итог
//!   ещё не известен — по вложенному; когда станет известен, войдёт в итог пары).
//!
//! «Беру на себя» без незаконченного возврата в своё не входит (ревью t199, мелкое 2): её нет в наборе unsettled —
//! монеты у человека, на счёт бота сами не вернутся; «Вернуть боту» переносит долю оценки в новую сделку
//! (daily_load.rs transfer), и счёт старой «вложено + оценка» рядом с новой дал бы вложенное дважды. Её оценка и
//! поправки — в итоге пары после слепка, как у итога пары решения 258.
//!
//! ЧУЖОЕ (сделки других пар, чей дом — другой счёт) — их USDT на ЭТОМ счёте: у закрытых — строки резерва возвратов
//! cash_return_hold.rs (уже без принятых площадкой выводов), у идущих и остановленных — выручка их продаж на этом счёте.
//! Сделки других пар с тем же счётом покупки (BingX → DEX и BingX → биржа делят счёт BingX) — общий котёл, не чужое.
//!
//! Решение 770: всё — в валюте сети D. Своё — по K входа сделки; чужое на бирже с несколькими валютами — по K слепка (drawdown_cash.rs).
//! Остановленная сделка, чья сумма ждёт K, — как идущая: вложенное минус выручка дома. Деньги в валютах без K — отдельно, сырыми (Count.missing).
//! Кто вызывает: drawdown_snap.rs (count_in, active), drawdown_pending.rs (pair_fn).
//! От чего зависит: unsettled.rs, cash_return_hold.rs, cash_return_parts.rs, day_pair.rs (of_kinds), deal.rs,
//! drawdown_fact.rs (Place), drawdown_pending.rs, drawdown_cash.rs, proceeds_ledger.rs (waits_k).
//! Настройки: нет.

use std::collections::{BTreeMap, HashSet};

use rust_decimal::Decimal;

use crate::gateway::contract::VenueKind;

use super::deal::{Deal, Step};
use super::drawdown_fact::Place;
use super::engine::{Core, lk, rd};

/// Своё и чужое направления по учёту.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Count {
    /// Идущие сделки пары (ID) — пусто: слепок «чистый».
    pub active: Vec<String>,
    pub own_usd: Decimal,
    pub own: Vec<(String, Decimal)>,
    pub foreign_usd: Decimal,
    pub foreign: Vec<(String, Decimal)>,
    /// Плановые затраты возврата USDT сделок пары.
    pub pending_cost: Decimal,
    /// Решение 770: свои деньги на счёте в валютах без K, сырыми (Snap.missing).
    pub missing: Vec<(String, Decimal)>,
}

/// Выручка продаж сделки на счёте `pl` (продано × цена − комиссия деньгами) в валюте сети: по K входа сделки (решение 770). K нет — продажи нет
/// ни в выручке сделки, ни здесь. Ошибок нет.
pub fn on_place(d: &Deal, pl: &Place, quote: &str) -> Decimal {
    d.sells
        .iter()
        .filter(|s| pl.same(&s.request.venue, d.dex_account.as_ref()))
        .filter_map(|s| super::deal_cash::net_value(d, s, quote).ok())
        .sum()
}

/// Что делает: своё у сделки пары (см. шапку). Принимает: сделку, площадку покупки, котируемую монету. Ошибок нет.
pub fn own_of(d: &Deal, pl: &Place, quote: &str) -> Decimal {
    match d.step {
        Step::Closed | Step::TakenOver => super::drawdown_pending::unreturned(d),
        // Решение 770: сумма ждёт K — итог неизвестен, вложенное — капитал в пути, как у идущей (в итоге дня такой сделки нет: daily.rs).
        Step::Halted if super::proceeds_ledger::waits_k(d) => d.invested - on_place(d, pl, quote),
        Step::Halted => d.invested + d.provisional_usd.unwrap_or_default() - on_place(d, pl, quote),
        _ => d.invested - on_place(d, pl, quote),
    }
}

/// Пара сделки по видам площадок (снимок видов и пар циклов по сетям — без замка видов под замком сделок; аудит
/// Base/Ethereum: у направлений с DEX другой сети — пара с сетью, как day_pair::of_direction). Ошибок нет.
pub(super) fn pair_fn(core: &Core) -> impl Fn(&Deal) -> String {
    let kinds = rd(&core.inner.kinds).clone();
    // Сеть каждой площадки DEX (канонический вид) — до замка сделок.
    let tags: Vec<(String, Option<crate::core::types::ChainId>)> = kinds
        .iter()
        .filter(|(_, k)| *k == VenueKind::Dex)
        .map(|(v, _)| (v.0.clone(), super::day_pair_cycle::tag(core, v)))
        .collect();
    move |d: &Deal| {
        let is_dex = |v: &str| tags.iter().any(|(id, _)| id == v);
        let p = super::day_pair::of_kinds(&d.direction, is_dex);
        let dex = [&d.direction.buy_on, &d.direction.sell_on]
            .into_iter()
            .find(|v| is_dex(&v.0));
        match (super::day_pair::kind_of(&p), dex) {
            (Some(k), Some(v)) => {
                let tag = tags
                    .iter()
                    .find(|(id, _)| *id == v.0)
                    .and_then(|(_, t)| t.clone());
                super::day_pair_cycle::with_chain(p, k, tag.as_ref())
            }
            _ => p,
        }
    }
}

/// Что делает: своё и чужое пары `p` на её площадке покупки (см. шапку). Принимает: ядро, id пары, площадку
/// покупки, котируемую монету площадки. Возвращает: Count. Ошибок нет. Замки: deals, затем отдельно — резерв
/// возвратов (cash_return_hold.rs берёт свои), не вложенно.
pub fn count(core: &Core, p: &str, pl: &Place, quote: &str) -> Count {
    count_in(core, p, pl, quote, None)
}

/// count с деньгами биржи по валютам (решение 770: `money`): чужое на счёте — в каждой из них, по K слепка. None — валюта одна. Ошибок нет.
pub(super) fn count_in(core: &Core, p: &str, pl: &Place, quote: &str, money: Option<&super::drawdown_cash::Cash>) -> Count {
    let pair = pair_fn(core);
    let ids = super::unsettled::ids(core);
    let mut c = Count { missing: money.map(|m| m.lacks(pl)).unwrap_or_default(), ..Count::default() };
    // Чужое и уже посчитанное вложенным — не свои деньги и в валюте без K.
    let less = |c: &mut Count, d: &Deal, own: bool| {
        let Some(m) = money else { return };
        c.missing.iter_mut().for_each(|(cur, x)| *x -= m.raw(d, pl, cur, own));
    };
    let mut others: HashSet<String> = HashSet::new();
    let mut foreign: BTreeMap<String, Decimal> = BTreeMap::new();
    {
        let deals = lk(&core.inner.deals);
        for d in ids.iter().filter_map(|id| deals.get(id)) {
            if !super::unsettled::keep(d) {
                continue;
            }
            if pair(d) == p {
                c.active.push(d.id.clone());
                if !matches!(d.step, Step::Closed | Step::TakenOver) {
                    less(&mut c, d, true);
                }
                let o = own_of(d, pl, quote);
                if !o.is_zero() {
                    c.own.push((d.id.clone(), o));
                    c.own_usd += o;
                }
                c.pending_cost += super::drawdown_pending::pending_cost(d);
            } else if !pl.same(&d.direction.buy_on, d.dex_account.as_ref()) {
                others.insert(d.id.clone());
                // Решение 770: выручка сделки, ждущей K, уже в резерве возвратов (cash_return_hold.rs) — второй раз не считается.
                let reserved = d.cash.as_ref().is_some_and(|c| c.closing.is_some()) && pl.venue != d.direction.buy_on;
                if !matches!(d.step, Step::Closed | Step::TakenOver) && !reserved {
                    less(&mut c, d, false);
                    let f = money.map_or_else(|| on_place(d, pl, quote), |m| m.on_place(d, pl));
                    if f > Decimal::ZERO {
                        *foreign.entry(d.id.clone()).or_default() += f;
                    }
                }
            }
        }
    }
    let held = match money {
        Some(m) => m.held(core, pl),
        None => {
            let h = super::cash_return_hold::held(core, &pl.venue, pl.acc.as_ref(), quote);
            h.lines.into_iter().map(|(id, _, a)| (id, a)).collect()
        }
    };
    for (id, a) in held.into_iter().filter(|(id, _)| others.contains(id)) {
        *foreign.entry(id).or_default() += a;
    }
    for (cur, x) in c.missing.iter_mut() {
        let there = super::cash_return_hold::lying(core, &pl.venue, pl.acc.as_ref(), cur);
        *x -= there.iter().filter(|(id, _)| others.contains(id)).map(|l| l.1).sum::<Decimal>();
    }
    c.missing.retain(|(_, x)| !x.is_zero());
    c.foreign_usd = foreign.values().copied().sum();
    c.foreign = foreign.into_iter().collect();
    c.active.sort();
    c.own.sort();
    c
}

/// Что делает: идущие сделки пары (набор unsettled, keep) — пусто: можно снимать «чистый» слепок. Принимает: ядро, id
/// пары. Возвращает: ID сделок. Ошибок нет. Замки: deals (коротко).
pub fn active(core: &Core, p: &str) -> Vec<String> {
    let pair = pair_fn(core);
    let ids = super::unsettled::ids(core);
    let deals = lk(&core.inner.deals);
    ids.iter()
        .filter_map(|id| deals.get(id))
        .filter(|d| super::unsettled::keep(d) && pair(d) == p)
        .map(|d| d.id.clone())
        .collect()
}
