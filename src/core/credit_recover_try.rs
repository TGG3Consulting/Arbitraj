//! Файл: core/credit_recover_try.rs
//! Что делает: решение 660 — одна попытка вернуть в работу сделку, чья доля решилась по раннему снимку баланса (депозита
//! ещё не было видно). Общая для сторожа после предела (credit_visible_watch.rs) и круга сверки (credit_recover.rs).
//! Виды (credit_recover_kind.rs — по копии сделки в алерте и записи в памяти):
//! - Zero — доля 0: сделка в памяти ждёт доли; Short — доля меньше записи, ничего не продано, остатка нет. Проба под
//!   замком счёта: очередь зачислений покрыта и необъяснённых монет нет → сделка снова «ждёт доли» и идёт в продажу;
//! - Rest — остаток «не присвоено» и у копии, и в памяти: счёт тихий и распределение даёт больше количества → возврат,
//!   остаток решает credit_rest::for_button;
//! - Stale — доля уже решена в памяти (совместно, credit_rest_lock.rs), а копия в алерте прежняя → возврат по памяти;
//! - Halted — остановлена (перезапуск во время ожидания) и ждёт доли: доля решается под замком, сделка остаётся
//!   остановленной, продаёт человек кнопкой; уведомление deal.credit_visible. Счёт занят продажей — в другой круг.
//!
//! Необъяснённые монеты (ручной депозит) — Stop и Warn: сделку не возвращаем. Из них не составить ордера пары (dust.rs:
//! правила пары биржи, цена покупки сделки) — это пыль и прежние хвосты, а не депозит: возвращаем; правил пары нет — Stop,
//! а справочник пар биржи ещё не загружен — повторить позже.
//! Монета занята (coin_ride::held) — рано: ни чтения баланса, ни захвата алерта. Захват алерта — под замками сделок и
//! алертов вместе (порядок как в manual_own/claim.rs): отпечаток прежний, копия «наша», человек не касался — кнопка и
//! бот одну сделку дважды не берут. Порог убытка перегона считается заново на решённом количестве (sell_or_stuck).
//! Кто вызывает: credit_visible_watch.rs, credit_recover.rs, tests/credit_recover_660*.rs.
//! От чего зависит: credit_recover_kind.rs, coin_ride.rs (held), credit_lock.rs (fact_try), dust.rs, remain_read.rs, credit_queue.rs,
//! credit_foreign.rs, credit_decide.rs, credit_apply_report.rs, credit_rest_lock.rs (preview), credit_rest_value.rs,
//! credit_visible_resume.rs, credit_visible_watch.rs (print, touched), ledger.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::StuckAlert;
use crate::storage::journal::Level;

use super::credit_decide::Decided;
use super::credit_recover_kind::{Kind, for_probe, ours, waits};
use super::credit_visible_watch::{Print, print, touched};
use super::deal::Deal;
use super::engine::{Core, lk};
use super::remain_others::Others;

/// Итог попытки. Stop — с этим отпечатком больше не пробовать; NotYet — повторить позже.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tried {
    Done,
    NotYet,
    Stop,
}

/// Проба под замком счёта: Some(строка) — возвращать, None — рано; Err(необъяснённые монеты) — чужие.
type Probe = Result<Option<String>, Decimal>;

/// Что делает: проба вида под замком счёта (именованная — её видит сторож повторного взятия замка). Принимает: ядро,
/// сделку пробы (Zero, Short — «ждёт доли»; Rest — копия), вид, факт, других, ничьи монеты при взводе. Ошибок нет.
fn probe(
    core: &Core,
    d: &Deal,
    kind: Kind,
    r: Result<Decimal, String>,
    o: &Others,
    base: Decimal,
) -> Probe {
    let Ok(f) = r else { return Ok(None) };
    if kind == Kind::Rest {
        let q = super::credit_rest_lock::preview(core, d, f, o).unwrap_or_default();
        return Ok((q > d.qty).then(|| format!("остаток зачисления решается: {} → {q}", d.qty)));
    }
    if super::credit_queue::split_for(core, d, f, o, false).is_none() {
        return Ok(None);
    }
    let (n, allow) = super::credit_foreign::unexplained(core, d, f, o, base);
    if n > allow && !tiny(core, d, n) {
        // Справочник пар биржи ещё не загружен (старт): хвост это или депозит, не узнать — повторить позже.
        let known = crate::market_rd!(core.inner.market)
            .pairs_loaded_at(&d.at)
            .is_some();
        return if known { Err(n) } else { Ok(None) };
    }
    Ok(Some(format!("на счёте {f} при записи {}", d.qty)))
}

/// Из `n` монет не составить ордера пары (шапка). Цены покупки нет — только по шагу и минимальному количеству. Ошибок нет.
fn tiny(core: &Core, d: &Deal, n: Decimal) -> bool {
    // Решение 770: правила пары и цена — в одной валюте, валюте пары сделки здесь.
    let cash = super::deal_cash::pair_at(d, &d.at);
    let price = super::deal_cash::price_at(d, &d.at, &cash).unwrap_or_default();
    let on = super::venue_ticker::ticker_on(core, d.held_asset(), &d.at);
    super::dust::is_dust(core, &d.at, &on, &cash, n, price)
}

/// Что делает: одна попытка (шапка). Принимает: ядро, ID, вид, отпечаток алерта, ничьи монеты при взводе сторожа
/// (круг сверки — 0). Возвращает: Tried. Ошибок нет.
pub async fn attempt(core: &Core, id: &str, kind: Kind, p: &Print, base: Decimal) -> Tried {
    if kind == Kind::Halted {
        return Box::pin(halted(core, id)).await;
    }
    let copy = lk(&core.inner.alerts).get(&p.0).map(|(_, d)| d.clone());
    let Some(d) = copy.map(|c| for_probe(&c, kind)) else {
        return Tried::Stop;
    };
    if super::coin_ride::held(core, &super::coin_key::CoinKey::of(d.held_asset())) {
        return Tried::NotYet;
    }
    let mut why = "остаток уже решён совместно с другой сделкой".to_string();
    if kind != Kind::Stale {
        let f = |r, o: Others| probe(core, &d, kind, r, &o, base);
        match Box::pin(super::remain_read::with_fact(core, &d, f)).await {
            Ok(Some(t)) => why = t,
            Ok(None) => return Tried::NotYet,
            Err(n) => {
                let t = format!(
                    "{id}: на счёте на {n} больше записи депозита {} и всего учёта бота — чужие монеты, сделка \
                     не возвращается (решения 522, 660)",
                    d.qty
                );
                super::credit_visible_text::log(core, &d, Level::Warn, t);
                return Tried::Stop;
            }
        }
    }
    let Some((alert, mem)) = capture(core, &d, kind, p) else {
        return Tried::Stop;
    };
    let d = if kind == Kind::Stale { mem } else { d };
    if Box::pin(super::credit_visible_resume::resume(core, alert, d, &why)).await {
        Tried::Done
    } else {
        Tried::NotYet
    }
}

/// Захват алерта (шапка). Возвращает: алерт с копией и запись памяти; None — человек или другая кнопка успели раньше.
fn capture(core: &Core, d: &Deal, kind: Kind, p: &Print) -> Option<((StuckAlert, Deal), Deal)> {
    // Порог — до замков: он сам берёт замок сделок.
    let cap = super::credit_queue::enough(core, d);
    let deals = lk(&core.inner.deals);
    let mut alerts = lk(&core.inner.alerts);
    let mem = deals.get(&d.id)?;
    let (a, copy) = alerts.get(&p.0)?;
    if print(a) != *p || ours(copy, a, mem, cap) != Some(kind) || touched(&d.id) {
        return None;
    }
    Some((alerts.remove(&p.0)?, mem.clone()))
}

/// Что делает: остановленная сделка ждёт доли (Kind::Halted, шапка). Принимает: ядро, ID. Возвращает: Tried. Ошибок нет.
async fn halted(core: &Core, id: &str) -> Tried {
    let mem = lk(&core.inner.deals).get(id).cloned();
    let Some(mut d) = mem.filter(|d| waits(d) && !touched(id)) else {
        return Tried::Stop;
    };
    // На счёте идёт продажа другой сделки (её исход выясняют минутами) — круг сверки всех площадок её не ждёт.
    if super::credit_lock::fact_try(&d.at, d.held_asset()).is_none() {
        return Tried::NotYet;
    }
    let (before, mark) = (d.qty, Some((d.step, d.updated_at)));
    let (x, _, o) = Box::pin(super::credit_decide::locked(core, &mut d, false, mark)).await;
    let r = match x {
        Decided::Done(r) if !r.zero => r,
        Decided::NotYet | Decided::Unread(_) => return Tried::NotYet,
        Decided::Done(_) | Decided::Taken => return Tried::Stop,
    };
    // Доля уже в учёте памяти: оценка в итоге дня — по ней, в базу — текущая запись (человек мог взять сделку).
    Box::pin(super::credit_rest_value::revalue(core, id, before)).await;
    Box::pin(super::ledger::save_now(core, id)).await;
    Box::pin(super::credit_apply_report::report(core, &d, &o, r)).await;
    let deps = &core.inner.deps;
    let tg = format!(
        "Сделка {id}: депозит появился — доля дорешена по факту: {} {} на {}, сделка остановлена — продайте кнопкой \
         «Ручного управления»",
        d.qty, d.direction.asset.ticker, d.at.0
    );
    Box::pin(deps.notify("deal.credit_visible", Some(&d.at.0), &tg)).await;
    Tried::Done
}
