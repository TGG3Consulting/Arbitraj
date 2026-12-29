//! Файл: venues/bitget/market.rs
//! Что делает: подписка на стаканы Bitget по списку монет: делит монеты на соединения (venue.ws_symbols_per_conn монет
//! на соединение) и запускает по задаче на соединение. Состояние пар монет сообщает ядру событием SpotPairs (pairs.rs) —
//! при каждой подписке, в том числе пустой.
//! Кто вызывает: subs.rs (подписка из контракта и пересподписка при смене справочника пар).
//! От чего зависит: ws.rs, ws_conn.rs (пределы), symbols.rs, pairs.rs, book.rs, ctx.rs.
//! Настройки: venue.ws_symbols_per_conn [bitget].
//!
//! Официально (WebSocket intro, https://www.bitget.com/docs/classic/websocket/intro): «Max 1000 channel subscription/
//! connection», рекомендация — «less than 50 channels in one connection» (стабильность); «Max 100 connections/IP».

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::core::types::{Pair, VenueId};
use crate::gateway::by_pair;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::book::Books;
use super::ctx::Ctx;
use super::pairs::Snapshot;
use super::symbols::Symbols;
use super::ws;

/// Наибольшее число каналов на соединение — «Max 1000 channel subscription/connection».
const CHANNELS_PER_CONN: usize = 1000;

/// Подписывается на стаканы пар (решение 770: монета и валюта), порядок — ядра: по нему же идёт круг ставок. Монеты без торгуемой пары Bitget пропускаются с записью в журнал.
/// Возвращает: задачи соединений, снимок пар и символы подписанных пар (для обновления комиссий).
/// Ошибки: NotConfigured (настройки), справочник пар.
pub async fn subscribe(
    ctx: &Ctx,
    symbols: &Symbols,
    books: &Books,
    assets: Vec<Pair>,
    out: mpsc::Sender<MarketEvent>,
    snapshot: Option<(Snapshot, chrono::DateTime<chrono::Utc>)>,
) -> GatewayResult<(Vec<JoinHandle<()>>, Snapshot, Vec<String>)> {
    let per_conn = ctx.int("venue.ws_symbols_per_conn")? as usize;
    let max = CHANNELS_PER_CONN;
    if per_conn == 0 || per_conn > max {
        return Err(bad(
            ctx,
            format!(
                "venue.ws_symbols_per_conn = {per_conn}: у Bitget от 1 до {max} каналов на соединение (рекомендация документации — меньше 50)"
            ),
        ));
    }
    // Настройки соединения проверяются до запуска: ошибка видна сразу, а не в журнале каждого соединения.
    ws::config(ctx).map_err(|m| bad(ctx, m))?;
    let (snap, loaded_at) = match snapshot {
        Some(s) => s,
        None => {
            symbols.ensure_fresh(ctx).await?;
            Snapshot::of_pairs(symbols, &assets)
                .ok_or_else(|| bad(ctx, "справочник пар Bitget не получен".to_string()))?
        }
    };
    // Решение 770: пара обмена и пары к другой валюте — отдельными записями (gateway/by_pair.rs).
    let missing = by_pair::missing_main(&ctx.journal, &ctx.settings, super::ctx::ID, &assets, &snap.missing).await;
    if let Some(first) = missing.first() {
        let m = format!(
            "Bitget: нет торгуемой пары Classic для {} записей подписки, первая: {first}",
            missing.len(),
        );
        ctx.log(Level::Warn, "venue.subscribe", m).await;
    }
    if snap.reality > 0 {
        let m = format!(
            "Bitget: для {} записей подписки нужен Reality API (UTA)",
            snap.reality
        );
        ctx.log(Level::Info, "venue.subscribe", m).await;
    }
    let _ = out
        .send(snap.event(VenueId(super::ctx::ID.to_string()), loaded_at))
        .await;
    // Решение 202: прежние соединения остановлены (subs.rs) — сторож видит только соединения этой подписки.
    books.feed.clear();
    let mut tasks = Vec::new();
    for (i, chunk) in snap.books.chunks(per_conn).enumerate() {
        tasks.push(tokio::spawn(ws::run(
            ctx.clone(),
            format!("market-{}", i + 1),
            chunk.to_vec(),
            symbols.clone(),
            books.clone(),
            out.clone(),
        )));
    }
    let syms: Vec<String> = snap.books.iter().map(|(_, s)| s.clone()).collect();
    Ok((tasks, snap, syms))
}

/// Ошибка настройки.
fn bad(ctx: &Ctx, msg: String) -> GatewayError {
    ctx.tag(GatewayError::new(ErrorCode::NotConfigured, None, msg))
}
