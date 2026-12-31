//! Файл: core/cash_return_state/restart.rs
//! Что делает: решение 624 — возврат USDT закрытой сделки, прерванный перезапуском (часть «идёт», задача потеряна с памятью):
//! 1. приход уже привязан к этому переводу (restart/claim.rs) — «вернулись» на его сумму;
//! 2. площадка вывод приняла — состояние «проверяем» (часть остаётся «идёт»: ни сам, ни кнопкой её не послать), дошёл ли он,
//!    бот выясняет фоном (rounds.rs), запуск не ждёт: дошёл — «вернулись», отклонён или не доказано — «не вернулись»;
//!    не доказано — бот продолжает искать редко, и после следующего запуска тоже: нашёл — закрывает запись сам;
//! 3. площадка вывод не подтверждала — сразу «не вернулись, мог уйти — проверьте» (решение 611);
//! 4. решение 770: вывода точно не просили (впереди был обмен, `unasked`) — «ждёт повтора»: дальше ведут повторы (cash_return_retry.rs);
//!    обмен валют (Converting) остаётся как записан — его продолжает сам обмен.
//!
//! Новых переводов отсюда нет. Извещения — одно на все сделки круга, записи с кнопками — у каждой сделки. «Нашёл» и «Перегнать»
//! правят часть под одним замком учёта: кто второй — не делает ничего.
//! Кто вызывает: core/ledger_load.rs (part, start), rounds.rs (open), restart/press.rs. От чего зависит: rounds.rs, search.rs,
//! restart/{claim,close,told}.rs, silence.rs. Настройки: нет.

use crate::core::cash_accepted::Accepted;
use crate::core::cash_return_parts::{all, part as part_at, put};
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::types::VenueId;
use crate::gateway::urgency::{Urgency, scope};

use super::late::silence::Watch;
use super::rounds::Rounds;
use super::search::{Found, Lost};
use super::{CHECK, UsdtReturn, Why};

mod claim;
mod close;
pub mod press;
mod told;

use close::{close, failed};
use told::Told;

/// Возвраты, прерванные перезапуском.
#[derive(Default)]
pub struct Batch {
    check: Vec<Lost>,
    /// Срок вышел до перезапуска: часть уже «не вернулись», ищем редко.
    slow: Vec<Lost>,
    told: Told,
}

/// Начало строки хронологии о проверке.
const CHECKING: &str = "Возврат USDT прерван перезапуском";

/// Вывод части для поиска. Принимает: ядро, сделку, принятый вывод, куда шёл. Ошибок нет.
fn lost(core: &Core, d: &Deal, a: &Accepted, to: &VenueId) -> Lost {
    let last = d.timeline.iter().rev().find(|(_, t)| !t.starts_with(CHECKING)).map_or(d.started_at, |x| x.0);
    Lost {
        deal: d.id.clone(),
        relay: a.relay.clone(),
        from: a.from.clone(),
        to: to.clone(),
        acc: crate::core::dex_account::of(core, d).ok().flatten(),
        chain: crate::core::cex_net::of_deal(&core.inner.deps.settings, d).cloned(),
        qty: a.qty,
        part: a.part,
        no: a.no,
        cur: crate::core::cash_return_drift::own(core, d, (&a.from, to), a.cur.as_deref()),
        clue: a.clue.clone(),
        since: d.started_at,
        last,
    }
}

/// Прерванные части сделки из базы (см. шапку). Принимает: ядро, сделку, куда собрать. Возвращает: true — сделка изменена
/// (сохранить). Ошибок нет.
pub fn part(core: &Core, d: &mut Deal, batch: &mut Batch) -> bool {
    let home = d.direction.buy_on.clone();
    let mut changed = resumed(d);
    let left: Vec<(UsdtReturn, VenueId, bool)> = all(d)
        .into_iter()
        .filter_map(|p| match p {
            UsdtReturn::Pending { to, .. } => Some((p.clone(), to.clone(), true)),
            UsdtReturn::NotReturned { .. } => Some((p.clone(), home.clone(), false)),
            UsdtReturn::Retrying { .. } | UsdtReturn::Converting { .. } | UsdtReturn::Done { .. } | UsdtReturn::Manual { .. } => None,
        })
        .collect();
    for (p, to, going) in &left {
        let found = d.usdt_accepted.iter_mut().find(|a| a.is_of(p));
        let first = match found {
            Some(a) if *going => !std::mem::replace(&mut a.checking, true),
            _ => false,
        };
        let accepted = d.usdt_accepted.iter().find(|a| a.is_of(p)).cloned();
        changed |= *going;
        match (accepted, *going) {
            (Some(a), true) => {
                if first {
                    d.note(format!("{CHECKING}: проверяем, дошёл ли вывод {} — до ответа новых переводов нет", a.relay));
                }
                batch.check.push(lost(core, d, &a, to));
            }
            (Some(a), false) => batch.slow.push(lost(core, d, &a, to)),
            (None, true) => {
                let why = format!("возврат прерван перезапуском — {CHECK}");
                let spot = p.spot();
                let unit = crate::core::proceeds_ledger::unit_in(core, d, &spot);
                batch.told.bad.push(failed(d, (&spot, p.amount()), Why::maybe(&why), unit));
            }
            (None, false) => {}
        }
    }
    changed
}

/// Решение 770: части, чьего вывода ещё не просили (Pending с unasked), — «ждёт повтора» с нуля: деньги точно на месте. Возвращает: true — были.
/// Ошибок нет.
fn resumed(d: &mut Deal) -> bool {
    let mut held: Vec<UsdtReturn> = vec![];
    for p in all(d) {
        if let UsdtReturn::Pending { amount, to, unasked: true, .. } = p {
            held.push(UsdtReturn::wait_retry(*amount, p.spot(), to.clone(), 0, "перезапуск до запроса вывода".into()));
        }
    }
    let any = !held.is_empty();
    for state in held {
        d.note(format!("{CHECKING}: вывода ещё не просили, деньги на {} — перегон продолжится сам", state.venue().0));
        put(d, state);
    }
    any
}

/// Вывод ещё не выяснен и часть никто не решил: та же сумма, та же принятая попытка. Под замком учёта. Ошибок нет.
fn unsolved(d: &Deal, x: &Lost) -> bool {
    let waits = part_at(d, &x.spot()).is_some_and(|p| match p {
        UsdtReturn::Pending { amount, .. } | UsdtReturn::NotReturned { amount, .. } => *amount == x.part,
        UsdtReturn::Retrying { .. } | UsdtReturn::Converting { .. } | UsdtReturn::Done { .. } | UsdtReturn::Manual { .. } => false,
    });
    waits && d.usdt_accepted.iter().any(|a| a.relay == x.relay)
}

/// То же по учёту. Ошибок нет.
pub(super) fn open(core: &Core, x: &Lost) -> bool {
    lk(&core.inner.deals).get(&x.deal).is_some_and(|d| unsolved(d, x))
}

impl Batch {
    /// Закрытая сделка, чьё отложенное deal.closed ещё не ушло (обрыв до отправки или возврат закончен сейчас), — в сводку.
    pub fn closed(&mut self, d: &Deal) {
        self.told.closed.extend(crate::core::deal_closed::ready(d).map(|why| (d.clone(), why)));
    }

    /// Запуск поиска отдельной задачей; сделки уже в учёте. Ошибок нет.
    pub fn start(self, core: &Core) {
        let (core, Batch { check, slow, mut told }) = (core.clone(), self);
        let watch = Watch::new(&core, &check);
        tokio::spawn(scope(Urgency::Check, async move {
            let mut left = vec![];
            for x in check {
                match claim::credited(&core, &x).await {
                    Some(credited) => {
                        let r = crate::core::deal_return_cost::Relayed {
                            sent: x.qty,
                            credited,
                            fee_usd: None,
                            fee_note: None,
                        };
                        close(&core, &x, Found::Credited(r), &mut told).await;
                    }
                    None => left.push(x),
                }
            }
            told.send(&core).await;
            let mut rounds = Rounds::new(left, slow, watch);
            while let Some(list) = rounds.next(&core).await {
                let mut told = Told::default();
                for (x, found) in list {
                    close(&core, &x, found, &mut told).await;
                }
                told.send(&core).await;
                rounds.watch.tell(&core).await;
            }
        }));
    }
}
