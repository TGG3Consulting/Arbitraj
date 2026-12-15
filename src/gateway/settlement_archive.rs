//! Файл: gateway/settlement_archive.rs.
//! Что делает: разбор поля result записей журнала шагов (в том числе старых записей денежного круга).
//! Кто вызывает: десериализация settlement_intent::Entry (serde deserialize_with). Решение 539: выборка всех
//! шагов сделки (deal) удалена — её никто не вызывал.
//! От чего зависит: ledger.sqlite и формат результата адаптера.
//! Настройки: не требуются; сетевых запросов нет.
use super::settlement_intent::Outcome;
use crate::core::types::TradeResult;
use serde::{Deserialize, Deserializer};

/// Первые записи содержали TradeResult без точной суммы валюты котировки. Возвращаем сохранённый
/// идентификатор на повторную сверку, сохраняя исходную запись до получения точного исполнения.
pub(super) fn result<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Outcome>, D::Error> {
    use serde::de::Error;
    let Some(value) = Option::<serde_json::Value>::deserialize(d)? else {
        return Ok(None);
    };
    match serde_json::from_value::<Outcome>(value.clone()) {
        Ok(done) => Ok(Some(done)),
        Err(_)
            if value
                .get("Order")
                .is_some_and(|v| serde_json::from_value::<TradeResult>(v.clone()).is_ok()) =>
        {
            Ok(None)
        }
        Err(e) => Err(D::Error::custom(e)),
    }
}
