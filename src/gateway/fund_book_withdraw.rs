//! Файл: gateway/fund_book_withdraw.rs
//! Что делает: вывод через книгу денег сделки (решение 518) — общее для бирж, где вывод идёт со счёта вывода после
//! внутреннего перевода (KuCoin main, OKX Funding, Bitget p2p): (1) защита чужих денег — свободно на счёте вывода −
//! своё ДРУГИХ записей книги той же биржи и монеты − резерв возвратов других сделок ≥ своё этой записи, иначе
//! «итог неизвестен» + тревога fund.step_unknown, вывода нет; (2) метка вывода (remark / clientId / clientOid) —
//! в книге ДО POST (шаг Withdrawing); (3) итог: принят — запись закрыта, определённый отказ — шаг снят (деньги снова
//! OnWithdrawAcc), неизвестно — Unknown + тревога. Без await.
//! Кто вызывает: venues/kucoin/transfers.rs, venues/okx/transfers.rs, venues/bitget/transfers.rs.
//! От чего зависит: fund_book.rs, fund_book_guard.rs, fund_book_scope.rs, fund_book_queue.rs, errors.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::errors::{ErrorCode, GatewayError, GatewayResult};
use super::fund_book::{self, Dest, Key, Step};
use super::fund_book_guard::StepGuard;

fn unknown_err(e: String) -> GatewayError {
    GatewayError::new(ErrorCode::OutcomeUnknown, None, e)
}

/// Своё этой записи на счёте вывода. Принимает: ключ. Возвращает: сумму (0 — записи нет). Ошибка: книга недоступна.
pub fn own(key: &Key) -> GatewayResult<Decimal> {
    fund_book::owned(key).map_err(unknown_err)
}

/// Защита чужих денег (решение 518, I3). Принимает: ключ, своё, свободно на счёте вывода. Возвращает: Ok — свои на
/// месте. Ошибка OutcomeUnknown: своих не хватает (деньги могли увести вручную) — запись в Unknown, тревога, вывода нет.
pub fn covered(key: &Key, own: Decimal, free: Decimal) -> GatewayResult<()> {
    if own <= Decimal::ZERO {
        return Ok(());
    }
    let others = fund_book::others(key, Dest::WithdrawAcc).map_err(unknown_err)?;
    let reserved = super::fund_book_scope::reserved();
    if free - others - reserved >= own {
        return Ok(());
    }
    let why = format!(
        "на счёте вывода {free}, своё других записей {others}, резерв других сделок {reserved} — своих {own} нет на месте"
    );
    let _ = fund_book::set(key, |cur| {
        cur.cloned().map(|last| Step::Unknown { last: Box::new(last), why: why.clone() })
    });
    super::fund_book_queue::alert(key.clone());
    Err(unknown_err(format!("Вывод не отправлен: {why}")))
}

/// Метка вывода и запрос в книгу до POST (сверка после перезапуска — по точной метке, контракт resolve_withdraw).
/// Принимает: ключ, метку, запрос ядра. Возвращает: страж. Ошибка OutcomeUnknown: запись занята или книга недоступна
/// (вывод не отправлялся).
pub fn begin(key: &Key, wid_key: &str, req: &crate::core::types::WithdrawRequest) -> GatewayResult<StepGuard> {
    fund_book::withdrawing(key, wid_key, serde_json::to_value(req).ok()).map_err(unknown_err)
}

/// Вывод принят биржей (есть ID вывода) — запись закрыта. Ошибок нет: книга недоступна — журнал не нужен, запись
/// останется Withdrawing и при старте сверится по метке.
pub fn accepted(g: StepGuard) {
    let _ = g.withdrawn();
}

/// Определённый отказ вывода — шаг снят (свои деньги снова на счёте вывода). Ошибок нет.
pub fn refused(g: StepGuard) {
    let _ = g.refused();
}

/// Итог вывода неизвестен (и по метке не найден) — Unknown и тревога. Принимает: страж, причину. Ошибок нет.
pub fn unknown(g: StepGuard, why: &str) {
    let key = g.key().clone();
    let _ = g.unknown(why);
    super::fund_book_queue::alert(key);
}
