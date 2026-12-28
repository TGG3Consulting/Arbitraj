//! Файл: venues/htx/book_print.rs
//! Что делает: решение 213 для HTX (решения 202/213 для всех бирж, Тигран 08.11) — подтверждение тихой пары ПО
//! СОДЕРЖИМОМУ стакана (BookVersion.print, как у MEXC, OKX, Poloniex): один публичный запрос GET /market/depth (symbol,
//! depth = venue.depth_levels — столько уровней даёт снимок mbp.refresh, type = step0 — без объединения цен), из ответа —
//! первые N уровней bids/asks; после ответа — первые N уровней стакана в памяти (book.rs print — по нему считается
//! котировка). Сравнивает ядро (core/feed_print.rs).
//! Почему не по номеру: у снимка mbp.refresh есть seqNum («Sequence number of the message»), у ответа REST — version
//! («Internal data»); документация не связывает их (seqNum — у тем MBP, version — у /market/depth и темы
//! market.$symbol.depth.$type) — номер не сравнивается.
//! Решение 238: тот же запрос и разбор — снимок стакана пары для ордера (snapshot, контракт quote_rest), когда стакан
//! потока устарел: все уровни ответа (levels_of).
//! Решение 751: snapshot_depth без depth — самый полный стакан для продажи, которой обычного не хватило (контракт quote_deep).
//! Кто вызывает: mod.rs (book_version, quote_rest, quote_deep).
//! От чего зависит: rest.rs (public — паузы и коды HTX там; reply.rs отдаёт tick), ctx.rs (настройки), depth.rs
//! (levels — разбор уровней, как у кадра), book.rs (Books::print), gateway/feed_health.rs.
//! Настройки: venue.depth_levels [htx] (N; у mbp.refresh 5, 10 или 20 — ws.rs), адрес REST и прочее — rest.rs.
//!
//! Официально (https://huobiapi.github.io/docs/spot/v1/en/, «Market Data → Get Market Depth»): GET /market/depth;
//! symbol; depth — «5, 10, 20», по умолчанию 20 («when type is set to "step0", the default value of "depth" is 150»
//! — поэтому depth шлётся всегда); type — step0 … step5 (step0 — без объединения, как у mbp.refresh); ответ {ch, status,
//! ts, tick: {ts, version, bids — «[price, size]», asks — «[price, size]»}}. Порядок уровней не оговорён — стороны
//! сортируются от лучшей цены здесь (как у кадра, depth.rs). Лимит частоты для этого запроса в документации не указан
//! (лимиты REST описаны по UID для приватных); темп подтверждений задаёт ядро (venue.quiet_confirm_max_per_s,
//! venue.quiet_confirm_min_ms; совет — docs/FIRST_RUN.md).

use serde_json::Value;

use crate::core::types::{Asset, OrderBook, PriceLevel};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::feed_health::{BookPrint, BookPrints, BookVersion};

use super::book::Books;
use super::ctx::Ctx;
use super::{depth, rest};

/// Путь стакана REST.
const PATH: &str = "/market/depth";
/// Шаг объединения цен: step0 — «no aggregation» (как у снимка mbp.refresh).
const STEP: &str = "step0";
/// Решение 751: самый полный стакан — официально «when type is set to "step0", the default value of "depth" is 150»: 150 строк приходят,
/// когда depth не послан (раздел в шапке).
pub const DEEP_LEVELS: &[u32] = &[150];

/// Отпечатки стакана пары для сторожа ядра. Принимает: окружение, стаканы в памяти, символ HTX, тикер (решение 211).
/// Возвращает: BookVersion с print (id, changed_ms, server_ms — None). Ошибки: NotConfigured (venue.depth_levels,
/// адрес REST), связь, RateLimited, коды HTX (rest.rs, reply.rs), BadResponse — вид ответа.
pub async fn book_version(
    ctx: &Ctx,
    books: &Books,
    symbol: &str,
    ticker: &str,
) -> GatewayResult<BookVersion> {
    let n = ctx.int("venue.depth_levels")?;
    let q = vec![
        ("symbol", symbol.to_string()),
        ("depth", n.to_string()),
        ("type", STEP.to_string()),
    ];
    let tick = rest::public(ctx, PATH, q).await?;
    let rest = parse(&tick, n as usize).map_err(|why| {
        ctx.tag(GatewayError::new(
            ErrorCode::BadResponse,
            None,
            format!("HTX {PATH} {symbol}: {why}"),
        ))
    })?;
    // Свой стакан — ПОСЛЕ ответа: кадр, пришедший во время запроса, ядро увидит в свежем снимке feed_health.
    let ours = books.print(ticker, n as usize);
    Ok(BookVersion {
        print: Some(BookPrints {
            levels: n as usize,
            rest,
            ours,
        }),
        ..Default::default()
    })
}

/// Разбор tick: первые n уровней каждой стороны от лучшей цены (bids по убыванию, asks по возрастанию); уровень с
/// количеством 0 не берётся — как у снимка (depth.rs levels). Принимает: tick, n. Ошибки: текст — tick не объект, нет
/// bids / asks, уровень не [цена, количество].
pub fn parse(tick: &Value, n: usize) -> Result<BookPrint, String> {
    let (bids, asks) = levels_of(tick)?;
    Ok(BookPrint::top(&bids, &asks, n))
}

/// Все уровни tick (bids по убыванию, asks по возрастанию; количество 0 — уровня нет). Ошибки: как parse.
pub fn levels_of(tick: &Value) -> Result<(Vec<PriceLevel>, Vec<PriceLevel>), String> {
    if !tick.is_object() {
        return Err("нет tick".into());
    }
    for side in ["bids", "asks"] {
        if tick.get(side).is_none() {
            return Err(format!("нет {side}"));
        }
    }
    let mut asks = depth::levels(tick, "asks")?;
    let mut bids = depth::levels(tick, "bids")?;
    asks.sort_by_key(|a| a.price);
    bids.sort_by_key(|b| std::cmp::Reverse(b.price));
    Ok((bids, asks))
}

/// Решение 238: снимок стакана пары по REST для ордера — тот же GET /market/depth (symbol, depth = venue.depth_levels,
/// type step0). Принимает: окружение, символ HTX, монету (тикер HTX). Возвращает: стакан (все уровни; время биржи —
/// tick.ts). Ошибки: как book_version.
pub async fn snapshot(ctx: &Ctx, symbol: &str, asset: &Asset) -> GatewayResult<OrderBook> {
    snapshot_depth(ctx, symbol, asset, Some(ctx.int("venue.depth_levels")?)).await
}

/// Решение 751: как snapshot; depth = None — не слать его: самый полный стакан, 150 строк. Ошибки: как snapshot, кроме
/// venue.depth_levels.
pub async fn snapshot_depth(
    ctx: &Ctx,
    symbol: &str,
    asset: &Asset,
    depth: Option<u64>,
) -> GatewayResult<OrderBook> {
    let mut q = vec![("symbol", symbol.to_string())];
    if let Some(n) = depth {
        q.push(("depth", n.to_string()));
    }
    q.push(("type", STEP.to_string()));
    let tick = rest::public(ctx, PATH, q).await?;
    let (bids, asks) = levels_of(&tick).map_err(|why| {
        ctx.tag(GatewayError::new(
            ErrorCode::BadResponse,
            None,
            format!("HTX {PATH} {symbol}: {why}"),
        ))
    })?;
    let ts = crate::gateway::rest_book::ms(tick.get("ts").and_then(Value::as_i64));
    let (venue, asset) = (ctx.venue(), asset.clone());
    Ok(crate::gateway::rest_book::book(
        venue, asset, bids, asks, ts,
    ))
}
