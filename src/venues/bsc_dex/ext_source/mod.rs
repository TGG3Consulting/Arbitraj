//! Файл: venues/bsc_dex/ext_source/mod.rs
//! Что делает: общая точка внешних источников цены, чтобы большие файлы адаптера (venue.rs, resolve.rs,
//! hashflow/execute.rs, exec/*) звали её одной строкой, а ветки источников стояли здесь, по одной на строку (Н9):
//! - подписанный вызов со своего кошелька (RouteMode::Rfq): Dexalot, Swaap, Renegade;
//! - ордер, который исполняет другой участник (RouteMode::PancakeX, RouteMode::Tristero).
//!
//! Этот файл — сравнение котировок, изломы объёма, проверка ключа, ручная котировка; route.rs — режимы и подписи
//! маршрута; trade.rs — исполнение и позднее выяснение исхода; proof.rs — сверка записанных доказательств.
//! Новый источник того же рода добавляется здесь.
//! Кто вызывает: venue.rs, resolve.rs, hashflow/execute.rs, exec/{trade, dry_build_once, market_receipt}.rs.
//! От чего зависит: dexalot, rfq_api, pancakex, tristero, ryze, tokenlon.
//! Настройки: нет своих (у каждого источника — свои).
pub(super) mod proof;
pub(super) mod route;
pub(super) mod trade;

use super::{ctx::Ctx, dexalot, pancakex, parts::Parts, rfq_api, rfq_api::Kind, tristero};
use crate::{
    core::types::{Asset, Quote, Side},
    gateway::{
        contract::ConnectionCheck,
        errors::{ErrorCode, GatewayResult},
        source_quote::{Preview, Request},
    },
};
use rust_decimal::Decimal;

/// Книги источников решения 585 ч. 4 в общем состоянии адаптера (Parts::ext).
#[derive(Clone, Default)]
pub(super) struct Books {
    pub(super) swaap: rfq_api::Book,
    pub(super) renegade: rfq_api::Book,
    pub(super) tristero: tristero::Book,
}

/// Источник подписанного вызова со своего кошелька.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Dexalot,
    Api(Kind),
}
impl Source {
    /// Что делает: источник по имени ручной котировки и проверки ключа. Возвращает: None — имя не наше.
    pub(super) fn by_name(name: &str) -> Option<Self> {
        if name == "dexalot" {
            return Some(Self::Dexalot);
        }
        Kind::by_source(name).map(Self::Api)
    }
    /// Что делает: источник по подписи маршрута (DexRoute.exec_note). Возвращает: None — маршрут не наш.
    pub(super) fn by_note(note: Option<&str>) -> Option<Self> {
        if note == Some(dexalot::LABEL) {
            return Some(Self::Dexalot);
        }
        Kind::of(note).map(Self::Api)
    }
    /// Что делает: подпись маршрута и карточки сделки.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Dexalot => dexalot::LABEL,
            Self::Api(k) => k.label(),
        }
    }
}

/// Что делает: сравнивает прежний итог с Dexalot, Swaap и Renegade по очереди. Возвращает: лучший итог.
pub(super) async fn consider_signed(
    p: &Parts,
    a: &Asset,
    s: Side,
    qty: Decimal,
    old: GatewayResult<Quote>,
) -> GatewayResult<Quote> {
    let old = dexalot::routing::consider(p, a, s, qty, old).await;
    let old = rfq_api::consider(p, Kind::Swaap, a, s, qty, old).await;
    rfq_api::consider(p, Kind::Renegade, a, s, qty, old).await
}

/// Что делает: сравнивает прежний итог с ордерами PancakeSwap X и Tristero по очереди. Возвращает: лучший итог.
pub(super) async fn consider_orders(
    p: &Parts,
    a: &Asset,
    s: Side,
    qty: Decimal,
    old: GatewayResult<Quote>,
) -> GatewayResult<Quote> {
    let old = pancakex::market::consider(p, a, s, qty, old).await;
    tristero::market::consider(p, a, s, qty, old).await
}

/// Что делает: объёмы живых котировок Dexalot, Swaap и Renegade не больше max (venue.rs quote_breaks). Ошибок нет.
pub(super) fn breaks(p: &Parts, a: &Asset, s: Side, max: Decimal) -> Vec<Decimal> {
    let mut out = p.dexalot.breaks(p, a, s, max);
    out.extend(p.ext.swaap.breaks(p, Kind::Swaap, a, s, max));
    out.extend(p.ext.renegade.breaks(p, Kind::Renegade, a, s, max));
    out
}

/// Что делает: «Проверить подключение» ключа источника. Принимает: контекст площадки, имя источника.
/// Ошибки: NotApplicable — у источника нет проверки ключа; остальные — причина самого источника.
pub(super) async fn check_key(ctx: &Ctx, name: &str) -> GatewayResult<ConnectionCheck> {
    match Source::by_name(name) {
        Some(Source::Dexalot) => dexalot::check_key(ctx).await,
        Some(Source::Api(k)) => rfq_api::check_key(ctx, k).await,
        None => Err(ctx.err(ErrorCode::NotApplicable, "Неизвестный источник цен")),
    }
}

/// Что делает: ручная котировка источника. Ошибки: причина самого источника.
pub(super) async fn preview(p: &Parts, s: Source, r: Request) -> GatewayResult<Preview> {
    match s {
        Source::Dexalot => dexalot::preview(p, r).await,
        Source::Api(k) => rfq_api::preview(p, k, r).await,
    }
}
