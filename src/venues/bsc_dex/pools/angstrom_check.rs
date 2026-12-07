//! Файл: venues/bsc_dex/pools/angstrom_check.rs
//! Что делает: часть «Проверить подключение» для Angstrom — связка venue.ws_silence_ms / venue.ws_ping_ms потока
//! аттестаций (angstrom_feed.rs) со временем блока сети. Аттестации идут по блокам: если тишина короче времени
//! блока, а свой Ping не задан, поток рвётся между аттестациями — предупреждение с числами. Время блока — разность
//! timestamp последнего блока и его родителя по узлу (eth_getBlockByNumber), не настройка.
//! Кто вызывает: connection.rs.
//! От чего зависит: ctx.rs, node/rpc.rs, families.rs.
//! Настройки: dex.angstrom_attestation_ws [DEX], dex.pool_enabled [DEX], venue.ws_silence_ms, venue.ws_ping_ms.
//!
//! eth_getBlockByNumber — https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/block.yaml

use alloy_primitives::U64;
use serde::Deserialize;
use serde_json::json;

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::families;
use super::family_variant::Variant;

/// Заголовок блока: номер и время (секунды).
#[derive(Deserialize)]
struct Head {
    number: U64,
    timestamp: U64,
}

/// Строки проверки по включённым DEX Angstrom с заданным адресом потока. Принимает: окружение. Возвращает: строки
/// («Angstrom <id>: …»); нет таких DEX — пусто. Ошибок нет (сбой узла — в строке).
pub(in crate::venues::bsc_dex) async fn connection(ctx: &Ctx) -> Vec<String> {
    let ids: Vec<_> = families::all(ctx)
        .into_iter()
        .filter(|f| f.variant == Variant::Angstrom)
        .filter(|f| ctx.dex_flag("dex.pool_enabled", f.id).unwrap_or(false))
        .filter(|f| ctx.dex_text("dex.angstrom_attestation_ws", f.id).is_ok())
        .map(|f| f.id)
        .collect();
    if ids.is_empty() {
        return Vec::new();
    }
    let verdict = verdict(ctx).await.unwrap_or_else(|e| e);
    ids.into_iter()
        .map(|id| format!("Angstrom {id}: {verdict}"))
        .collect()
}

/// Итог связки тишины и Ping. Возвращает: текст (в порядке или ПРЕДУПРЕЖДЕНИЕ). Ошибка — текст (настройка, узел).
async fn verdict(ctx: &Ctx) -> Result<String, String> {
    let silence = ctx.int("venue.ws_silence_ms").map_err(|e| e.message)?;
    let ping = ctx.int("venue.ws_ping_ms").ok();
    let head: Head = rpc::call(ctx, "eth_getBlockByNumber", json!(["latest", false]))
        .await
        .map_err(|e| e.message)?;
    let n = head.number.to::<u64>();
    let parent: Head = rpc::call(
        ctx,
        "eth_getBlockByNumber",
        json!([format!("{:#x}", n.saturating_sub(1)), false]),
    )
    .await
    .map_err(|e| e.message)?;
    let block_ms = head
        .timestamp
        .to::<u64>()
        .saturating_sub(parent.timestamp.to::<u64>())
        .saturating_mul(1000);
    Ok(match ping {
        None if silence < block_ms => format!(
            "ПРЕДУПРЕЖДЕНИЕ — venue.ws_silence_ms {silence} мс меньше времени блока сети {block_ms} мс (блоки {} и {n}), \
             venue.ws_ping_ms не задан: поток аттестаций будет рваться между блоками — задайте venue.ws_ping_ms или \
             тишину больше времени блока",
            n.saturating_sub(1)
        ),
        None => {
            format!("тишина {silence} мс не меньше времени блока {block_ms} мс, свой Ping не задан")
        }
        Some(p) => format!("свой Ping {p} мс, тишина {silence} мс, время блока {block_ms} мс"),
    })
}
