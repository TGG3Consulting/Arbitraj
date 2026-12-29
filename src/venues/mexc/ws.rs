//! Файл: venues/mexc/ws.rs
//! Что делает: жизненный цикл одного соединения WebSocket с рыночными данными MEXC:
//! чтение настроек, сессия, при обрыве — все стаканы соединения недостоверны, журнал, пауза,
//! переподключение. Нет нужной настройки — соединение останавливается (без бесконечных повторов).
//! Кто вызывает: market.rs (по задаче на соединение).
//! От чего зависит: ws_conn.rs (сама сессия), book.rs, ctx.rs, gateway/feed_reg.rs (решение 202).
//! Настройки: venue.ws_url, venue.ws_subs_per_sec, venue.ws_silence_ms, venue.ws_reconnect_pause_ms,
//! venue.ws_ping_ms, venue.depth_levels, http.timeout_ms (время на подключение); решение 420 — venue.fast_book_interval
//! (быстрый стакан: интервал канала изменений; не задана — только снимки, как раньше).
//!
//! Официально (https://www.mexc.com/api-docs/spot-v3/websocket-market-streams/): адрес wss://wbs-api.mexc.com/ws;
//! данные — protobuf; не больше 30 подписок на соединение, сервер — до 100 запросов/с; без подписки соединение
//! закрывается через 30 с, без данных — через минуту; соединение живёт не больше 24 часов. Клиент шлёт
//! {"method":"PING"} — ответ {"id":0,"code":0,"msg":"PONG"}.

use std::time::Duration;

use tokio::sync::mpsc;

use crate::core::types::{Asset, Cash, Pair};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::book::Books;
use super::ctx::{Ctx, ID};
use super::ws_conn;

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
    pub levels: u64,
    pub sub_gap: Duration,
    pub silence: Duration,
    /// Как часто слать {"method":"PING"} (venue.ws_ping_ms [mexc]).
    pub ping: Duration,
    pub connect_timeout: Duration,
    /// Решение 420: интервал канала изменений быстрого стакана (10ms / 100ms); None — только снимки.
    pub fast: Option<String>,
}

/// Работает, пока жив канал out: подключается заново после каждого обрыва.
/// Принимает: окружение, имя соединения, монеты (монета, символ MEXC), стаканы, канал ядра.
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
        if matches!(end, End::Done) {
            return;
        }
        for (a, _) in &assets {
            invalidate(&ctx, &books, &out, &a.ticker);
        }
        let (level, text, pause) = match (end, ctx.int("venue.ws_reconnect_pause_ms")) {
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
            (End::Done, _) => return,
        };
        let _ = ctx
            .journal
            .write(level, "venue.ws", Some(ID), text, None)
            .await;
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

/// Читает настройки соединения (и соединений окна, feed.rs). Ошибка — текст «не задана …».
pub fn config(ctx: &Ctx) -> Result<Cfg, String> {
    let per_sec = ctx.int("venue.ws_subs_per_sec").map_err(|e| e.message)?;
    Ok(Cfg {
        url: ctx.text("venue.ws_url").map_err(|e| e.message)?,
        levels: ctx.int("venue.depth_levels").map_err(|e| e.message)?,
        // Не меньше 1 мс между подписками: при очень большом значении настройки интервал не обнуляется.
        sub_gap: std::time::Duration::from_secs_f64(1.0 / per_sec.max(1) as f64)
            .max(Duration::from_millis(1)),
        silence: Duration::from_millis(ctx.int("venue.ws_silence_ms").map_err(|e| e.message)?),
        ping: Duration::from_millis(ctx.int("venue.ws_ping_ms").map_err(|e| e.message)?),
        connect_timeout: ctx.http_timeout().map_err(|e| e.message)?,
        fast: ctx.text("venue.fast_book_interval").ok(),
    })
}
