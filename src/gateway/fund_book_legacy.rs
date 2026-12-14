//! Файл: gateway/fund_book_legacy.rs
//! Что делает: решение 523 — записи книги из старого учёта kucoin_return_funding (импорт core/usdt_return_funding.rs:
//! OnWithdrawAcc с at = 0, или Unknown с таким last) не считаются «своим других записей» (fund_book::others), пока не
//! покрыты фактом — свободным на счёте вывода. При старте все такие записи «не проверены» (hold_legacy); проверка
//! покрытия (admit) снимает отметку только при «свободно − своё других − резерв ≥ сумма записи». Отметки — в памяти,
//! при каждом старте заново (записи, уже сохранённые в базе книги, проходят ту же проверку). Без await.
//! Кто вызывает: core/fund_book_legacy_check.rs (hold_legacy, admit), gateway/fund_book.rs (others — excluded).
//! От чего зависит: fund_book.rs, fund_book_types.rs.
//! Настройки: нет.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;

use super::fund_book::{self, Dest, Key, Step};

/// Ключи старых записей, не покрытых фактом (не входят в «своё других»).
static HELD: LazyLock<Mutex<HashSet<Key>>> = LazyLock::new(Default::default);

fn held() -> std::sync::MutexGuard<'static, HashSet<Key>> {
    HELD.lock().unwrap_or_else(|p| p.into_inner())
}

/// Шаг пришёл из импорта старого учёта: OnWithdrawAcc с at = 0 (у записей книги at — время, мс). Принимает: шаг.
pub fn is_legacy(step: &Step) -> bool {
    match step {
        Step::OnWithdrawAcc { at, .. } => *at == 0,
        Step::Unknown { last, .. } => matches!(**last, Step::OnWithdrawAcc { at: 0, .. }),
        _ => false,
    }
}

/// Отметить все старые записи книги «не проверены». Возвращает: их ключи. Ошибка: книга недоступна.
pub fn hold_legacy() -> Result<Vec<Key>, String> {
    let keys: Vec<Key> = fund_book::all()?
        .into_iter()
        .filter(|(_, s)| is_legacy(&s.step))
        .map(|(k, _)| k)
        .collect();
    held().extend(keys.iter().cloned());
    Ok(keys)
}

/// Запись не считается чужой для защиты (не проверена). Принимает: ключ.
pub fn excluded(key: &Key) -> bool {
    held().contains(key)
}

/// Проверка покрытия старой записи. Принимает: ключ, свободно на счёте вывода, резерв других сделок. Возвращает:
/// Ok(None) — покрыта (отметка снята, запись снова считается), Ok(Some(текст)) — не покрыта (остаётся вне защиты).
/// Ошибка: книга недоступна.
pub fn admit(key: &Key, free: Decimal, reserved: Decimal) -> Result<Option<String>, String> {
    let Some(step) = fund_book::step(key)? else {
        held().remove(key);
        return Ok(None);
    };
    let amount = match &step {
        Step::Unknown { last, .. } => last.owned(),
        s => s.owned(),
    };
    let others = fund_book::others(key, Dest::WithdrawAcc)?;
    if free - others - reserved >= amount {
        held().remove(key);
        return Ok(None);
    }
    Ok(Some(format!(
        "на счёте вывода {free}, своё других записей {others}, резерв других сделок {reserved} < {amount}"
    )))
}
