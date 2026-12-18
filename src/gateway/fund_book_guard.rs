//! Файл: gateway/fund_book_guard.rs
//! Что делает: страж операции книги денег сделки (решение 518): begin_move / withdrawing возвращают его; итог
//! операции фиксируется одним из методов (moved, refused, unknown, withdrawn). Страж, брошенный без итога (отмена
//! future, таймаут, abort задачи), при Drop синхронно ставит «итог неизвестен: операция прервана», если ключ ещё на
//! его версии, — вечного Moving не бывает. Решение 518 «всё или ничего»: успех перевода — вся запрошенная сумма.
//! Кто вызывает: gateway/fund_book_run.rs, адаптеры (вывод KuCoin / OKX / Bitget).
//! От чего зависит: gateway/fund_book.rs (swap), fund_book_types.rs, chrono.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::fund_book::swap;
use super::fund_book_types::{Dest, Key, Step};

/// Страж одной операции по ключу и версии шага.
pub struct StepGuard {
    key: Key,
    ver: u64,
    done: bool,
}

/// Шаг после успешного перевода (решение 518: вся сумма). Принимает: ключ, шаг Moving, ID операции биржи.
/// Возвращает: новый шаг; не Moving — тот же шаг (не бывает: страж держит версию Moving). Ошибок нет.
pub fn after_move(key: &Key, cur: &Step, op_id: &str) -> Step {
    let Step::Moving { sent, prev } = cur else {
        return cur.clone();
    };
    let at = chrono::Utc::now().timestamp_millis();
    let op_id = op_id.to_string();
    let had = |want: Dest| match prev.as_deref() {
        Some(s @ Step::OnWithdrawAcc { .. }) if want == Dest::WithdrawAcc => s.owned(),
        Some(s @ Step::OnTradingAcc { .. }) if want == Dest::TradingAcc => s.owned(),
        _ => Decimal::ZERO,
    };
    if key.is_manual() {
        // Ручной перевод без сделки: деньги ничьи, запись помнит факт и закрывается.
        return Step::Done;
    }
    match sent.dest {
        Dest::WithdrawAcc => Step::OnWithdrawAcc { amount: had(Dest::WithdrawAcc) + sent.asked, op_id, at },
        // Возврат со счёта вывода обратно (Bitget undo_funding) — деньги записи вернулись на торговый: запись закрыта.
        Dest::TradingAcc if matches!(prev.as_deref(), Some(Step::OnWithdrawAcc { .. })) => Step::Done,
        Dest::TradingAcc => Step::OnTradingAcc { amount: had(Dest::TradingAcc) + sent.asked, op_id, at },
    }
}

/// Шаг после определённого отказа: прежний шаг (Moving / Withdrawing сняты), без прежнего — закрыто. Ошибок нет.
pub fn after_refusal(cur: &Step) -> Step {
    match cur {
        Step::Moving { prev, .. } | Step::Withdrawing { prev, .. } => {
            prev.as_deref().cloned().unwrap_or(Step::Done)
        }
        other => other.clone(),
    }
}

impl StepGuard {
    pub(super) fn new(key: Key, ver: u64) -> Self {
        Self { key, ver, done: false }
    }

    /// Ключ стража. Ошибок нет.
    pub fn key(&self) -> &Key {
        &self.key
    }

    fn finish(mut self, f: impl FnOnce(&Step) -> Step) -> Result<bool, String> {
        self.done = true;
        swap(&self.key, self.ver, f)
    }

    /// Перевод прошёл (вся сумма). Принимает: ID операции биржи. Возвращает: true — записано. Ошибка: замок отравлен.
    pub fn moved(self, op_id: &str) -> Result<bool, String> {
        let key = self.key.clone();
        self.finish(|cur| after_move(&key, cur, op_id))
    }

    /// Определённый отказ по документации биржи — ничего не переведено / вывод не создан. Ошибка: замок отравлен.
    pub fn refused(self) -> Result<bool, String> {
        self.finish(after_refusal)
    }

    /// Итог неизвестен. Принимает: причину. Ошибка: замок отравлен.
    pub fn unknown(self, why: &str) -> Result<bool, String> {
        let why = why.to_string();
        self.finish(|cur| Step::Unknown { last: Box::new(cur.clone()), why })
    }

    /// Вывод принят биржей (ответ с ID вывода) — запись закрыта. Ошибка: замок отравлен.
    pub fn withdrawn(self) -> Result<bool, String> {
        self.finish(|_| Step::Done)
    }
}

impl Drop for StepGuard {
    /// Брошен без итога — «итог неизвестен: операция прервана» (если ключ ещё на версии стража). Ошибок нет: замок
    /// отравлен — книга и так недоступна, денег никто не двинет.
    fn drop(&mut self) {
        if !self.done {
            let _ = swap(&self.key, self.ver, |cur| Step::Unknown {
                last: Box::new(cur.clone()),
                why: "операция прервана".into(),
            });
            super::fund_book_queue::alert(self.key.clone());
        }
    }
}
