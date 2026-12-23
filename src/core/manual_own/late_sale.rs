//! Файл: core/manual_own/late_sale.rs
//! Что делает: решение 587 (критика реализации, В2) — чем найти продажу бота с неизвестным исходом. Выяснение
//! (outcome_resolve.rs) не нашло итога за свой срок — исходный запрос и «чем найти» остаются в сделке (Deal.unsure_ask),
//! чтобы при вводе «Продано вручную» спросить площадку ещё раз (late_ask.rs).
//! - запись ставится в базу той же записью сделки, что и отметка sale_unsure, и снимается вместе с ней (merge);
//! - новая продажа исполнена — записи нет (credit_lock.rs); её исход снова неизвестен — запись заменяется; отказ новой
//!   продажи прежнюю запись не трогает: исход той всё ещё неизвестен;
//! - подписей и данных вызова в записи нет: есть хоть одно такое поле — запись не хранится (secret), площадку бот не
//!   спрашивает, человек видит «исход не выяснен». Так же — площадка, которая искать ордер не умеет (Venue::resolve_trade
//!   нет: htx, kraken, coinex, poloniex, phemex, binance, kyberswap).
//!
//! Кто вызывает: outcome_resolve.rs (remember), credit_lock.rs (снимает запись), ledger.rs (merge), late_ask.rs (Query).
//! От чего зависит: deal.rs, channel_cost_recovery.rs, gateway/pending.rs, engine.rs.
//! Настройки: нет.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::types::{Side, TradeRequest};
use crate::gateway::errors::GatewayError;
use crate::gateway::pending::PendingRef;

/// Продажа с неизвестным исходом: что спросить у площадки.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Query {
    pub req: TradeRequest,
    pub pending: PendingRef,
    /// Газ этой транзакции уже в затратах сделки (был в факте ошибки).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gas_counted: bool,
}

/// Самая длинная строка hex без подписи и данных вызова: 0x и 32 байта (хеш); адрес короче.
const HASH_HEX: usize = 66;

/// Есть ли в записи подпись или данные вызова: поле «signature» / «sig» с значением, hex или список байт длиннее 32 байт.
/// Принимает: запись в JSON. Ошибок нет.
pub fn secret(v: &Value) -> bool {
    match v {
        Value::String(s) => s.len() > HASH_HEX && s.trim_start_matches("0x").bytes().all(|b| b.is_ascii_hexdigit()),
        Value::Array(a) => (a.len() > 32 && a.iter().all(Value::is_number)) || a.iter().any(secret),
        Value::Object(m) => m.iter().any(|(k, x)| {
            let k = k.to_ascii_lowercase();
            (!x.is_null() && (k == "sig" || k.contains("signature"))) || secret(x)
        }),
        _ => false,
    }
}

/// Исход продажи не выяснен: запрос и «чем найти» — в учёт сделки вместо прежних (в базу — записью, которая ставит
/// sale_unsure). Нечем найти, площадка искать не умеет (`cannot`) или есть подпись — записи нет. Не продажа и денежный обмен —
/// ничего. Принимает: ядро, id сделки, запрос, ошибку, «искать не умеет». Ошибок нет.
pub fn remember(core: &Core, deal: &str, req: &TradeRequest, e: &GatewayError, cannot: bool) {
    let p = e.pending.as_deref();
    if req.side != Side::Sell || p.is_some_and(|p| p.cash_action.is_some()) {
        return;
    }
    let gas_counted = e.tx.as_ref().is_some_and(|t| t.gas_bnb.is_some());
    let q = p.filter(|p| !cannot && !p.key().is_empty());
    let q = q.map(|p| Query { req: req.clone(), pending: p.clone(), gas_counted });
    let q = q.filter(|q| serde_json::to_value(q).is_ok_and(|v| !secret(&v)));
    if let Some(d) = lk(&core.inner.deals).get_mut(deal) {
        d.unsure_ask = q.map(Box::new);
    }
}

/// Перед записью сделки: из учёта в неё переносится то, чего нет у копии вызывающего, — затраты канала
/// (channel_cost_recovery.rs) и запись о продаже; без отметки sale_unsure записи нет. Принимает: сохраняемую сделку,
/// прежнюю из учёта. Возвращает: изменена ли сохраняемая. Ошибок нет.
pub(in crate::core) fn merge(stored: &mut Deal, old: &Deal) -> bool {
    let costs = crate::core::channel_cost_recovery::merge(stored, old);
    let keep = old.unsure_ask.clone().filter(|_| stored.sale_unsure);
    let ask = keep.is_some() || stored.unsure_ask.is_some();
    stored.unsure_ask = keep;
    costs || ask
}
