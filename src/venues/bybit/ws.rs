//! Файл: venues/bybit/ws.rs
//! Что делает: жизненный цикл одного соединения WebSocket с рыночными данными Bybit:
//! чтение настроек, сессия, при обрыве — все стаканы соединения недостоверны, журнал, пауза,
//! переподключение. Нет нужной настройки — соединение останавливается (без бесконечных повторов).
//! Решение 428: то же для соединения страховки (orderbook.{venue.book_backup_levels}, без сторожа ядра); при обрыве
//! основного — сразу стакан страховки (ws_give.rs), при обрыве страховки — снимается только стакан, взятый из неё.
//! Кто вызывает: market.rs (по задаче на соединение).
//! От чего зависит: ws_conn.rs (сама сессия), ws_give.rs, book.rs, ctx.rs, gateway/feed_reg.rs (решение 202).
//! Настройки: venue.ws_url, venue.ws_subs_per_sec, venue.ws_silence_ms, venue.ws_reconnect_pause_ms,
//! venue.ws_ping_ms, venue.depth_levels, venue.book_backup_levels (страховка), http.timeout_ms (время на подключение).
//!
//! Официально (Connect https://bybit-exchange.github.io/docs/v5/ws/connect): публичный поток спота —
//! wss://stream.bybit.com/v5/public/spot (адрес — venue.ws_url); кадры — текст JSON; heartbeat {"op":"ping"} —
//! «we recommend that you send the ping heartbeat packet every 20 seconds»; «Do not frequently connect and disconnect»,
//! «Do not build over 500 connections in 5 minutes» — пауза перед переподключением venue.ws_reconnect_pause_ms.

use std::time::Duration;

use tokio::sync::mpsc;

use crate::core::types::{Asset, Cash, Pair};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::backup::Main;
use super::book::Books;
use super::ctx::{Ctx, ID};
use super::ws_conn;
use super::ws_give::{self, Shared};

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
    /// Глубина канала orderbook.{levels} этого соединения (у страховки — venue.book_backup_levels).
    pub levels: u64,
    /// Сколько верхних уровней отдавать ядру — venue.depth_levels (у основного равно levels).
    pub depth: usize,
    pub sub_gap: Duration,
    pub silence: Duration,
    /// Как часто слать {"op":"ping"} (venue.ws_ping_ms [bybit]).
    pub ping: Duration,
    pub connect_timeout: Duration,
    /// Решение по уроку 12: второй разрыв стакана той же пары раньше этого (venue.ws_reconnect_pause_ms) после
    /// пересподписки — не новая пересподписка, а переподключение соединения с паузой (без бесконечного круга).
    pub resync_gap: Duration,
}

/// Работает, пока жив канал out: подключается заново после каждого обрыва.
/// Принимает: окружение, имя соединения, монеты (монета, символ Bybit), стаканы, канал ядра, страховку подписки,
/// страховка ли это соединение (решение 428).
pub async fn run(
    ctx: Ctx,
    name: String,
    assets: Vec<(Asset, String)>,
    books: Books,
    out: mpsc::Sender<MarketEvent>,
    ins: Shared,
    backup: bool,
) {
    // Решение 202: свежесть пар соединения и команды сторожа ядра (переподписать пару, переподключить соединение).
    // Соединение страховки сторожу ядра не показывается: его пары — те же, что у основного.
    let pairs: Vec<Pair> = assets.iter().map(|(a, _)| Pair::new(a.clone(), Cash::Base)).collect();
    let (feed, mut cmd) = if backup {
        (None, None)
    } else {
        let (f, c) = books.feed.register(&name, &pairs);
        (Some(f), Some(c))
    };
    while !out.is_closed() {
        let cfg = config(&ctx).and_then(|c| {
            if backup {
                ws_give::backup_cfg(&ctx, &ins, c)
            } else {
                Ok(c)
            }
        });
        let end = match (cfg, &feed, &mut cmd) {
            (Ok(cfg), Some(feed), Some(cmd)) => {
                let w = ws_conn::Watch { feed, cmd };
                ws_conn::session(&ctx, &name, &assets, &books, &out, cfg, &ins, Some(w)).await
            }
            (Ok(cfg), ..) => {
                ws_conn::session(&ctx, &name, &assets, &books, &out, cfg, &ins, None).await
            }
            (Err(e), ..) => End::Config(e),
        };
        if matches!(end, End::Done) {
            return;
        }
        let why = match &end {
            End::Broken(r) | End::Config(r) => r.clone(),
            End::Done => String::new(),
        };
        for (a, _) in &assets {
            if backup {
                ws_give::backup_lost(&ctx, &books, &out, &ins, &a.ticker, &why);
            } else {
                ws_give::main_lost(&ctx, &books, &out, &ins, &a.ticker, Main::Off, &why);
            }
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
    let levels = ctx.int("venue.depth_levels").map_err(|e| e.message)?;
    Ok(Cfg {
        url: ctx.text("venue.ws_url").map_err(|e| e.message)?,
        levels,
        depth: levels as usize,
        // Не меньше 1 мс между подписками: при очень большом значении настройки интервал не обнуляется.
        sub_gap: std::time::Duration::from_secs_f64(1.0 / per_sec.max(1) as f64)
            .max(Duration::from_millis(1)),
        silence: Duration::from_millis(ctx.int("venue.ws_silence_ms").map_err(|e| e.message)?),
        ping: Duration::from_millis(ctx.int("venue.ws_ping_ms").map_err(|e| e.message)?),
        connect_timeout: ctx.http_timeout().map_err(|e| e.message)?,
        resync_gap: Duration::from_millis(
            ctx.int("venue.ws_reconnect_pause_ms")
                .map_err(|e| e.message)?,
        ),
    })
}
