//! Файл: gateway/fund_book.rs
//! Что делает: книга денег сделки на внутренних счетах биржи (решение 518) — в оперативной памяти: по ключу
//! (перегон, биржа, монета) — шаг денег (Moving → OnWithdrawAcc / OnTradingAcc → Withdrawing → Done, Unknown).
//! Все функции синхронные, без await: шаг меняется до POST и сразу после ответа; база — фоном (fund_book_queue.rs →
//! core/fund_book_flush.rs). Один глобальный номер версии VER (только растёт) — опоздавший снимок не перепишет новый,
//! Done (надгробие) не воскреснет. Единственный владелец: Moving / Withdrawing / Unknown не пускают новую операцию.
//! Отравленный замок — ошибка «итог неизвестен» (сделка стоит), не паника.
//! Кто вызывает: fund_book_run.rs (переводы адаптеров), адаптеры (вывод: withdrawing, owned, others),
//! core (usdt_return_attempt, fund_book_flush, fund_book_rows, fund_book_close, fund_book_cmd).
//! От чего зависит: fund_book_types.rs, fund_book_queue.rs.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use rust_decimal::Decimal;

pub use super::fund_book_types::{Dest, Key, Sent, Snap, Step};

static BOOK: LazyLock<Mutex<HashMap<Key, Snap>>> = LazyLock::new(Default::default);
static VER: AtomicU64 = AtomicU64::new(0);

/// Текст ошибки отравленного замка.
pub const POISONED: &str = "книга денег сделки недоступна (замок отравлен) — итог неизвестен, деньги не двигаются";

fn book() -> Result<MutexGuard<'static, HashMap<Key, Snap>>, String> {
    BOOK.lock().map_err(|_| POISONED.to_string())
}

/// Ставит шаг ключа с новым ver и кладёт снимок писателю. Принимает: открытую книгу, ключ, шаг. Возвращает: ver.
fn put(b: &mut HashMap<Key, Snap>, key: &Key, step: Step) -> u64 {
    let ver = VER.fetch_add(1, Ordering::SeqCst) + 1;
    let snap = Snap { ver, step };
    b.insert(key.clone(), snap.clone());
    super::fund_book_queue::push(key.clone(), snap);
    ver
}

/// Шаг ключа. Возвращает: шаг или None (записи нет). Ошибка: замок отравлен.
pub fn step(key: &Key) -> Result<Option<Step>, String> {
    Ok(book()?.get(key).map(|s| s.step.clone()))
}

/// Деньги этой записи на счёте (0 — нет записи или нет денег). Ошибка: замок отравлен.
pub fn owned(key: &Key) -> Result<Decimal, String> {
    Ok(book()?.get(key).map_or(Decimal::ZERO, |s| s.step.owned()))
}

/// Своё ДРУГИХ записей той же биржи и монеты на счёте `dest` (на счёте вывода — OnWithdrawAcc / Withdrawing, на
/// торговом — OnTradingAcc). Unknown другой записи с последним шагом на этом счёте тоже считается своим — его деньги не
/// трогаем. Принимает: ключ, счёт. Возвращает: сумму. Ошибка: замок отравлен.
pub fn others(key: &Key, dest: Dest) -> Result<Decimal, String> {
    let on = |s: &Step| match (s, dest) {
        (Step::OnWithdrawAcc { .. } | Step::Withdrawing { .. }, Dest::WithdrawAcc) => s.owned(),
        (Step::OnTradingAcc { .. }, Dest::TradingAcc) => s.owned(),
        _ => Decimal::ZERO,
    };
    Ok(book()?
        .iter()
        .filter(|(k, _)| *k != key && k.venue == key.venue && k.ticker == key.ticker)
        .filter(|(k, _)| !super::fund_book_legacy::excluded(k))
        .map(|(_, s)| match &s.step {
            Step::Unknown { last, .. } => on(last),
            other => on(other),
        })
        .sum())
}

/// Начать перевод: шаг Moving (до POST). Принимает: ключ, перевод. Возвращает: страж операции. Ошибки: запись занята
/// (Moving / Withdrawing / Unknown — текст шага), замок отравлен.
pub fn begin_move(key: &Key, sent: Sent) -> Result<super::fund_book_guard::StepGuard, String> {
    let mut b = book()?;
    let prev = b.get(key).map(|s| s.step.clone()).filter(|s| *s != Step::Done);
    if let Some(p) = prev.as_ref().filter(|p| p.busy()) {
        return Err(format!("запись {} занята: {}", key.id(), p.title()));
    }
    let ver = put(&mut b, key, Step::Moving { sent, prev: prev.map(Box::new) });
    Ok(super::fund_book_guard::StepGuard::new(key.clone(), ver))
}

/// Начать вывод: шаг Withdrawing с меткой и запросом (до POST). Принимает: ключ, метку вывода, запрос (JSON). Возвращает: страж. Ошибки: запись
/// занята, замок отравлен.
pub fn withdrawing(
    key: &Key,
    wid_key: &str,
    req: Option<serde_json::Value>,
) -> Result<super::fund_book_guard::StepGuard, String> {
    let mut b = book()?;
    let prev = b.get(key).map(|s| s.step.clone()).filter(|s| *s != Step::Done);
    if let Some(p) = prev.as_ref().filter(|p| p.busy()) {
        return Err(format!("запись {} занята: {}", key.id(), p.title()));
    }
    let (amount, op_id) = match &prev {
        Some(Step::OnWithdrawAcc { amount, op_id, .. }) => (*amount, op_id.clone()),
        _ => (Decimal::ZERO, String::new()),
    };
    let at = chrono::Utc::now().timestamp_millis();
    let step = Step::Withdrawing { amount, op_id, wid_key: wid_key.into(), at, prev: prev.map(Box::new), req };
    let ver = put(&mut b, key, step);
    Ok(super::fund_book_guard::StepGuard::new(key.clone(), ver))
}

/// Смена шага, только если ключ ещё на версии `ver` (иначе шаг уже сменил кто-то другой — ничего). Принимает: ключ,
/// ожидаемую версию, функцию «старый шаг → новый». Возвращает: true — сменено. Ошибка: замок отравлен.
pub(super) fn swap(key: &Key, ver: u64, f: impl FnOnce(&Step) -> Step) -> Result<bool, String> {
    let mut b = book()?;
    let Some(cur) = b.get(key).filter(|s| s.ver == ver).map(|s| s.step.clone()) else {
        return Ok(false);
    };
    put(&mut b, key, f(&cur));
    Ok(true)
}

/// Смена шага без проверки версии (человек «Сверено», сверка после перезапуска, закрытие сделки). Принимает: ключ,
/// функцию «старый шаг (None — нет записи) → новый (None — не менять)». Возвращает: новый шаг. Ошибка: замок отравлен.
pub fn set(key: &Key, f: impl FnOnce(Option<&Step>) -> Option<Step>) -> Result<Option<Step>, String> {
    let mut b = book()?;
    let cur = b.get(key).map(|s| s.step.clone());
    let Some(next) = f(cur.as_ref()) else {
        return Ok(None);
    };
    put(&mut b, key, next.clone());
    Ok(Some(next))
}

/// Все записи (для экрана, тревог и закрытия). Возвращает: (ключ, снимок). Ошибка: замок отравлен.
pub fn all() -> Result<Vec<(Key, Snap)>, String> {
    Ok(book()?.iter().map(|(k, s)| (k.clone(), s.clone())).collect())
}

/// Загрузка при старте (core/fund_book_flush.rs): снимки из базы; VER — не меньше максимального ver базы. Запись
/// книги уже в памяти не перетирается более старой. Принимает: снимки. Ошибка: замок отравлен.
pub fn load(rows: Vec<(Key, Snap)>) -> Result<(), String> {
    let mut b = book()?;
    for (k, s) in rows {
        VER.fetch_max(s.ver, Ordering::SeqCst);
        if b.get(&k).is_none_or(|old| old.ver < s.ver) {
            b.insert(k, s);
        }
    }
    Ok(())
}
