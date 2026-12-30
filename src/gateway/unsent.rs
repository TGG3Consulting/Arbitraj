//! Файл: gateway/unsent.rs
//! Что делает: решение 613 (п. 3) — метка «сбой до первого запроса вывода» (GatewayError.unsent). Чтение перед выводом (сети,
//! адреса, комиссия, баланс счёта вывода, nonce) не удалось — вывода точно нет, хотя код ошибки (Timeout, BadResponse, …)
//! тот же, что у потерянного ответа на сам вывод. Код не меняется: повтор и правила шлюза — по нему, как раньше; ядро по
//! метке не пишет «вывод мог уйти» (core/op_error.rs). Не помечаются «исход неизвестен» (так отвечает и перевод между
//! своими счетами перед выводом) и ошибка с фактом транзакции.
//! Кто вызывает: выводы адаптеров (venues/*/transfers.rs, htx/mod.rs, bsc_dex/wallet/transfer.rs, kyberswap/{transfer, tx,
//! conflict}.rs). Граница — первый запрос вывода: после него метку не ставить. Решение 770: и ордер обмена валют, отказанный до
//! отправки (venues/own_id.rs unsent); обычный ордер метки не несёт.
//! От чего зависит: gateway/errors.rs. Настроек нет.

use super::errors::{ErrorCode, GatewayError, GatewayResult};

impl GatewayError {
    /// Та же ошибка с меткой «вывода не было» (см. шапку). Ошибок нет.
    pub fn before_send(mut self) -> Self {
        self.unsent = self.code != ErrorCode::OutcomeUnknown && self.tx.is_none();
        self
    }
}

/// То же у итога шага перед выводом.
pub trait BeforeSend {
    fn before_send(self) -> Self;
}

impl<T> BeforeSend for GatewayResult<T> {
    fn before_send(self) -> Self {
        self.map_err(GatewayError::before_send)
    }
}
