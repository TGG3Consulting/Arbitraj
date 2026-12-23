//! Режимы и подписи маршрута внешних источников цены (Н9: списки режимов стояли в venue.rs и exec/trade.rs).
//! Кто вызывает: venue.rs (изломы объёма, финальная котировка), exec/trade.rs (подпись), exec/dry_build_once.rs.
//! От чего зависит: core/types (RouteMode), подписи источников. Настройки: нет.
use super::Source;
use crate::{
    core::types::RouteMode,
    gateway::errors::{ErrorCode, GatewayError},
    venues::bsc_dex::{airswap, ctx::Ctx, epsilon, gladius, native_rfq, textile, tokenlon},
};

/// Что делает: цена маршрута — внешний источник, а не пулы (у пулов свои изломы объёма). Ошибок нет.
pub(in crate::venues::bsc_dex) fn external(mode: RouteMode) -> bool {
    matches!(
        mode,
        RouteMode::RfqIndicative
            | RouteMode::ZeroEx(_)
            | RouteMode::Raindex(_)
            | RouteMode::NativeRfqSettlement(_)
            | RouteMode::RaindexSettlement(_)
            | RouteMode::PancakeX(_)
            | RouteMode::Tristero(_)
            | RouteMode::Relay(_)
            | RouteMode::RelayIndicative
            | RouteMode::Rfq(_)
            | RouteMode::Orderbook(_)
            | RouteMode::Slot(_)
            | RouteMode::PropSettlementSlot(_)
            | RouteMode::OrderbookIndicative
            | RouteMode::SlotIndicative
    )
}

/// Что делает: билета ещё нет — перед исполнением нужна финальная котировка. Принимает: режим маршрута поручения.
pub(in crate::venues::bsc_dex) fn indicative(mode: Option<RouteMode>) -> bool {
    matches!(
        mode,
        Some(
            RouteMode::RfqIndicative
                | RouteMode::Raindex(None)
                | RouteMode::PancakeX(None)
                | RouteMode::Tristero(None)
                | RouteMode::RelayIndicative
                | RouteMode::OrderbookIndicative
                | RouteMode::SlotIndicative
        )
    )
}

/// Что делает: отказ сухой сборки маршрута пулов для внешней цены.
pub(in crate::venues::bsc_dex) fn not_pool(ctx: &Ctx) -> GatewayError {
    ctx.err(
        ErrorCode::NotApplicable,
        "Выбранная внешняя цена проверяется с кошельком в адаптере источника",
    )
}

/// Что делает: кто исполняет маршрут RouteMode::Rfq / RfqIndicative. Принимает: DexRoute.exec_note.
/// У первых маршрутов Hashflow отсутствовал маркер источника. Для отправленного обмена восстановление берёт
/// первоначальное имя исполнителя из SwapCtx.who.
pub(in crate::venues::bsc_dex) fn rfq_label(note: Option<&str>) -> &'static str {
    if let Some(s) = Source::by_note(note) {
        return s.label();
    }
    match note {
        Some(tokenlon::LABEL) => tokenlon::LABEL,
        Some(airswap::LABEL) => airswap::LABEL,
        Some(textile::LABEL) => textile::LABEL,
        Some(epsilon::DIRECT) => epsilon::DIRECT,
        Some(epsilon::LABEL) => epsilon::LABEL,
        Some(gladius::LABEL) => gladius::LABEL,
        Some(native_rfq::LABEL) => native_rfq::LABEL,
        _ => "Hashflow RFQT",
    }
}
