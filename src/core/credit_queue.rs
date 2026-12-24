//! Файл: core/credit_queue.rs
//! Что делает: решение 660 (инцидент GTAI 24.12.2026: три параллельных зачисления одной монеты на Gate) — очередь
//! ждущих доли на счёте биржи и единственная формула доли ждущей (split_for). Раньше доля была пропорцией пула по
//! записям ВСЕХ ждущих по одному снимку: сделка, чей депозит ещё не виден, забирала монеты соседней.
//! - Очередь сделки — ждущие, зачисленные раньше неё (CreditFact.at, при равенстве — ID), и она сама. Поздние ждущие
//!   во входе остаются с записью 0: монет не просят, но их снимок посторонних участвует в выборе (credit_split.rs).
//! - Резерв — монеты, которые могут быть чужими: остатки «не присвоено» других сделок и количество сделок с
//!   неизвестным исходом продажи; пул очереди уменьшается на него.
//! - Очередь покрыта (!split(очередь).over) — доля из split(очередь): свои монеты точно видны, соседи не при чём.
//! - Не покрыта: last = false — решения нет (ждать, credit_visible.rs); last = true (предел вышел, кнопка, настройки
//!   нет) — прежняя пропорция по всем ждущим (решение 413).
//! - Необъяснённое (unexplained) — сколько на счёте сверх всего, что бот может объяснить: записей всех ждущих,
//!   сделок в пути сюда, резерва и пыли открытых сделок. Больше нуля — ручной депозит: бот сам сделку не возвращает.
//! - rest_outsider (ответ владельца В1) — посторонние монеты для решения остатков в тихий момент (credit_rest_lock.rs).
//!
//! Кто вызывает: credit_decide.rs, credit_visible.rs, credit_visible_text.rs, credit_recover.rs, credit_recover_try.rs,
//! credit_halted.rs, credit_rest_lock.rs, manual_price_exec.rs, tests/credit_queue_660*.rs.
//! От чего зависит: credit_apply.rs (input), credit_split.rs, credit_fact.rs, coin_account.rs, unsettled.rs,
//! remain_others.rs, engine.rs.
//! Настройки: нет (допуск и удержание приходят в Input).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use super::credit_split::{Input, Split, split};
use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::remain_others::Others;

/// Что делает: ключ очереди — (время зачисления, ID). Принимает: сделку. Возвращает: None — записи зачисления на
/// площадке, где её монеты, нет. Ошибок нет.
pub fn key(d: &Deal) -> Option<(DateTime<Utc>, String)> {
    super::credit_fact::here(d).map(|c| (c.at, d.id.clone()))
}

/// Что известно памяти о других сделках счёта (шапка).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Parts {
    /// Ждущие доли, зачисленные позже этой сделки.
    pub later: Vec<String>,
    /// Резерв: остатки «не присвоено» других и количество сделок с неизвестным исходом продажи.
    pub reserve: Decimal,
    /// Количество сделок в пути на этот счёт.
    pub coming: Decimal,
    /// Пыль открытых сделок этой монеты на счёте (Deal.dust — в учёт количества не входит).
    pub dust: Decimal,
}

/// Что делает: собирает Parts из памяти. Замок сделок берётся здесь и отпускается до возврата: input и unsure берут
/// его сами (повторное взятие Mutex — взаимная блокировка). Принимает: ядро, сделку, учёт других. Ошибок нет.
pub fn parts(core: &Core, deal: &Deal, o: &Others) -> Parts {
    let own = key(deal);
    let coin = super::coin_account::key(&deal.at, deal.asset_at(&deal.at));
    let ids = super::unsettled::ids(core);
    let mut p = Parts {
        reserve: o.rests.iter().map(|x| x.2).sum(),
        ..Parts::default()
    };
    let deals = lk(&core.inner.deals);
    for w in &o.pending {
        let k = deals.get(&w.id).and_then(key);
        if own.is_some() && k > own {
            p.later.push(w.id.clone());
        }
    }
    for id in o
        .unclear
        .iter()
        .filter(|id| !o.rests.iter().any(|r| &r.0 == *id))
    {
        let Some(d) = deals.get(id) else { continue };
        if d.sale_unsure && d.at == deal.at {
            p.reserve += d.qty;
        } else {
            p.coming += d.qty;
        }
    }
    p.dust = ids
        .iter()
        .filter_map(|id| deals.get(id))
        .filter(|d| {
            d.id != deal.id
                && d.at == deal.at
                && !matches!(d.step, Step::Closed | Step::TakenOver)
                && super::coin_account::key(&d.at, d.asset_at(&d.at)) == coin
        })
        .map(|d| d.dust)
        .sum();
    p
}

/// Что делает: вход очереди — поздние ждущие с записью 0 (их снимки остаются), подтверждённые + резерв. Чистое.
/// Принимает: вход по всем ждущим, ID поздних, резерв. Возвращает: Input. Ошибок нет.
pub fn prefix(full: &Input, later: &[String], reserve: Decimal) -> Input {
    let mut i = full.clone();
    for p in i.pending.iter_mut().filter(|p| later.contains(&p.id)) {
        p.record = Decimal::ZERO;
    }
    i.confirmed += reserve;
    i
}

/// Что делает: решение доли ждущей сделки (шапка) — одна формула для решения, пробы, сверки и предпросмотра цены.
/// Принимает: ядро, сделку (ждёт доли), факт счёта, учёт других, last — ждать больше нельзя. Возвращает: None —
/// очередь не покрыта, ждать; Some — распределение с долей сделки. Ошибок нет.
pub fn split_for(core: &Core, deal: &Deal, fact: Decimal, o: &Others, last: bool) -> Option<Split> {
    let full = super::credit_apply::input(core, deal, fact, o);
    let p = parts(core, deal, o);
    let mut sp = split(&prefix(&full, &p.later, p.reserve));
    let all = split(&full);
    if sp.over {
        return last.then_some(all);
    }
    // Замер удержания — только однозначный по всему счёту (решение 413); монеты поздних ждущих — не «лишнее».
    sp.measurable = sp.measurable && all.measurable;
    sp.excess = sp.excess.min(all.excess);
    Some(sp)
}

/// Что делает: необъяснённое на счёте (шапка). Записи берутся целиком, без вычета удержания: запись — верхняя граница
/// того, что биржа могла зачислить. Снимка посторонних нет ни у одной ждущей — `base` (пул, который сторож видел до
/// появления депозита) считается посторонним. Принимает: ядро, сделку, факт, других, base. Возвращает: (необъяснённое,
/// допуск = запись × transfer.credit_amount_tolerance_pct); больше допуска — чужие монеты. Ошибок нет.
pub fn unexplained(
    core: &Core,
    deal: &Deal,
    fact: Decimal,
    o: &Others,
    base: Decimal,
) -> (Decimal, Decimal) {
    let full = super::credit_apply::input(core, deal, fact, o);
    let p = parts(core, deal, o);
    let pool = split(&prefix(&full, &p.later, p.reserve)).pool;
    let records: Decimal = full.pending.iter().map(|x| x.record).sum();
    let known = full.pending.iter().any(|x| x.outsider.is_some());
    let base = if known {
        Decimal::ZERO
    } else {
        base.max(Decimal::ZERO)
    };
    let own = super::credit_fact::here(deal).map_or(deal.qty, |c| c.record);
    (
        pool - records - p.coming - p.dust - base,
        own * full.tol_pct / Decimal::ONE_HUNDRED,
    )
}

/// Что делает: порог «доля короткая» — запись × (1 − ожидаемое удержание) × (1 − допуск), как over в credit_split.rs.
/// Принимает: ядро, сделку. Возвращает: монет. Ошибок нет.
pub fn enough(core: &Core, deal: &Deal) -> Decimal {
    let i = super::credit_apply::input(core, deal, Decimal::ZERO, &Others::default());
    let part = |pct: Decimal| (Decimal::ONE - pct / Decimal::ONE_HUNDRED).max(Decimal::ZERO);
    let record = super::credit_fact::here(deal).map_or(deal.qty, |c| c.record);
    record * part(i.hold_pct) * part(i.tol_pct)
}

/// Что делает: посторонние монеты для тихого момента (В1) — самый свежий снимок среди своей сделки и простаивающих с
/// остатком. Замок сделок — как в parts. Принимает: ядро, сделку, учёт других. Возвращает: монет; снимка нет — 0.
/// Ошибок нет.
pub fn rest_outsider(core: &Core, deal: &Deal, o: &Others) -> Decimal {
    let snap =
        |d: &Deal| super::credit_fact::here(d).and_then(|c| c.outsider.map(|q| (c.outsider_at, q)));
    let deals = lk(&core.inner.deals);
    let theirs = o
        .rests
        .iter()
        .filter(|r| r.3)
        .filter_map(|r| deals.get(&r.0))
        .filter_map(snap);
    snap(deal)
        .into_iter()
        .chain(theirs)
        .max_by_key(|x| x.0)
        .map_or(Decimal::ZERO, |x| x.1.max(Decimal::ZERO))
}
