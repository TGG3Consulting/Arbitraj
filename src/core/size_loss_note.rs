//! Файл: core/size_loss_note.rs
//! Что делает: счётчики короткой проверки убытка (решение 644, часть Б) и запись size.loss_check в журнал раз в минуту:
//! скольких отказов хватило бы нескольких объёмов и сколько раз подбор такого кандидата всё-таки принял — с причиной:
//! - price — цена DEX на принятом объёме лучше, чем у меньшего посчитанного; sum — чистая сумма лучше предела по соседу;
//! - gas — газ маршрута больше, чем у всех посчитанных; market — DEX ни при чём: к финальной котировке сменились стакан или курс.
//!
//! Каждый такой случай — ещё и отдельная запись Warn с направлением. Сумм в записях нет.
//! Кто вызывает: core/size_loss_run.rs.
//! От чего зависит: core/{size_loss, size_rule_note (Minute), profit, deps}.rs. Настройки: нет.

use std::collections::BTreeMap;
use std::sync::Mutex;

use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::Direction;
use crate::storage::journal::Level;

use super::costs::Calc;
use super::engine::Core;
use super::profit::Verdict;
use super::size_loss::{Witness, most_gas};
use super::size_loss_run::{Loss, NAME};
use super::size_rule_note::Minute;

/// Знаков при сверке с прямой, валюта учёта.
const DIGITS: u32 = 9;

/// Счётчики с прошлой записи.
#[derive(Default)]
struct Sum {
    /// Отказы подбора: проверки хватило бы / не хватило.
    enough: u64,
    open: u64,
    /// Принятые подбором, которых проверка и не отклоняла.
    accepted: u64,
    /// Принятые подбором, которых проверка отклонила бы: причина → сколько.
    wrong: BTreeMap<&'static str, u64>,
    /// Не проверялись: класс → сколько.
    na: BTreeMap<&'static str, u64>,
    /// Объёмов посчитано сверх подбора.
    added: u64,
}

static SUM: Mutex<Option<Sum>> = Mutex::new(None);
static EVERY: Minute = Minute::new();

/// Почему принятый объём вышел за предел проверки. Принимает: свидетелей по возрастанию, на DEX ли продажа, принятый
/// расчёт. Возвращает: причину (см. шапку). Ошибок нет.
pub fn why(w: &[Witness], sells: bool, c: &Calc) -> &'static str {
    let left = w.iter().rev().find(|x| x.qty <= c.qty);
    let (Some(got), Some(left)) = (Witness::of(c, sells), left) else {
        return "market";
    };
    let most = most_gas(w);
    if got.gas > most {
        return "gas";
    }
    let net = got.net(sells);
    let line = left.rate(sells, most).map(|r| r * got.units);
    let line = line.map(|l| if sells { l - most } else { l + most });
    // Сам свидетель лежит на своей прямой: хвост деления — не нарушение.
    let past = |got: Decimal, limit: Decimal| {
        let (got, limit) = (got.round_dp(DIGITS), limit.round_dp(DIGITS));
        if sells { got > limit } else { got < limit }
    };
    if line.is_some_and(|l| past(net, l)) {
        return "price";
    }
    let right = w.iter().find(|x| x.qty >= c.qty);
    let flat = if sells { right } else { Some(left) };
    if flat.is_some_and(|f| past(net, f.net(sells))) {
        return "sum";
    }
    "market"
}

/// Что делает: сверяет проверку с ответом подбора и считает. Принимает: ядро, направление, ответ, итог проверки, сколько
/// объёмов она добавила. Записи — отдельной задачей. Ошибок нет.
pub(super) fn settle(core: &Core, d: &Direction, v: &Verdict, loss: Loss, added: u32) {
    let mut broken = None;
    let done = {
        let mut slot = SUM.lock().unwrap_or_else(|p| p.into_inner());
        let s = slot.get_or_insert_default();
        s.added += u64::from(added);
        match (loss, v) {
            (Loss::Na(class), _) => *s.na.entry(class).or_default() += 1,
            (Loss::Enough(..), Verdict::Reject { .. }) => s.enough += 1,
            (Loss::Open, Verdict::Reject { .. }) => s.open += 1,
            (Loss::Open, Verdict::Accept(_)) => s.accepted += 1,
            (Loss::Enough(w, sells), Verdict::Accept(c)) => {
                let class = why(&w, sells, c);
                *s.wrong.entry(class).or_default() += 1;
                broken = Some(class);
            }
        }
        EVERY
            .due()
            .map(|sec| (sec, slot.take().unwrap_or_default()))
    };
    if broken.is_none() && done.is_none() {
        return;
    }
    let (core, d) = (core.clone(), d.clone());
    tokio::spawn(async move {
        if let Some(class) = broken {
            wrong(&core, &d, class).await;
        }
        if let Some((sec, s)) = done {
            report(&core, sec, s).await;
        }
    });
}

async fn wrong(core: &Core, d: &Direction, class: &str) {
    let (coin, a, b) = (&d.asset.ticker, &d.buy_on.0, &d.sell_on.0);
    let text =
        format!("короткая проверка отклонила бы принятого: {coin} {a} → {b}, причина {class}");
    let data = json!({ "coin": coin, "buy_on": a, "sell_on": b, "why": class });
    let deps = &core.inner.deps;
    deps.log(Level::Warn, NAME, None, text, Some(data)).await;
}

async fn report(core: &Core, seconds: u64, s: Sum) {
    let wrong: u64 = s.wrong.values().sum();
    let text = format!(
        "короткая проверка убытка (count): отказов хватило бы {}, не хватило {}; принятых, которых она отклонила бы, — {wrong}",
        s.enough, s.open
    );
    let data = json!({
        "seconds": seconds,
        "enough": s.enough,
        "open": s.open,
        "accepted": s.accepted,
        "wrong": s.wrong,
        "na": s.na,
        "points_added": s.added,
    });
    let deps = &core.inner.deps;
    deps.log(Level::Info, NAME, None, text, Some(data)).await;
}
