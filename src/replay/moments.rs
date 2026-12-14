//! Файл: replay/moments.rs
//! Что делает: этап 5 «лента и момент» — моменты решения из записанных эпизодов (решение 74). Каждая запись эпизода
//! `type:"calc"` (core/episode_snap.rs record) — момент: t записи (время снимка рынка, не часы прогона), направление
//! эпизода, стаканы бирж (верхние episode.book_levels уровней обеих сторон, как бот видел в момент), верхнее состояние
//! пулов маршрута с блоком (для текста «чего нет»), записанный итог (qty, прибыль, средние цены). Моменты окон (точки
//! DEX и стаканы окна) — feed_window.rs.
//! Кто вызывает: replay/run.rs, feed_window.rs (типы).
//! От чего зависит: storage/episode_files.rs (чтение .jsonl.zst), core/episode.rs (EpisodeInfo), core/types.
//! Настройки: нет.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::Value;

use crate::core::episode::EpisodeInfo;
use crate::core::types::{Direction, OrderBook};

/// Записанный итог момента (то, что бот посчитал тогда) — для сверки, не вход.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub qty: Decimal,
    pub profit_usd: Decimal,
    pub buy_avg: Decimal,
    pub sell_avg: Decimal,
}

/// Вход момента.
pub enum Feed {
    /// Запись эпизода: стаканы (10 уровней) и пулы маршрута.
    Ep {
        books: Vec<OrderBook>,
        pools: Vec<Value>,
        rec: Recorded,
    },
    /// Точка DEX окна: цена DEX на её объём, площадка DEX, стаканы бирж окна на момент (или причина, почему нет).
    /// Стакан — Arc: точки с одним и тем же состоянием стакана делят одну копию (win_walk.rs at_shared, 14.12.2026).
    Point {
        price: Decimal,
        dex: String,
        books: BTreeMap<String, Result<Arc<OrderBook>, String>>,
    },
    /// Входа нет целиком (файл не читается и т. п.).
    Missing(String),
}

/// Момент решения.
pub struct Moment {
    /// Устойчивый id строки: «ep:<id>:<номер>» или «win:<id>:<номер>».
    pub id: String,
    pub t: DateTime<Utc>,
    pub dir: Direction,
    pub feed: Feed,
}

/// Строка записи эпизода (поля core/episode_snap.rs record, которые нужны).
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    t: DateTime<Utc>,
    #[serde(default)]
    books: Vec<OrderBook>,
    #[serde(default)]
    pools: Vec<Value>,
    qty: Option<Decimal>,
    profit_usd: Option<Decimal>,
    buy_avg: Option<Decimal>,
    sell_avg: Option<Decimal>,
}

/// Что делает: моменты одного эпизода. Принимает: папку episodes, сводку эпизода. Возвращает: моменты по порядку
/// записей; файл не читается — один момент Missing с причиной. Ошибок нет.
pub fn of_episode(dir: &Path, e: &EpisodeInfo) -> Vec<Moment> {
    let path = dir.join(format!("{}.jsonl.zst", e.id));
    let rows = match crate::storage::episode_files::read(&path, usize::MAX) {
        Ok((rows, _)) => rows,
        Err(err) => {
            return vec![Moment {
                id: format!("ep:{}:file", e.id),
                t: e.started_at,
                dir: e.direction.clone(),
                feed: Feed::Missing(format!("файл эпизода {}: {err}", path.display())),
            }];
        }
    };
    let mut out = vec![];
    for (i, r) in rows.iter().enumerate() {
        let id = format!("ep:{}:{i:06}", e.id);
        let line = match serde_json::from_str::<Line>(r) {
            Ok(l) if l.kind == "calc" => l,
            Ok(_) => continue,
            Err(err) => {
                out.push(Moment {
                    id,
                    t: e.started_at,
                    dir: e.direction.clone(),
                    feed: Feed::Missing(format!("строка эпизода не читается: {err}")),
                });
                continue;
            }
        };
        let rec = match (line.qty, line.profit_usd, line.buy_avg, line.sell_avg) {
            (Some(qty), Some(profit_usd), Some(buy_avg), Some(sell_avg)) => Some(Recorded {
                qty,
                profit_usd,
                buy_avg,
                sell_avg,
            }),
            _ => None,
        };
        let feed = match rec {
            Some(rec) => Feed::Ep {
                books: line.books,
                pools: line.pools,
                rec,
            },
            None => Feed::Missing("в записи эпизода нет итога (qty, прибыль, средние цены)".into()),
        };
        out.push(Moment {
            id,
            t: line.t,
            dir: e.direction.clone(),
            feed,
        });
    }
    out
}
