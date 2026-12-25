//! Файл: gateway/reverted.rs
//! Что делает: решение 671 — метка «обмен откатился целиком, и это доказано»: своя транзакция обмена в блоке, квитанция со status 0. Только
//! по ней ядро повторяет продажу само (core/op_error.rs reverted) и считает откаты сделки одной ошибкой (core/risk_count.rs).
//! Без метки с тем же кодом SwapReverted остаются:
//! - откат разрешения (approve): обмен не отправлялся, а разрешение, которое не проходит, повтором не лечится;
//! - бандл нескольких свопов: исход берётся по первой квитанции, про остальные он ничего не доказывает (unproven);
//! - откат пробы до отправки: транзакции нет.
//!
//! Метка — в поле raw (как expired.rs): сырого ответа площадки у такой ошибки нет. Её несёт и закрытая продажа, которую после отката
//! забирает человек (QueueHalted с фактом транзакции, closed/sale.rs given).
//! Кто вызывает: venues/bsc_dex/exec/{result, bundle_trade}.rs, venues/bsc_dex/{fermi, hanji}/recovery.rs, venues/kyberswap/trade.rs,
//! venues/bsc_dex/closed/{sale, signed}.rs, core/{op_error, risk_count}.rs. От чего зависит: errors.rs, core/types. Настроек нет.

use super::errors::{ErrorCode, GatewayError};
use crate::core::types::TxOutcome;

const MARK: &str = "swap_reverted_in_block";

impl GatewayError {
    /// Та же ошибка с меткой (см. шапку). Звать после with_tx. Ошибок нет.
    pub fn swap_reverted(mut self) -> Self {
        self.raw = Some(MARK.into());
        self
    }

    /// Та же ошибка без метки: откат одной транзакции не доказывает откат обмена. Ошибок нет.
    pub fn unproven(mut self) -> Self {
        self.raw = self.raw.filter(|r| &**r != MARK);
        self
    }

    /// Доказанный откат обмена. Ошибок нет.
    pub fn is_reverted(&self) -> bool {
        matches!(self.code, ErrorCode::SwapReverted | ErrorCode::QueueHalted)
            && self.tx.as_ref().is_some_and(|t| t.outcome == TxOutcome::Reverted)
            && self.raw.as_deref() == Some(MARK)
    }
}
