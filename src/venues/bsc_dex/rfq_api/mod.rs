//! Файл: venues/bsc_dex/rfq_api/mod.rs
//! Что делает: решение 585 ч. 4 (группа 3) — RFQ по API со своего кошелька: Swaap Maker V2 и Renegade (внешнее
//! совпадение). Маркетмейкер отдаёт готовый calldata на свой контракт (Swaap — router из ответа, Renegade —
//! settlement_tx.to); кошелёк сделки отправляет его сам. Каркас — как у Dexalot (dexalot/): книга подписанных
//! котировок в Parts, ветка в hashflow/execute.rs send_selected после prior(), Gate::Swaap / Gate::Renegade в
//! hashflow/dispatch.rs, доказательство в SwapCtx (swaap / renegade), подпись в exec/trade.rs by_whom.
//! Котировка — только финальная (quote_stage::is_final): firm-запрос в пределах *.quote_budget_ms, симуляция платежа
//! кошелька eth_simulateV1 (exec/erc20_measure.rs) на блоке, сверка роли контракта (адрес + keccak кода).
//! В круги DEX ↔ DEX не входит (И4 проекта: подпись выдаётся на адрес нашего кошелька).
//! Кто вызывает: venue.rs (consider, breaks, проверка ключа, ручная котировка), hashflow/execute.rs, hashflow/dispatch.rs.
//! От чего зависит: exec/erc20_measure.rs, exec/signed_call.rs, quote/wallet_rfq.rs, hashflow (native_send, routing).
//! Настройки: swaap.* / renegade.* [площадка DEX] (settings/catalog/dex_rfq_api.rs); секреты swaap.api_key,
//! renegade.api_key, renegade.api_secret (только имена; значения — хранилище).
mod book;
mod check;
mod client;
mod firm;
mod proof;
mod renegade;
mod roles;
mod routing;
mod swaap;
mod trade;
mod worst;
#[cfg(test)]
#[path = "worst_tests.rs"]
mod worst_tests;
pub(super) use book::Book;
pub(super) use check::check_key;
pub(super) use firm::preview;
pub(super) use proof::Saved;
pub(super) use routing::{available, consider};
pub(super) use trade::trade;

use super::{ctx::Ctx, parts::Parts};
use crate::gateway::errors::{ErrorCode, GatewayError};
use serde::{Deserialize, Serialize};

/// Подпись маршрута (RouteMode::Rfq, exec_note) и карточки сделки.
pub(super) const SWAAP: &str = "Swaap RFQ";
pub(super) const RENEGADE: &str = "Renegade RFQ";

/// Имена настроек источника (статические строки — имя не собирается на каждой котировке).
pub(super) struct Keys {
    pub(super) trading: &'static str,
    pub(super) roles: &'static str,
    pub(super) quote_budget_ms: &'static str,
    pub(super) min_validity_ms: &'static str,
    pub(super) gas_budget_native: &'static str,
}

/// Источник котировки. Один каркас — два протокола.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Kind {
    Swaap,
    Renegade,
}
impl Kind {
    /// Что делает: источник по подписи маршрута. Принимает: exec_note. Возвращает: None — не наш маршрут.
    pub(super) fn of(note: Option<&str>) -> Option<Self> {
        match note {
            Some(SWAAP) => Some(Self::Swaap),
            Some(RENEGADE) => Some(Self::Renegade),
            _ => None,
        }
    }
    /// Что делает: источник по имени ручной котировки и проверки ключа («swaap», «renegade»).
    pub(super) fn by_source(s: &str) -> Option<Self> {
        match s {
            "swaap" => Some(Self::Swaap),
            "renegade" => Some(Self::Renegade),
            _ => None,
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Swaap => SWAAP,
            Self::Renegade => RENEGADE,
        }
    }
    pub(super) fn source(self) -> &'static str {
        match self {
            Self::Swaap => "swaap",
            Self::Renegade => "renegade",
        }
    }
    /// Что делает: имена настроек источника.
    pub(super) fn keys(self) -> &'static Keys {
        match self {
            Self::Swaap => &Keys {
                trading: "swaap.trading",
                roles: "swaap.roles",
                quote_budget_ms: "swaap.quote_budget_ms",
                min_validity_ms: "swaap.min_validity_ms",
                gas_budget_native: "swaap.gas_budget_native",
            },
            Self::Renegade => &Keys {
                trading: "renegade.trading",
                roles: "renegade.roles",
                quote_budget_ms: "renegade.quote_budget_ms",
                min_validity_ms: "renegade.min_validity_ms",
                gas_budget_native: "renegade.gas_budget_native",
            },
        }
    }
}

/// Что делает: книга подписанных котировок источника в общем состоянии адаптера.
pub(super) fn book(p: &Parts, k: Kind) -> &Book {
    match k {
        Kind::Swaap => &p.ext.swaap,
        Kind::Renegade => &p.ext.renegade,
    }
}

/// Что делает: включена ли торговля источником (*.trading; не задана — нет, И1 проекта).
pub(super) fn enabled(ctx: &Ctx, k: Kind) -> bool {
    ctx.flag(k.keys().trading).unwrap_or(false)
}

/// Что делает: срок котировки (секунды) не истёк и остаток не меньше *.min_validity_ms. Не задана — нет.
pub(super) fn timely(ctx: &Ctx, k: Kind, exp: u64) -> bool {
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    exp.checked_mul(1000).is_some_and(|e| {
        e > now
            && ctx
                .int(k.keys().min_validity_ms)
                .is_ok_and(|ms| e - now >= ms)
    })
}

pub(super) fn fail(ctx: &Ctx, msg: impl Into<String>) -> GatewayError {
    ctx.err(ErrorCode::BadResponse, msg)
}
