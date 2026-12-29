//! Файл: replay/raw_venue.rs
//! Что делает: разбор одной строки журнала биржи кодом её адаптера → входы ядра (справочник пар SpotPairs, справочник
//! сетей, стакан, ставка комиссии) или пометка «нет входа». Сама биржа — raw_bingx.rs, raw_mexc.rs. Обёртка ответа
//! REST {code, data} снимается как у адаптеров (bingx/rest.rs parse: code 0 → data; mexc/reply.rs parse: code 0/200 →
//! data, без поля code — весь ответ); ответ с другим кодом — справочник не обновляется (как у бота).
//! Кто вызывает: replay/raw_run.rs.
//! От чего зависит: gateway/events.rs, core/types, settings/store.rs, replay/raw_bingx.rs, replay/raw_mexc.rs.
//! Настройки: через биржи — venue.quote_asset, venue.bsc_network, venue.order_type, venue.deposit_min_absent_ok.

use rust_decimal::Decimal;
use serde_json::Value;

use std::collections::HashMap;

use crate::core::types::{Asset, CoinNetworkInfo, OrderBook, PriceLevel, VenueId};
use crate::gateway::events::MarketEvent;
use crate::settings::store::Store;

use super::raw_read::RawLine;

/// Что дала строка журнала.
pub enum Decoded {
    /// Справочник пар (MarketEvent::SpotPairs).
    Pairs(Box<MarketEvent>),
    /// Справочник сетей биржи (только сеть BSC с адресом — как net_chain для сети по умолчанию).
    Networks(Vec<CoinNetworkInfo>),
    /// Стакан пары (received_at = t строки).
    Book(OrderBook),
    /// Ставка комиссии тейкера из ответа REST (пара ответа не известна — в пути нет параметров).
    Fee(Decimal),
    /// Вход есть в журнале, но разобрать его как бот нельзя — что именно.
    NoInput(String),
    /// Не вход фильтра и сигнала (ping, ответ подписки, баланс и т. п.).
    Skip,
}

/// Разборщик одной биржи (свои справочники адаптера между строками).
pub enum Parser {
    Bingx(super::raw_bingx::Bingx),
    Mexc(super::raw_mexc::Mexc),
}

impl Parser {
    /// Что делает: разборщик по имени биржи. Принимает: имя папки. Возвращает: разборщик или None — биржа не
    /// поддержана прогоном. Ошибок нет.
    pub fn of(venue: &str) -> Option<Parser> {
        match venue {
            "bingx" => Some(Parser::Bingx(Default::default())),
            "mexc" => Some(Parser::Mexc(Default::default())),
            _ => None,
        }
    }

    /// Что делает: разбор строки. Принимает: строку, настройки момента. Возвращает: входы. Ошибок нет (причины —
    /// Decoded::NoInput).
    pub fn decode(&mut self, l: &RawLine, s: &Store) -> Vec<Decoded> {
        match self {
            Parser::Bingx(p) => p.decode(l, s),
            Parser::Mexc(p) => p.decode(l, s),
        }
    }
}

/// Что делает: тело ответа REST без обёртки. Принимает: текст. Возвращает: data (или весь ответ без code); None —
/// не JSON или код ошибки. Ошибок нет.
pub fn rest_data(text: &str) -> Option<Value> {
    let mut v: Value = serde_json::from_str(text).ok()?;
    match v.get("code").and_then(Value::as_i64) {
        Some(0) | Some(200) => Some(v.as_object_mut()?.remove("data").unwrap_or(Value::Null)),
        Some(_) => None,
        None => Some(v),
    }
}

/// Что делает: время строки как DateTime. Принимает: мс. Ошибок нет (вне диапазона — 0).
pub fn at(ms: i64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

/// Что делает: путь REST из соединения «rest <путь>». Принимает: соединение. Возвращает: путь или None (WS).
pub fn rest_path(conn: &str) -> Option<&str> {
    conn.strip_prefix("rest ")
}

/// Что делает: стакан пары из разобранного кадра WS адаптера (монету — по символу из справочника пар биржи; время
/// получения — t строки журнала, а не часы прогона). Принимает: биржу, символ → тикер, монеты подписки, символ, уровни,
/// время биржи, t. Возвращает: Book или NoInput (символ до справочника пар). Ошибок нет.
#[allow(clippy::too_many_arguments)]
pub fn book(
    venue: &str,
    rev: &HashMap<String, String>,
    assets: &HashMap<String, Asset>,
    symbol: String,
    bids: Vec<PriceLevel>,
    asks: Vec<PriceLevel>,
    exchange_time: Option<chrono::DateTime<chrono::Utc>>,
    t: i64,
) -> Decoded {
    let Some(tk) = rev.get(&symbol) else {
        return Decoded::NoInput(format!("{venue}: стакан {symbol} до справочника пар"));
    };
    let asset = assets.get(tk).cloned().unwrap_or(Asset {
        ticker: tk.clone(),
        chain: None,
        contract: None,
    });
    Decoded::Book(OrderBook {
        venue: VenueId(venue.into()),
        asset,
        bids,
        asks,
        exchange_time,
        received_at: at(t),
        cash: crate::core::types::Cash::Base,
    })
}
