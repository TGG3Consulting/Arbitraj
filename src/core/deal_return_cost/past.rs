//! Файл: core/deal_return_cost/past.rs
//! Что делает: решение 624 — затраты возврата USDT, о котором бот узнал в другой день (перезапуск, поздний ответ площадки),
//! ложатся в итог дня самого вывода: строка того дня (daily_result) и начисление сделки (Deal.day_book) с той же датой. Сегодняшний
//! итог, его лимиты и паузы они не трогают. Итог сделки и статистика монеты — полные, как всегда.
//! Просадка от пика не дневная: плановые затраты этого возврата из неё снимаются (drawdown_pending.rs), вместо них —
//! факт, но не больше снятого: к пределу просадки поздний ответ не приближает.
//! Кто вызывает: cash_return_state/commit.rs. От чего зависит: daily.rs, daily_venue.rs, deal_book.rs, drawdown_pending.rs,
//! storage (файл учёта). Настройки: нет.

use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{OptionalExtension, params};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::core::daily::{Book, commit, today_book};
use crate::core::deal::Deal;
use crate::core::deal_book::{DayPart, day as day_entry, keep_day};
use crate::core::engine::Core;
use crate::storage::journal::Level;

/// Затраты возврата, ушедшего в `at`. Принимает: ядро, сделку (итог уже исправлен), (рост затрат, снятые плановые затраты),
/// время вывода. Вывод сегодняшний — обычный учёт (deal_return_cost::after). Ошибок нет: сбой базы — в журнал.
pub async fn after(core: &Core, d: &Deal, (cost, freed): (Decimal, Decimal), at: DateTime<Utc>) {
    let date = at.date_naive();
    if cost.is_zero() || date >= Utc::now().date_naive() {
        return super::after(core, d, cost).await;
    }
    let pair = crate::core::daily_venue::of_deal(core, &today_book(core).1, d);
    row(core, date, pair.clone(), -cost).await;
    // Книга дня читается после записи прошлого дня и сразу уходит в commit (он меняет итог в памяти до своей записи в базу);
    // замок — на запись: другие сделки в этот миг итог дня не считают, их суммы не теряются.
    let lock = core.inner.channel_day.write().await;
    let (today, mut book) = today_book(core);
    if let Some(st) = book.draw.get_mut(&pair) {
        st.balance_usd -= cost.min(freed).max(Decimal::ZERO);
    }
    book.cur = Some(crate::core::drawdown_pending::cur(core, d, false));
    let trip = commit(core, today, book).await;
    drop(lock);
    let mut x = d.clone();
    let before = x.day_book.len();
    day_entry(&mut x, date, DayPart::Fact, -cost, "затраты возврата USDT — в день вывода");
    keep_day(core, &x, before).await;
    super::booked(core, d, cost).await;
    crate::core::daily_commit::announce(core, &trip).await;
}

/// Поправка факта прошедшего дня в файле учёта. Ошибок нет: сбой — в журнал.
async fn row(core: &Core, date: NaiveDate, pair: String, delta: Decimal) {
    let day = date.to_string();
    let done = core.inner.deps.db.ledger().write(move |c| {
        let tx = c.transaction()?;
        let old: Option<String> = tx
            .query_row("SELECT body FROM daily_result WHERE day = ?1", [&day], |r| r.get(0))
            .optional()?;
        let Some(body) = patched(old.as_deref(), &pair, delta) else {
            return Ok(false);
        };
        tx.execute(
            "INSERT INTO daily_result (day, body, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(day) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
            params![day, body, Utc::now().to_rfc3339()],
        )?;
        tx.commit()?;
        Ok(true)
    });
    let why = match done.await {
        Ok(true) => return,
        Ok(false) => "запись дня повреждена".to_string(),
        Err(e) => e.to_string(),
    };
    let text = format!("Итог дня {date} не поправлен на {delta} USDT затрат возврата: {why}");
    core.inner.deps.log(Level::Error, "core.daily", None, text, None).await;
}

/// Запись дня с поправкой факта: общего и пары (записи до решения 258 разбивки по парам не имеют — её не заводим). Дня в базе нет —
/// новая запись. None — запись не читается. Ошибок нет.
fn patched(old: Option<&str>, pair: &str, delta: Decimal) -> Option<String> {
    let mut v: Value = match old {
        Some(body) => serde_json::from_str(body).ok()?,
        None => serde_json::to_value(Book::default()).ok()?,
    };
    let add = |x: Option<&Value>| -> Option<Value> {
        let was: Decimal = x.map_or(Some(Decimal::ZERO), |x| serde_json::from_value(x.clone()).ok())?;
        Some(json!(was + delta))
    };
    v["final_usd"] = add(v.get("final_usd"))?;
    if let Some(pairs) = v.get("pair_final").and_then(Value::as_object) {
        let sum = add(pairs.get(pair))?;
        v["pair_final"][pair] = sum;
    }
    Some(v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_row_takes_the_cost_and_keeps_the_rest() {
        let d = |v: &Value| serde_json::from_value::<Decimal>(v.clone()).unwrap();
        let read = |s: Option<String>| serde_json::from_str::<Value>(&s.unwrap()).unwrap();
        let old = r#"{"final_usd":"-3.5","provisional":{"a":["1","2026-12-19"]},"pair_final":{"cex_dex:mexc":"2"},"x":1}"#;
        let v = read(patched(Some(old), "cex_dex:mexc", -Decimal::ONE));
        assert_eq!((d(&v["final_usd"]), d(&v["pair_final"]["cex_dex:mexc"])), (Decimal::new(-45, 1), Decimal::ONE));
        assert_eq!((v["x"].as_i64(), v["provisional"]["a"][0].as_str()), (Some(1), Some("1")));
        let v = read(patched(Some(r#"{"final_usd":"0"}"#), "p", -Decimal::ONE));
        assert!(v.get("pair_final").is_none());
        let v = read(patched(None, "p", -Decimal::ONE));
        assert_eq!((d(&v["final_usd"]), d(&v["pair_final"]["p"])), (-Decimal::ONE, -Decimal::ONE));
        assert!(patched(Some("мусор"), "p", -Decimal::ONE).is_none());
    }
}
