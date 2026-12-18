//! Файл: notify/day_total.rs
//! Что делает: решение 520 (Тигран 12.12.2026) — кнопка «Итог дня» главного меню Telegram (callback «m:tot»): ответным
//! сообщением итог дня бота с 00:00 UTC текущего дня до момента нажатия. Цифры — те же начисления в итог дня бота, что
//! daily.rs записывает в каждую сделку (Deal.day_book, core/deal_book.rs: день UTC, часть «факт»/«оценка», сумма) — из них
//! же складывается DayView (плашка, «Лимит дня») и строка «В итоге дня» карточек (Deal::provisional_usd — тоже
//! начисление «оценка»). Новых расчётов нет: только сумма начислений окна, число сделок, сколько в плюсе и в минусе.
//! Перенос в линию 1218: по сетям — notify/day_total_net.rs (новая база); text здесь — старая база, байт в байт прежний.
//! Кто вызывает: notify/day_total_net.rs (total, text).
//! От чего зависит: core/deal.rs (Deal), core/deal_book.rs (DayEntry, DayPart).
//! Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::deal::Deal;
use crate::core::deal_book::DayPart;

/// Итог окна: сумма, факт, оценка, сделок всего / в плюсе / в минусе.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DayTotal {
    pub total_usd: Decimal,
    pub fact_usd: Decimal,
    pub estimate_usd: Decimal,
    pub deals: usize,
    pub plus: usize,
    pub minus: usize,
}

/// Что делает: начало текущего дня UTC (00:00). Принимает: момент нажатия. Ошибок нет.
pub fn day_start(now: DateTime<Utc>) -> DateTime<Utc> {
    now.date_naive().and_hms_opt(0, 0, 0).map_or(now, |t| t.and_utc())
}

/// Что делает: итог окна [00:00 UTC дня `now`; `now`] по начислениям в итог дня бота (Deal.day_book): начисление
/// входит, если его день UTC — день `now` и время не позже `now`. Сделка считается, если у неё есть начисление в окне;
/// «в плюсе»/«в минусе» — по знаку суммы её начислений окна. Принимает: сделки, момент нажатия. Ошибок нет.
pub fn total(deals: &[Deal], now: DateTime<Utc>) -> DayTotal {
    let date = now.date_naive();
    let mut t = DayTotal::default();
    for d in deals {
        let mut sum = Decimal::ZERO;
        let mut any = false;
        for e in d.day_book.iter().filter(|e| e.date == date && e.at <= now) {
            any = true;
            sum += e.amount;
            match e.part {
                DayPart::Fact => t.fact_usd += e.amount,
                DayPart::Estimate => t.estimate_usd += e.amount,
            }
        }
        if !any {
            continue;
        }
        t.deals += 1;
        t.total_usd += sum;
        if sum > Decimal::ZERO {
            t.plus += 1;
        } else if sum < Decimal::ZERO {
            t.minus += 1;
        }
    }
    t
}

/// Что делает: текст ответного сообщения. Принимает: сделки, момент нажатия. Возвращает: текст. Ошибок нет.
pub fn text(deals: &[Deal], now: DateTime<Utc>) -> String {
    let t = total(deals, now);
    let r = |x: Decimal| x.normalize();
    format!(
        "Итог дня {} 00:00 — {} UTC\nВ итоге дня: {} USDT (факт {}, оценка позиций {})\nСделок: {} (в плюсе {}, в минусе {})",
        now.format("%Y-%m-%d"),
        now.format("%H:%M:%S"),
        r(t.total_usd),
        r(t.fact_usd),
        r(t.estimate_usd),
        t.deals,
        t.plus,
        t.minus
    )
}
