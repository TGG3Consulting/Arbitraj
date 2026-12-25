//! Файл: core/credit_foreign.rs
//! Что делает: решение 660 (вынесено из credit_queue.rs — размер файла) — посторонние монеты на счёте биржи, где ждут доли:
//! - unexplained — сколько на счёте сверх всего, что бот может объяснить: записей всех ждущих, сделок в пути сюда,
//!   резерва и пыли открытых сделок. Больше нуля — ручной депозит или хвосты (credit_recover_try.rs решает, что это);
//! - seen_before — ничьи монеты в момент взвода сторожа, пока депозита сделки не видно;
//! - rest_outsider (ответ владельца В1) — прежний остаток счёта для решения остатков в тихий момент.
//!
//! Кто вызывает: credit_recover_try.rs, credit_visible_text.rs, credit_rest_lock.rs, tests/credit_queue_660_gtai.rs.
//! От чего зависит: credit_queue.rs (parts, prefix, early), credit_apply.rs (input), credit_split.rs, credit_fact.rs,
//! remain_others.rs, engine.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::credit_queue::{early, parts, prefix};
use super::credit_split::split;
use super::deal::Deal;
use super::engine::{Core, lk};
use super::remain_others::Others;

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

/// Что делает: сколько монет счёта не относится ни к подтверждённым, ни к ранним ждущим, ни к резерву, — для взвода
/// сторожа, пока депозита сделки не видно: это посторонние (снимок прежних — внутри). Принимает: ядро, сделку, факт,
/// других. Возвращает: монет, не меньше 0. Ошибок нет.
pub fn seen_before(core: &Core, deal: &Deal, fact: Decimal, o: &Others) -> Decimal {
    let full = super::credit_apply::input(core, deal, fact, o);
    let p = parts(core, deal, o);
    let first = early(&full, deal, &p.later);
    (fact - full.confirmed - p.reserve - first).max(Decimal::ZERO)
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
