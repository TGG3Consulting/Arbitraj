//! Файл: gateway/expired.rs
//! Что делает: решение 627 — метка «бандл истёк, невход доказан» у ошибки TxNotIncluded. Обычная «не вошла» без отмены
//! окончательной не считается: одиночная транзакция ещё может войти. Бандл на точный блок после этого блока войти не может;
//! адаптер ставит метку, только когда невход доказан (venues/bsc_dex/closed/late.rs), и ядро выясняет исход до конца само
//! (core/outcome_resolve.rs definitive). Метка — в поле raw: сырого ответа площадки у такой ошибки нет.
//! Кто вызывает: closed/late.rs (ставит), core/{outcome_resolve, restart_buy}.rs (читают). От чего зависит: errors.rs. Настроек нет.

use super::errors::{ErrorCode, GatewayError};

const MARK: &str = "bundle_expired";

impl GatewayError {
    /// Та же ошибка с меткой (см. шапку). Ошибок нет.
    pub fn expired(mut self) -> Self {
        self.raw = Some(MARK.into());
        self
    }

    /// Доказанный невход бандла. Ошибок нет.
    pub fn is_expired(&self) -> bool {
        self.code == ErrorCode::TxNotIncluded && self.raw.as_deref() == Some(MARK)
    }
}
