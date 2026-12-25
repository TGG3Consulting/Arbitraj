//! Файл: core/size_loss_note.rs
//! Что делает: счётчики короткой проверки убытка (решение 644, часть Б) и запись size.loss_check в журнал раз в минуту:
//! - enough, open — отказы полного подбора: проверки хватило бы / не хватило;
//! - wrong — подбор кандидата принял, а проверка отклонила бы; found — отказал, но среди его объёмов был проходящий пороги
//!   (не прошла, например, финальная котировка). Оба — по классам size_loss_why.rs;
//! - cut — подбор не полный: timeout (общий срок), early (ранний выход 337), soft (мягкий срок), capped (size.max_evals),
//!   stop (сбой). Такой отказ ни в enough, ни в open не идёт;
//! - na — не проверялись.
//!
//! Классы price, sum, gas, unseen и rfq — ещё и отдельная запись Warn с направлением и режимом маршрута. Сумм в записях нет.
//! Кто вызывает: core/size_loss_run.rs.
//! От чего зависит: core/{size_loss, size_loss_why, size_rule_note (Minute), profit, deps}.rs. Настройки: нет.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::json;

use crate::core::types::Direction;
use crate::storage::journal::Level;

use super::engine::Core;
use super::profit::Verdict;
use super::size_loss_run::{Held, Loss, NAME};
use super::size_loss_why::Past;
use super::size_rule_note::Minute;

/// Класс → сколько.
type By = BTreeMap<&'static str, u64>;

/// Счётчики с прошлой записи (см. шапку).
#[derive(Default, Debug, PartialEq)]
pub struct Sum {
    pub enough: u64,
    pub open: u64,
    /// Принятые подбором, которых проверка и не отклоняла.
    pub accepted: u64,
    pub wrong: By,
    pub found: By,
    pub cut: By,
    pub na: By,
    /// Объёмов посчитано сверх подбора.
    pub added: u64,
}

impl Sum {
    /// Что делает: учитывает один ответ. Принимает: итог проверки, ответ подбора, класс принятого объёма, который проверка
    /// отклонила бы. Возвращает: объём за пределом проверки, если он был. Ошибок нет.
    pub fn add(&mut self, held: &Held, v: &Verdict, taken: Option<Past>) -> Option<Past> {
        self.added += u64::from(held.added);
        let (enough, found) = match (&held.loss, v) {
            (Loss::Na(class), _) => {
                *self.na.entry(class).or_default() += 1;
                return None;
            }
            (Loss::Open, Verdict::Accept(_)) => {
                self.accepted += 1;
                return None;
            }
            (Loss::Enough(..), Verdict::Accept(_)) => {
                let past = taken?;
                *self.wrong.entry(past.class).or_default() += 1;
                return Some(past);
            }
            (Loss::Enough(..), _) => (true, held.found),
            (Loss::Open, _) => (false, None),
        };
        match (found, held.cut) {
            (Some(past), _) => *self.found.entry(past.class).or_default() += 1,
            (None, Some(cut)) => *self.cut.entry(cut).or_default() += 1,
            (None, None) if enough => self.enough += 1,
            (None, None) => self.open += 1,
        }
        found
    }
}

static SUM: Mutex<Option<Sum>> = Mutex::new(None);
static EVERY: Minute = Minute::new();

/// Расчёт с проверкой брошен по общему сроку. Ошибок нет.
pub(super) fn timeout() {
    let mut slot = SUM.lock().unwrap_or_else(|p| p.into_inner());
    let cut = &mut slot.get_or_insert_default().cut;
    *cut.entry("timeout").or_default() += 1;
}

/// Что делает: сверяет проверку с ответом подбора и считает. Принимает: ядро, направление, итог проверки, ответ, класс
/// принятого объёма (как Sum::add). Записи — отдельной задачей. Ошибок нет.
pub(super) fn settle(core: &Core, d: &Direction, held: &Held, v: &Verdict, taken: Option<Past>) {
    let (past, done) = {
        let mut slot = SUM.lock().unwrap_or_else(|p| p.into_inner());
        let past = slot.get_or_insert_default().add(held, v, taken);
        let due = EVERY.due();
        (past, due.map(|sec| (sec, slot.take().unwrap_or_default())))
    };
    let past = past.filter(Past::loud);
    if past.is_none() && done.is_none() {
        return;
    }
    let taken = matches!(v, Verdict::Accept(_));
    let (core, d) = (core.clone(), d.clone());
    tokio::spawn(async move {
        if let Some(past) = past {
            warn(&core, &d, past, taken).await;
        }
        if let Some((sec, s)) = done {
            report(&core, sec, s).await;
        }
    });
}

async fn warn(core: &Core, d: &Direction, past: Past, taken: bool) {
    let (coin, a, b) = (&d.asset.ticker, &d.buy_on.0, &d.sell_on.0);
    let who = if taken {
        "принятого"
    } else {
        "кандидата с проходящим объёмом"
    };
    let class = past.class;
    let text = format!("короткая проверка отклонила бы {who}: {coin} {a} → {b}, причина {class}");
    let data = json!({
        "coin": coin,
        "buy_on": a,
        "sell_on": b,
        "why": class,
        "accepted": taken,
        "route_mode": past.mode,
    });
    let deps = &core.inner.deps;
    deps.log(Level::Warn, NAME, None, text, Some(data)).await;
}

async fn report(core: &Core, seconds: u64, s: Sum) {
    let all = |by: &By| by.values().sum::<u64>();
    let text = format!(
        "короткая проверка убытка (count): отказов хватило бы {}, не хватило {}; отклонила бы принятых {}, с проходящим \
         объёмом {}; подбор не полный {}",
        s.enough,
        s.open,
        all(&s.wrong),
        all(&s.found),
        all(&s.cut)
    );
    let data = json!({
        "seconds": seconds,
        "enough": s.enough,
        "open": s.open,
        "accepted": s.accepted,
        "wrong": s.wrong,
        "found": s.found,
        "cut": s.cut,
        "na": s.na,
        "points_added": s.added,
    });
    let deps = &core.inner.deps;
    deps.log(Level::Info, NAME, None, text, Some(data)).await;
}
