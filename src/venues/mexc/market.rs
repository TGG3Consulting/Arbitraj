//! Файл: venues/mexc/market.rs
//! Что делает: подписка на стаканы MEXC по списку монет: делит монеты на соединения
//! (venue.ws_symbols_per_conn монет на соединение) и запускает по задаче на соединение.
//! Состояние пар монет и монеты, которыми можно торговать через API, сообщает ядру событием SpotPairs (pairs.rs).
//! Кто вызывает: subs.rs (подписка из контракта и пересподписка при смене справочника пар).
//! От чего зависит: ws.rs, symbols.rs, pairs.rs, book.rs, ctx.rs.
//! Решение 420: задана venue.fast_book_interval — у пары 2 подписки (снимки и изменения), монет на соединение не больше
//! 30 / 2 = 15 (меньшее из venue.ws_symbols_per_conn и 15; урезано — строка журнала).
//! Настройки: venue.ws_symbols_per_conn, venue.depth_levels, venue.fast_book_interval; venue.order_type — для
//! признака пары «MEXC не примет наш ордер» (решение 254, pairs.rs).
//!
//! Официально (https://www.mexc.com/api-docs/spot-v3/websocket-market-streams/): «One ws connection supports a maximum
//! of 30 subscriptions», превышение — «Any subscription will be invalid after the limit is exceeded» (FAQ); уровни
//! частичного стакана — 5, 10, 20 (partial-book-depth-streams). Предела соединений с одного IP в документации нет.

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

/// Предел подписок на одно соединение — из официальной документации MEXC.
pub const MAX_TOPICS_PER_CONN: u64 = 30;
/// Решение 420: подписок на пару с быстрым стаканом — канал снимков и канал изменений.
pub const TOPICS_PER_FAST_PAIR: u64 = 2;
/// Допустимые уровни частичного стакана — из официальной документации MEXC.
const DEPTH_LEVELS: [u64; 3] = [5, 10, 20];

/// Подписывается на стаканы пар (решение 770: монета и валюта). Порядок пар — ядра: по нему же идёт круг ставок. Монеты, которых нет среди торгуемых пар MEXC, пропускаются
/// с записью в журнал. Возвращает: запущенные задачи соединений и символы подписанных пар (по ним subs.rs ведёт
/// обновление комиссий) —
/// вызывающий хранит их и останавливает перед новой подпиской, — и снимок пар (pairs.rs), с которым
/// pairs_watch.rs сравнивает обновлённый справочник пар.
/// Ошибки: NotConfigured (настройки вне пределов документации или не заданы), справочник пар.
pub async fn subscribe(
    ctx: &Ctx,
    symbols: &Symbols,
    books: &Books,
    assets: Vec<Pair>,
    out: mpsc::Sender<MarketEvent>,
) -> GatewayResult<(Vec<JoinHandle<()>>, Snapshot, Vec<String>)> {
    let per_conn = ctx.int("venue.ws_symbols_per_conn")?;
    if per_conn > MAX_TOPICS_PER_CONN {
        return Err(bad(
            ctx,
            format!(
                "venue.ws_symbols_per_conn = {per_conn}: у MEXC не больше {MAX_TOPICS_PER_CONN} подписок на соединение"
            ),
        ));
    }
    let levels = ctx.int("venue.depth_levels")?;
    if !DEPTH_LEVELS.contains(&levels) {
        return Err(bad(
            ctx,
            format!("venue.depth_levels = {levels}: MEXC поддерживает только {DEPTH_LEVELS:?}"),
        ));
    }
    symbols.ensure_fresh(ctx).await?;
    let order_type = ctx.text("venue.order_type").ok();
    let snap = Snapshot::of_pairs(symbols, &assets, order_type.as_deref());
    note(ctx, &assets, &snap).await;
    // Ядру — состояние пар и монеты, которыми можно торговать через API (pairs.rs): по ним ядро ставит причины отсева
    // и подписывает DEX (core/subscribe.rs). Шлётся при каждой подписке, в том числе пустой (площадка выключена — пар нет).
    let loaded_at = symbols
        .loaded_at()
        .ok_or_else(|| bad(ctx, "справочник пар MEXC не получен".to_string()))?;
    let _ = out
        .send(snap.event(VenueId(super::ctx::ID.to_string()), loaded_at))
        .await;
    let ok = snap.books.clone();
    let per_conn = fast_cap(ctx, per_conn).await;
    let chunks: Vec<Vec<(Pair, String)>> =
        ok.chunks(per_conn as usize).map(|c| c.to_vec()).collect();
    // Решение 202: прежние соединения остановлены (subs.rs) — сторож видит только соединения этой подписки.
    books.feed.clear();
    let mut tasks = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let name = format!("market-{}", i + 1);
        tasks.push(tokio::spawn(ws::run(
            ctx.clone(),
            name,
            chunk.clone(),
            books.clone(),
            out.clone(),
        )));
    }
    // Ставки комиссии подписанных пар обновляются фоном (котировка берёт их из памяти). Задачу обновления держит
    // subs.rs: при том же списке символов круг tradeFee не начинается заново (решение 131).
    let syms: Vec<String> = ok.iter().map(|(_, s)| s.clone()).collect();
    Ok((tasks, snap, syms))
}

/// Решение 420: монет на соединение при быстром стакане — не больше MAX_TOPICS_PER_CONN / 2 (шапка); урезано —
/// строка журнала. Принимает: окружение, venue.ws_symbols_per_conn. Возвращает: монет на соединение. Ошибок нет.
async fn fast_cap(ctx: &Ctx, per_conn: u64) -> u64 {
    let cap = MAX_TOPICS_PER_CONN / TOPICS_PER_FAST_PAIR;
    if ctx.text("venue.fast_book_interval").is_err() || per_conn <= cap {
        return per_conn;
    }
    let m = format!(
        "MEXC: быстрый стакан (решение 420) — 2 подписки на пару, venue.ws_symbols_per_conn = {per_conn} урезано до {cap} монет на соединение (предел MEXC {MAX_TOPICS_PER_CONN} подписок)"
    );
    let _ = ctx
        .journal
        .write(
            Level::Warn,
            "venue.subscribe",
            Some(super::ctx::ID),
            m,
            None,
        )
        .await;
    cap
}

/// Запись в журнал: монеты без торгуемой пары, пары, где MEXC не примет наш ордер (решение 254), и пары, закрытые
/// для API. Ошибок нет.
async fn note(ctx: &Ctx, assets: &[Pair], snap: &Snapshot) {
    let mut lines = vec![];
    // Решение 770: пара обмена и пары к другой валюте — отдельными записями (gateway/by_pair.rs).
    let missing = by_pair::missing_main(&ctx.journal, &ctx.settings, super::ctx::ID, assets, &snap.missing).await;
    if !missing.is_empty() {
        lines.push(format!(
            "MEXC: нет торгуемой пары для {} монет: {}",
            missing.len(),
            missing.join(", ")
        ));
    }
    let blocked = snap.order_blocked();
    if !blocked.is_empty() {
        lines.push(format!(
            "MEXC: биржа не примет наш ордер (venue.order_type) на {} парах — в расчёт не берутся (решение 254): {}",
            blocked.len(),
            blocked.join("; ")
        ));
    }
    let closed = snap.api_closed();
    if !closed.is_empty() {
        lines.push(format!(
            "MEXC: пара не торгуется через API (не разрешена ключу в selfSymbols, isSpotTradingAllowed или tradeSideType) у {} монет: {}",
            closed.len(),
            closed.join(", ")
        ));
    }
    for m in lines {
        let _ = ctx
            .journal
            .write(
                Level::Warn,
                "venue.subscribe",
                Some(super::ctx::ID),
                m,
                None,
            )
            .await;
    }
}

/// Ошибка настройки.
fn bad(ctx: &Ctx, msg: String) -> GatewayError {
    ctx.tag(GatewayError::new(ErrorCode::NotConfigured, None, msg))
}
