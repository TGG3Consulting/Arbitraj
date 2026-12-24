//! Файл: venues/bsc_dex/node/chain_send.rs
//! Что делает: решение 627 — сверка сети адреса, который только принимает транзакции (официальные секвенсоры Base и Arbitrum).
//! Метода eth_chainId у них нет: 24.12.2026 mainnet-sequencer.base.org ответил HTTP 403 с кодом −32601, arb1-sequencer —
//! HTTP 200 с −32601. Поэтому тело разбирается при любом коде HTTP: ровно −32601 — «сеть не названа», отправка разрешена и
//! это запомнено отдельно от «подтверждена» (endpoint_chain.rs). Другой chainId, обрыв, 403 без −32601 и прочие ответы —
//! отказ, как у остальных адресов. От чужой сети защищают сверка основного узла до подписи (chain_seen.rs ensure), chainId в
//! подписи и хеш в ответе на отправку (send/ready.rs). Узлы чтения сюда не ходят: у них eth_chainId обязателен.
//! Кто вызывает: send/ready.rs (перед отправкой и «Проверить подключение»).
//! От чего зависит: chain_seen.rs (verify_http), endpoint_chain.rs (endpoint), chain_id.rs, jsonrpc.rs, rpc.rs (status_ok),
//! gateway/http.rs, ctx.rs. Настройки: bsc.node_http_rps (темп), http.*, dex.evm_chain_id.
//!
//! −32601 «Method not found» — https://www.jsonrpc.org/specification#error_object .

use alloy_primitives::U64;
use serde_json::{Value, json};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::http;

use super::super::ctx::Ctx;
use super::super::errors::{self, Op};
use super::endpoint_chain::endpoint;
use super::{chain_id, chain_seen, jsonrpc, rpc};

/// Метода у адреса нет.
const NO_METHOD: i64 = -32601;

/// Сверка сети адреса отправки. Принимает: окружение, «канал только принимает транзакции» (send/channel.rs send_only), адрес.
/// Один запрос на адрес, параллельные ждут его. Ошибки: связь, отказ адреса, BadResponse — другая сеть.
pub async fn verify(ctx: &Ctx, send_only: bool, url: &str) -> GatewayResult<()> {
    if !send_only {
        return chain_seen::verify_http(ctx, url).await;
    }
    let Some(key) = endpoint(ctx, url) else {
        return Ok(());
    };
    let points = &ctx.chains.verified;
    if points.sendable(key) {
        return Ok(());
    }
    let (gate, _) = points.gate(key);
    let _one = gate.lock().await;
    if points.sendable(key) {
        return Ok(());
    }
    let epoch = points.epoch(key);
    super::pace::wait(ctx, 1).await?;
    let limits = ctx.limits()?;
    let body = jsonrpc::request(1, "eth_chainId", &json!([]));
    let (status, text) = http::exchange(ctx.http.post(url).json(&body), limits)
        .await
        .map_err(|f| ctx.tag(errors::from_fail(&f, &limits, rpc::SOURCE)))?;
    if no_method(&text) {
        points.note_unnamed(key, epoch);
        return Ok(());
    }
    let text = rpc::status_ok(status, text, rpc::SOURCE).map_err(|e| ctx.tag(e))?;
    let raw = jsonrpc::parse_text(&text, rpc::SOURCE, Op::Read).map_err(|e| ctx.tag(e))?;
    let got: u64 = jsonrpc::decode::<U64>(&raw, rpc::SOURCE).map_err(|e| ctx.tag(e))?.to();
    let same = if got == key.1 {
        chain_id::same_chain(ctx, got)
    } else {
        Err(format!("Адрес отправки вернул chainId {got}, ожидается {}", key.1))
    };
    if let Err(why) = same {
        points.forget(key);
        return Err(ctx.err(ErrorCode::BadResponse, why));
    }
    points.confirm(key, epoch);
    Ok(())
}

/// Ответ JSON-RPC «метода нет» (ровно −32601 и без result). Ошибок нет.
fn no_method(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .is_ok_and(|v| v["result"].is_null() && v["error"]["code"].as_i64() == Some(NO_METHOD))
}

#[cfg(test)]
mod tests {
    use super::no_method;

    /// Ответы секвенсоров Base и Arbitrum One на eth_chainId, снятые 24.12.2026.
    #[test]
    fn only_method_not_found_means_unnamed() {
        assert!(no_method(r#"{"jsonrpc":"2.0","error":{"code":-32601,"message":"rpc method is not allowed"},"id":1}"#));
        assert!(no_method(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"the method eth_chainId does not exist/is not available"}}"#
        ));
        assert!(!no_method(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32600,"message":"rpc method is not allowed"}}"#));
        assert!(!no_method(r#"{"jsonrpc":"2.0","id":1,"result":"0x2105"}"#));
        assert!(!no_method("<html>403 Forbidden</html>"));
    }
}
