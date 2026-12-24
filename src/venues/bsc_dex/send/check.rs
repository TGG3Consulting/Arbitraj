//! Файл: venues/bsc_dex/send/check.rs
//! Что делает: «Проверить подключение» канала отправки (решение 21): настройки и ключ на месте, адрес отвечает по
//! JSON-RPC. Проверка без настоящей транзакции: канал получает заведомо пустую транзакцию («0x») своим методом
//! отправки и должен ответить ошибкой JSON-RPC (так у JetBuilder в документации: -39403 «Invalid raw transaction»).
//! Ответ-ошибка канала = «Подключено»; нет связи, HTTP 401/403/429, не JSON-RPC — точная причина сбоя.
//! Решение 436: у секвенсора Arbitrum с окном channel.cond_time_window_s проверка идёт условным методом
//! (eth_sendRawTransactionConditional, пустые условия); метод не принимается (−32601) — не «Подключено», причина.
//! К ответу дописан минимум цены газа канала с узла (ArbGasInfo, node/arb_min_gas.rs) и окно условия.
//! Решение 437 (1): при channel.submit_method = sync проверка идёт eth_sendRawTransactionSync (пустая транзакция);
//! метод не принимается (−32601) — не «Подключено», причина; к ответу — метод, срок sync и таймаут HTTP.
//! Кто вызывает: mod.rs (контракт check_send_channel).
//! От чего зависит: send/ready.rs, send/channels.rs, node/arb_min_gas.rs, ctx.rs.
//! Настройки: channel.* [канал]; секрет channel.<id>.key.
//!
//! Методы отправки — шапки файлов каналов; формат ошибки — https://www.jsonrpc.org/specification#error_object ;
//! research/flow/bsc_builders.md, раздел 3.3 (проверка JetBuilder неверной транзакцией).

use crate::core::types::ChannelState;
use crate::gateway::contract::ConnectionCheck;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::arb_min_gas;
use super::channels;
use super::ready;
use super::seq_opts::{self, Submit};

/// Проверка канала. Возвращает: ConnectionCheck. Ошибки: NotConfigured — такого канала нет.
pub async fn check(ctx: &Ctx, id: &str) -> GatewayResult<ConnectionCheck> {
    // Решение 627: строители Ethereum — отдельный список.
    if let Some(b) = super::super::closed::builders::find(ctx, id) {
        return Ok(super::super::closed::bundle::check(ctx, b).await);
    }
    let ch = channels::find(id).ok_or_else(|| {
        ctx.err(
            ErrorCode::NotConfigured,
            format!("Канала «{id}» нет у адаптера DEX"),
        )
    })?;
    let r = match ready::prepare(ctx, ch) {
        Ok(r) => r,
        Err(state) => {
            return Ok(ConnectionCheck {
                ok: false,
                details: describe(&state),
            });
        }
    };
    let mut extra = node_part(ctx, &r);
    // spec-K К-2: адрес чаевых, EOA ли он (eth_getCode пуст) и состояние чаевых.
    if r.ch.tips {
        extra.push_str(&tip_part(ctx, id).await);
    }
    let out = match r.probe(ctx).await {
        Ok(()) => ConnectionCheck {
            ok: true,
            details: format!("Подключено: {} принял запрос{extra}", ch.title),
        },
        Err(e) if answered(e.code) => ConnectionCheck {
            ok: true,
            details: format!(
                "Подключено: {} ответил на пустую транзакцию ошибкой, как и должен — «{}»{extra}",
                ch.title, e.message
            ),
        },
        Err(e) => ConnectionCheck {
            ok: false,
            details: e.message,
        },
    };
    Ok(out)
}

/// Решение 436: у канала с минимумом с узла — значение и блок (ArbGasInfo.getMinimumGasPrice), у канала с окном — окно
/// условия. Принимает: окружение, готовый канал. Возвращает: дописку к ответу (пусто у остальных каналов). Ошибок нет.
fn node_part(ctx: &Ctx, r: &ready::Ready) -> String {
    let mut out = String::new();
    if let (true, Some((block, wei))) = (r.ch.min_from_node(), arb_min_gas::last(ctx)) {
        out.push_str(&format!(
            "; минимум цены газа сети с узла (ArbGasInfo.getMinimumGasPrice): {wei} wei, блок {block}"
        ));
    }
    if let Some(w) = r.cond {
        out.push_str(&format!(
            "; условная отправка eth_sendRawTransactionConditional, окно {w} с (timestampMax)"
        ));
    }
    if let Submit::Sync(t) = r.submit {
        let m = seq_opts::SYNC_METHOD;
        out.push_str(&format!("; отправка {m} (timeoutMs {t} мс)"));
    }
    if let Some(ms) = r.http_ms {
        out.push_str(&format!("; таймаут HTTP отправки {ms} мс"));
    }
    out
}

/// spec-K К-2: «Адрес чаевых: 0x… — EOA да/нет, чаевые: платит / выкл / заблокировано (причина)». Ошибок нет: адрес
/// не задан — «адрес чаевых не задан»; код не прочитан — «EOA: не прочитано».
async fn tip_part(ctx: &Ctx, id: &str) -> String {
    let state = match super::tip_guard::state(ctx, id) {
        super::tip_guard::TipState::Pays => "платит".to_string(),
        super::tip_guard::TipState::Off => "выкл".to_string(),
        super::tip_guard::TipState::Blocked(why) => format!("заблокировано ({why})"),
    };
    let scope = crate::settings::scope::Scope::Channel(id.into());
    let Ok(addr) = ctx.settings.address_in("channel.tip_address", &scope) else {
        return format!("; адрес чаевых не задан, чаевые: {state}");
    };
    let eoa = match super::super::node::rpc::call::<alloy_primitives::Bytes>(ctx, "eth_getCode", serde_json::json!([addr, "latest"])).await {
        Ok(code) if code.is_empty() => "да",
        Ok(_) => "нет",
        Err(_) => "не прочитано",
    };
    format!("; адрес чаевых {addr:#x} — EOA: {eoa}, чаевые: {state}")
}

/// Ошибка пришла от самого канала по JSON-RPC (а не от сети или HTTP).
fn answered(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::ChannelRejected
            | ErrorCode::NonceConflict
            | ErrorCode::InsufficientBalance
            | ErrorCode::GasBelowChannelMin
            | ErrorCode::SwapReverted
    )
}

/// Понятная причина состояния канала.
fn describe(s: &ChannelState) -> String {
    match s {
        ChannelState::Ready => "Готов".into(),
        ChannelState::Disabled => "Канал выключен (channel.enabled)".into(),
        ChannelState::NoKey => "Нужен ключ канала — введите его в секретах (решение 41: без ключа канал не используется)".into(),
        ChannelState::NotConfigured { reason } => reason.clone(),
        ChannelState::Failing { reason } => reason.clone(),
    }
}
