//! Файл: core/no_price.rs
//! Что делает: структурированная причина состояния «нет цены» направления (решение 510): вид (код ошибки шлюза или
//! свой вид ядра), сторона (покупка / продажа), площадка и прежний текст для человека. Сводка счётчиков по видам —
//! считается при запросе из строк «Живого экрана» (горячий путь не трогает).
//! Кто вызывает: core/prices.rs, core/{ticker_unit_check, side_quote, evaluate}.rs (ставят причину), core/signal.rs (State::NoPrice), api/core_api.rs (сводка).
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
    /// Решение 561 (ticker_unit_check.rs): цены сторон расходятся на порядок, а единица тикера биржи не подтверждена
    /// (или число владельца venue.ticker_units не сходится с ценами).
    UnitUnconfirmed,
    /// Решение 622: стакан монеты не пришёл ни с одной биржи — опорной цены нет (prices.rs).
    NoRefPrice,
    /// Решение 622: единица биржи или множитель контракта не подтверждены (settlement_unit.rs ratio, unit_ratio.rs).
    UnitRatio,
    /// Решение 622: валюты сторон не подтверждены одной монетой (cash_same.rs).
    CashUnconfirmed,
    /// Решение 622: налоги монеты ещё не проверены (evaluate.rs).
    TaxNotChecked,
    /// Решение 622: нет площадки или кошелька DEX для стороны (dex_account.rs venue_dir).
    NoVenue,
    /// Остальные причины — только текст (срок пересчёта вышел, ошибки модели расчёта и т. п.).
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

    /// Что делает: решение 622 — причина «настройка не задана или не читается» с кодом ошибки (NotConfigured …).
    /// Принимает: площадку настройки, ошибку. Возвращает: причину с прежним текстом (только сообщение). Ошибок нет.
    pub fn setting(venue: &VenueId, e: &GatewayError) -> Self {
        Self {
            kind: NoPriceKind::Gateway(e.code),
            side: None,
            venue: Some(venue.clone()),
            text: e.message.clone(),
        }
    }

    /// Что делает: решение 622 — своя причина не про одну сторону, для `map_err`. Принимает: вид. Возвращает: функцию
    /// «текст → причина». Ошибок нет.
    pub fn of(kind: OwnKind) -> impl Fn(String) -> Self {
        move |text| Self::own(kind, None, None, text)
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

