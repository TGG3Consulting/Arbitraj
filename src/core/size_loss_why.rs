//! Файл: core/size_loss_why.rs
//! Что делает: почему объём, проходящий пороги, вышел за предел короткой проверки убытка (решение 644, часть Б). Классы:
//! - price — цена DEX лучше, чем у меньшего свидетеля; sum — чистая сумма лучше предела по соседу; gas — газ маршрута больше,
//!   чем у всех свидетелей. Это промах посылки о маршрутизаторе: на живых данных их должно быть 0;
//! - market — DEX в пределах: сменились стакан или курс;
//! - block — с начала расчёта сменился пул маршрута этого объёма или подорожал газ: свидетели видели другое состояние.
//!   DexRoute.block для этого не годится: это самый старый пул маршрута, у двух маршрутов одного блока он разный;
//! - unseen — пула маршрута нет в памяти ядра: менялся ли он, неизвестно;
//! - rfq — цену дал не свой маршрутизатор: подписанная котировка, слот строителя, поручение, ордер книги.
//!
//! Газ сравнивается в монете газа, а в чистую сумму входит по курсу и цене газа свидетеля: сами по себе они не нарушение.
//! Кто вызывает: core/size_loss_run.rs, core/size_loss_note.rs, тесты.
//! От чего зависит: core/size_loss.rs. Настройки: нет.

use rust_decimal::Decimal;

use super::size_loss::{Witness, most_gas};
use super::types::RouteMode;

/// Знаков при сверке с прямой, валюта учёта.
const DIGITS: u32 = 9;

/// Классы по важности: промахи посылки — первыми.
const CLASSES: [&str; 7] = ["price", "sum", "gas", "unseen", "market", "block", "rfq"];

/// Объём за пределом проверки: класс и режим маршрута DEX.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Past {
    pub class: &'static str,
    pub mode: Option<RouteMode>,
}

impl Past {
    /// Промах посылки или чужой источник — нужна отдельная запись; рынок и блок — только счёт. Ошибок нет.
    pub fn loud(&self) -> bool {
        !matches!(self.class, "market" | "block")
    }
}

/// Газ объёма по курсу и цене единицы газа свидетеля `w`. Ошибок нет: не считается — как есть.
fn same_gas(got: &Witness, w: &Witness) -> Decimal {
    let tariff = match (w.tariff, got.tariff) {
        (Some(a), Some(b)) => a.checked_div(b).unwrap_or(Decimal::ONE),
        _ => Decimal::ONE,
    };
    let rate = w.gas.checked_div(w.coin);
    rate.map_or(got.gas, |r| got.coin * r * tariff)
}

/// Класс объёма `got`, чей маршрут с начала расчёта не менялся. Принимает: свидетелей по возрастанию, на DEX ли продажа,
/// объём. Ошибок нет.
fn class(w: &[Witness], sells: bool, got: &Witness) -> &'static str {
    if got.coin > w.iter().map(|x| x.coin).max().unwrap_or_default() {
        let dearer = got.tariff > w.iter().map(|x| x.tariff).max().flatten();
        return if dearer { "block" } else { "gas" };
    }
    let Some(left) = w.iter().rev().find(|x| x.qty <= got.qty) else {
        return "market";
    };
    let most = most_gas(w);
    let got = Witness {
        gas: same_gas(got, left),
        ..got.clone()
    };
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
    let right = w.iter().find(|x| x.qty >= got.qty);
    let flat = if sells { right } else { Some(left) };
    if flat.is_some_and(|f| past(net, f.net(sells))) {
        return "sum";
    }
    "market"
}

/// Что делает: класс объёма, проходящего пороги (см. шапку). Принимает: свидетелей по возрастанию, на DEX ли продажа, сторону
/// DEX объёма (None — у затраты нет цены: судить не по чему), что стало с пулами его маршрута (block, unseen; None — те же;
/// size_loss_judge.rs moved). Ошибок нет.
pub fn why(
    w: &[Witness],
    sells: bool,
    got: Option<&Witness>,
    moved: impl Fn(&Witness) -> Option<&'static str>,
) -> Past {
    let class = |g: &Witness| {
        if g.foreign() {
            return "rfq";
        }
        moved(g).unwrap_or_else(|| class(w, sells, g))
    };
    Past {
        class: got.map_or("market", class),
        mode: got.and_then(|g| g.mode),
    }
}

/// Самый важный из классов нескольких объёмов. None — объёмов нет. Ошибок нет.
pub fn worst(all: impl Iterator<Item = Past>) -> Option<Past> {
    all.min_by_key(|p| CLASSES.iter().position(|c| *c == p.class))
}
