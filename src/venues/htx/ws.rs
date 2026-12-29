//! Файл: venues/htx/ws.rs
//! Что делает: жизненный цикл одного соединения WebSocket с рыночными данными HTX: настройки, сессия (ws_conn.rs),
//! при обрыве — все стаканы соединения недостоверны, журнал, пауза, переподключение. Нет нужной настройки — соединение
//! останавливается (без бесконечных повторов).
//! Решение 422: обрыв не снимает стакан пары, которая на быстром стакане (канал /feed, invalidate_snap).
//! Кто вызывает: market.rs (по задаче на соединение; config — проверка до запуска); fast_ws.rs (config — общие).
//! От чего зависит: ws_conn.rs, book.rs, ctx.rs, gateway/feed_reg.rs (решение 202).
//! Настройки: venue.ws_url, venue.ws_subs_per_sec, venue.ws_silence_ms, venue.ws_reconnect_pause_ms,
//! venue.depth_levels (5, 10 или 20) [htx], http.timeout_ms (время на подключение).
//!
//! Официально («Websocket Market Data», https://huobiapi.github.io/docs/spot/v1/en/): адрес «wss://api.huobi.pro/ws» или
//! «wss://api-aws.huobi.pro/ws» (настройка venue.ws_url); пинг шлёт сервер (~5 с), клиент только отвечает — своей
//! настройки пинга нет; канал снимков market.$symbol.mbp.refresh.$levels — уровни 5, 10, 20. Предела подписок на
//! соединение и темпа подписок документация не называет — venue.ws_symbols_per_conn и venue.ws_subs_per_sec задаёт
//! Тигран (вопрос; замер на живом соединении).

use std::time::Duration;

use tokio::sync::mpsc;

use crate::core::types::{Asset, Cash, Pair};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::book::Books;
use super::ctx::Ctx;
use super::ws_conn;

/// Уровни снимка стакана — market.$symbol.mbp.refresh.$levels: 5, 10, 20 официальной документации.
pub const DEPTH_LEVELS: [u64; 3] = [5, 10, 20];

/// Почему сессия закончилась.
pub enum End {
    /// Канал ядра закрыт — работа окончена.
    Done,
    /// Обрыв — переподключиться.
    Broken(String),
    /// Нужная настройка не задана — соединение останавливается.
    Config(String),
}

/// Настройки соединения.
pub struct Cfg {
    pub url: String,
    /// Уровней снимка (5, 10, 20).
    pub levels: u64,
    pub sub_gap: Duration,
    pub silence: Duration,
    pub connect_timeout: Duration,
}

/// Работает, пока жив канал out: подключается заново после каждого обрыва.
/// Принимает: окружение, имя соединения, монеты (монета, символ HTX), стаканы, канал ядра.
pub async fn run(
    ctx: Ctx,
    name: String,
    assets: Vec<(Asset, String)>,
    books: Books,
    out: mpsc::Sender<MarketEvent>,
) {
    // Решение 202: свежесть пар соединения и команды сторожа ядра (переподписать пару, переподключить соединение).
    let pairs: Vec<Pair> = assets.iter().map(|(a, _)| Pair::new(a.clone(), Cash::Base)).collect();
    let (feed, mut cmd) = books.feed.register(&name, &pairs);
    while !out.is_closed() {
        let end = match config(&ctx) {
            Ok(cfg) => {
                let w = ws_conn::Watch {
                    feed: &feed,
                    cmd: &mut cmd,
                };
                ws_conn::session(&ctx, &name, &assets, &books, &out, cfg, w).await
            }
            Err(e) => End::Config(e),
        };
        for (a, _) in &assets {
            invalidate_snap(&ctx, &books, &out, &a.ticker);
        }
        let (level, text, pause) = match (end, ctx.int("venue.ws_reconnect_pause_ms")) {
            (End::Done, _) => return,
            (End::Broken(r), Ok(p)) => (
                Level::Warn,
                format!("WebSocket {name}: {r}; переподключение"),
                Some(p),
            ),
            (End::Broken(_), Err(e)) => (
                Level::Error,
                format!("WebSocket {name} остановлен: {}", e.message),
                None,
            ),
            (End::Config(r), _) => (
                Level::Error,
                format!("WebSocket {name} остановлен: {r}"),
                None,
            ),
        };
        ctx.log(level, "venue.ws", text).await;
        match pause {
            Some(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
            None => return,
        }
    }
}

/// Объявляет стакан монеты недостоверным: убирает из памяти и сообщает ядру (без ожидания).
pub fn invalidate(ctx: &Ctx, books: &Books, out: &mpsc::Sender<MarketEvent>, ticker: &str) {
    books.drop_ticker(ticker);
    // Решение 324: не теряется при полном канале ядра (в общий набор срочным, старый кадр пары снимается).
    crate::gateway::core_out_book::invalidated(out, ctx.venue(), ticker, &Cash::Base);
}

/// Решение 422: снимков пары больше нет (обрыв соединения снимков, ошибка, плохой кадр): пара на быстром стакане
/// (book_mode.rs) — её стакан не трогается, только забыт запасной снимок; иначе — invalidate. Ошибок нет.
pub fn invalidate_snap(ctx: &Ctx, books: &Books, out: &mpsc::Sender<MarketEvent>, ticker: &str) {
    books
        .mode
        .snapshot_lost(ticker, || invalidate(ctx, books, out, ticker));
}

/// Читает настройки соединения. Ошибка — текст «не задана …» или «вне пределов документации».
pub fn config(ctx: &Ctx) -> Result<Cfg, String> {
    let m = |e: crate::gateway::errors::GatewayError| e.message;
    let per_sec = ctx.int("venue.ws_subs_per_sec").map_err(m)?;
    if per_sec == 0 {
        return Err("venue.ws_subs_per_sec = 0: нужна хотя бы одна подписка в секунду".into());
    }
    let levels = ctx.int("venue.depth_levels").map_err(m)?;
    if !DEPTH_LEVELS.contains(&levels) {
        return Err(format!(
            "venue.depth_levels = {levels}: у HTX снимки mbp.refresh только {DEPTH_LEVELS:?}"
        ));
    }
    Ok(Cfg {
        url: ctx.text("venue.ws_url").map_err(m)?,
        levels,
        sub_gap: Duration::from_secs_f64(1.0 / per_sec as f64),
        silence: Duration::from_millis(ctx.int("venue.ws_silence_ms").map_err(m)?),
        connect_timeout: ctx.http_timeout().map_err(m)?,
    })
}
