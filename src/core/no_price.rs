//! Файл: core/no_price.rs
//! Что делает: структурированная причина состояния «нет цены» направления (решение 510): вид (код ошибки шлюза или
//! свой вид ядра), сторона (покупка / продажа), площадка и прежний текст для человека. Сводка счётчиков по видам —
//! считается при запросе из строк «Живого экрана» (горячий путь не трогает).
//! Кто вызывает: core/prices.rs (ставит причину), core/signal.rs (State::NoPrice), api/core_api.rs (сводка).
//! От чего зависит: gateway/errors.rs (ErrorCode), core/types (Side, VenueId), core/signal_types.rs (SpreadView).
//! Настройки: нет.

use std::collections::BTreeMap;

use serde::Serialize;

use super::signal_types::{SpreadView, State};
use crate::core::types::{Side, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError};

/// Свой вид причины ядра (не ошибка шлюза).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum OwnKind {
    /// prices.rs compare: опорная цена в единицах покупки округлена до нуля.
    RefPriceZero,
    /// prices.rs compare: одна измеренная акция выходит за бюджет или минимум направления.
    ShareOutOfRange,
    /// prices.rs compare: нет исполнимого объёма (глубина 0 на стороне).
    NoFillableQty,
    /// prices.rs fee_usdt: комиссия в валюте, которая в грубом спреде не пересчитывается.
    FeeCurrency,
    /// Остальные причины — только текст (нет опорной цены, не задана настройка, налоги не проверены и т. п.).
    Other,
}

/// Вид причины: код ошибки шлюза или свой вид ядра. В JSON — строка имени (untagged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum NoPriceKind {
    Gateway(ErrorCode),
    Own(OwnKind),
}

/// Причина «нет цены». Текст для человека — прежний (Display отдаёт только его).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoPriceReason {
    pub kind: NoPriceKind,
    /// Сторона направления; None — причина не про одну сторону.
    pub side: Option<Side>,
    /// Площадка; None — не про одну площадку.
    pub venue: Option<VenueId>,
    /// Прежний текст причины.
    pub text: String,
}

impl NoPriceReason {
    /// Что делает: причина из ошибки котировки шлюза. Принимает: сторону, площадку, ошибку.
    /// Возвращает: причину с текстом «<площадка>: <сообщение>» (как раньше). Ошибок нет.
    pub fn gateway(side: Side, venue: &VenueId, e: &GatewayError) -> Self {
        Self {
            kind: NoPriceKind::Gateway(e.code),
            side: Some(side),
            venue: Some(venue.clone()),
            text: format!("{}: {}", venue.0, e.message),
        }
    }

    /// Что делает: причина своего вида ядра. Принимает: вид, сторону, площадку, текст. Ошибок нет.
    pub fn own(kind: OwnKind, side: Option<Side>, venue: Option<&VenueId>, text: String) -> Self {
        Self {
            kind: NoPriceKind::Own(kind),
            side,
            venue: venue.cloned(),
            text,
        }
    }
}

impl std::fmt::Display for NoPriceReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// Любой текст без структуры — вид Other (прежние причины, которые прошли через `?`).
impl From<String> for NoPriceReason {
    fn from(text: String) -> Self {
        Self::own(OwnKind::Other, None, None, text)
    }
}

impl From<&str> for NoPriceReason {
    fn from(text: &str) -> Self {
        Self::from(text.to_string())
    }
}

/// Строка сводки: вид, сторона, площадка и сколько направлений.
#[derive(Debug, Clone, Serialize)]
pub struct CountRow {
    pub kind: String,
    pub side: Option<Side>,
    pub venue: Option<String>,
    pub count: usize,
}

/// Сводка «нет цены»: всего и по видам / сторонам / площадкам.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub total: usize,
    pub by_kind: BTreeMap<String, usize>,
    pub rows: Vec<CountRow>,
}

/// Имя вида строкой (как в JSON). Ошибок нет.
pub fn kind_name(k: NoPriceKind) -> String {
    match k {
        NoPriceKind::Gateway(c) => format!("{c:?}"),
        NoPriceKind::Own(o) => format!("{o:?}"),
    }
}

/// Что делает: считает строки «нет цены» по видам. Принимает: строки «Живого экрана».
/// Возвращает: сводку (строки — по убыванию числа). Ошибок нет.
pub fn summary(views: &[SpreadView]) -> Summary {
    let mut by_kind = BTreeMap::new();
    let mut rows: BTreeMap<(String, String, String), CountRow> = BTreeMap::new();
    let mut total = 0;
    for v in views {
        let State::NoPrice(r) = &v.state else { continue };
        total += 1;
        let kind = kind_name(r.kind);
        *by_kind.entry(kind.clone()).or_insert(0) += 1;
        let venue = r.venue.as_ref().map(|x| x.0.clone());
        let key = (kind.clone(), format!("{:?}", r.side), venue.clone().unwrap_or_default());
        rows.entry(key)
            .or_insert(CountRow { kind, side: r.side, venue, count: 0 })
            .count += 1;
    }
    let mut rows: Vec<_> = rows.into_values().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.count));
    Summary { total, by_kind, rows }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Вид из кода шлюза и прежний текст; From<String> — Other.
    #[test]
    fn kinds_and_text() {
        let r: NoPriceReason = "нет котировки".into();
        assert_eq!(r.kind, NoPriceKind::Own(OwnKind::Other));
        assert_eq!(r.to_string(), "нет котировки");
        let j = serde_json::to_value(NoPriceReason::own(
            OwnKind::NoFillableQty,
            Some(Side::Buy),
            Some(&VenueId("bingx".into())),
            "x".into(),
        ))
        .unwrap();
        assert_eq!(j["kind"], "NoFillableQty");
        assert_eq!(j["venue"], "bingx");
        let g = serde_json::to_value(NoPriceKind::Gateway(ErrorCode::Timeout)).unwrap();
        assert_eq!(g, "Timeout");
        assert_eq!(kind_name(NoPriceKind::Gateway(ErrorCode::Timeout)), "Timeout");
    }
}
