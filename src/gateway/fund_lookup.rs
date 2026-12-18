//! Файл: gateway/fund_lookup.rs
//! Что делает: поиск внутреннего перевода в истории биржи при неизвестном исходе (решение 518, п. 1.6): запрос
//! (монета, счета, сумма, окно [t0, сейчас], свой ID) и итог (найден — ID операции, отказ, не найден, несколько).
//! Признак «наш»: (а) свой ID запроса, если биржа его отдаёт; (б) иначе ВСЕ условия сразу — направление, монета, сумма
//! точно, время ≥ t0 и ровно одна такая запись, не привязанная к другой записи книги (ID операции другой записи).
//! Больше одной подходящей — не выбираем (Many). POST перевода не повторяется никогда.
//! Кто вызывает: адаптеры (transfer_lookup: OKX, Binance), gateway/fund_book_run.rs, core/fund_book_cmd.rs.
//! От чего зависит: gateway/fund_book.rs (all — привязанные ID), rust_decimal.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::fund_book::{self, Step};

/// Что искать: монета, счёт-источник и получатель (названия биржи), сумма, окно (мс), свой ID запроса (пусто — нет).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferQuery {
    pub ticker: String,
    pub from: String,
    pub to: String,
    pub amount: Decimal,
    pub since_ms: i64,
    pub until_ms: i64,
    pub client_id: String,
}

/// Итог поиска.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Перевод прошёл: ID операции биржи.
    Done { op_id: String },
    /// Явный отказ (failed) — ничего не переведено.
    Failed,
    /// Не найден (или ещё в обработке) за окно.
    NotFound,
    /// Подходит больше одной записи — не выбираем.
    Many,
}

/// Запись истории биржи в формате поиска (разбирает адаптер по своей документации).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub op_id: String,
    pub ticker: String,
    pub amount: Decimal,
    pub at_ms: i64,
    /// Направление совпадает с запросом (адаптер сверяет по полям своей биржи: type, fromAccount / toAccount).
    pub same_way: bool,
    pub failed: bool,
    pub pending: bool,
}

/// ID операций, уже привязанных к записям книги (кроме `except`). Ошибок нет: книга недоступна — пусто, а итог —
/// Many (ничего не выбираем), см. pick.
fn bound() -> Option<Vec<String>> {
    let rows = fund_book::all().ok()?;
    let id = |s: &Step| match s {
        Step::OnWithdrawAcc { op_id, .. }
        | Step::OnTradingAcc { op_id, .. }
        | Step::Withdrawing { op_id, .. } => Some(op_id.clone()),
        _ => None,
    };
    Some(rows.iter().filter_map(|(_, s)| id(&s.step)).filter(|x| !x.is_empty()).collect())
}

/// Признак (б): ровно одна запись того же направления, монеты, суммы точно, время в окне, не привязанная к другой
/// записи книги. Принимает: запрос, записи истории. Возвращает: итог. Ошибок нет.
pub fn pick(q: &TransferQuery, rows: &[Row]) -> Found {
    let Some(bound) = bound() else {
        return Found::Many;
    };
    let fit: Vec<&Row> = rows
        .iter()
        .filter(|r| r.same_way && r.ticker == q.ticker && r.amount == q.amount)
        .filter(|r| r.at_ms >= q.since_ms && r.at_ms <= q.until_ms)
        .filter(|r| !bound.contains(&r.op_id))
        .collect();
    match fit.as_slice() {
        [] => Found::NotFound,
        [one] if one.failed => Found::Failed,
        [one] if one.pending => Found::NotFound,
        [one] => Found::Done { op_id: one.op_id.clone() },
        _ => Found::Many,
    }
}
