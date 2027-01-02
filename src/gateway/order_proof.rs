//! Файл: gateway/order_proof.rs
//! Что делает: решение 770, проект 6.6 — чем после перезапуска доказать, что ордера обмена с нашим ID на бирже не было: сколько после отправки биржа ещё
//! может принять подписанный запрос и сколько помнит ID. Значение даёт адаптер и только по официальной странице своей биржи (Venue::order_proof); нет его —
//! решает человек. Живой процесс этим не пользуется: он только ищет ордер. Здесь же — ответы на вопрос «есть ли такой ордер»: доказательство (Venue::find_order) и простое
//! чтение, где сбой отличим от «нет» (Venue::own_order).
//! Кто вызывает: gateway/contract.rs, venues/<биржа>/mod.rs; читать будет обмен (проект 6.6, пакет П6.2). От чего зависит:
//! gateway/{errors, pending}.rs. Настроек нет.

use super::errors::{ErrorCode, GatewayError, GatewayResult};
use super::pending::PendingRef;

/// Признаки биржи. Сроки — в миллисекундах.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderProof {
    /// Дольше этого подписанный запрос биржа не принимает: официальный предел или то, что шлёт код, — что больше.
    pub window_ms: u64,
    /// На сколько метка запроса может опережать часы биржи; не названо страницей — ещё одно окно.
    pub lead_ms: u64,
    /// Сколько биржа находит ордер по своему ID, считая от отправки. Второе чтение «не найден» — не позже.
    pub memory_ms: u64,
    /// Второй ордер с тем же ID биржа отклонит, даже если прежний уже закрыт: новую попытку ставят с прежним ID. Иначе — с новым.
    pub same_id: bool,
}

/// Ответ биржи на вопрос об ордере со своим ID. Оба — прочитанные: сбой, таймаут, лимит, пустой или чужой ответ — ошибка, а не «нет».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderFound {
    /// Запись с этим ID есть; номер ордера у биржи. Наш ли он — решает Venue::resolve_trade.
    There(String),
    /// Биржа прямо ответила, что такого ордера нет.
    Absent,
}

impl OrderFound {
    /// Запись, которую биржа прислала в ответ: свой ID в ней должен быть спрошенным. Принимает: спрошенный ID, ID и номер из записи. Ошибки: BadResponse — запись о
    /// другом ордере или без номера: ответа на вопрос нет.
    pub fn there(asked: &str, client: Option<String>, id: Option<String>) -> GatewayResult<OrderFound> {
        match id {
            Some(id) if client.as_deref() == Some(asked) => Ok(OrderFound::There(id)),
            _ => Err(GatewayError::new(ErrorCode::BadResponse, None, format!("спросили ордер {asked}, в ответе другой или без номера: {client:?}"))),
        }
    }
}

/// Что ответила об ордере с этим своим ID биржа, которая доказать «ордера не было» не умеет (Venue::own_order). Сбой чтения — ошибка, а не ответ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnOrder {
    /// Ордер есть: его номер.
    There(String),
    /// Биржа прямо ответила своим кодом, что такого ордера нет.
    Absent,
    /// Биржа ответила, но её код «ордера нет» документами не назван: её слова.
    Unnamed(String),
}

impl From<OrderFound> for OwnOrder {
    fn from(x: OrderFound) -> Self {
        match x {
            OrderFound::There(id) => Self::There(id),
            OrderFound::Absent => Self::Absent,
        }
    }
}

/// Символ пары и свой ID, по которым спрашивают биржу. Ошибки: BadResponse — в записи их нет.
pub fn asked(p: &PendingRef) -> GatewayResult<(&str, &str)> {
    match (p.symbol.as_deref(), p.client_id.as_deref()) {
        (Some(symbol), Some(client)) => Ok((symbol, client)),
        _ => Err(GatewayError::new(ErrorCode::BadResponse, None, format!("нет символа или своего ID ордера: {p:?}"))),
    }
}

const S: u64 = 1000;
const H: u64 = 3600 * S;

impl OrderProof {
    /// Принимает: окно и опережение в секундах, память в часах. Ошибок нет.
    pub const fn new(window_s: u64, lead_s: u64, memory_h: u64) -> OrderProof {
        OrderProof { window_ms: window_s * S, lead_ms: lead_s * S, memory_ms: memory_h * H, same_id: false }
    }

    /// Биржа отклоняет повтор ID. Ошибок нет.
    pub const fn with_same_id(self) -> OrderProof {
        OrderProof { same_id: true, ..self }
    }
}
