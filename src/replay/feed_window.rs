//! Файл: replay/feed_window.rs
//! Что делает: этап 5 «лента и момент» по записанным окнам (решение 125). Момент — каждая точка DEX окна
//! (`{"type":"dex","point":…}`, core/window_dex.rs DexPoint): время точки (Quote::at, не часы прогона), направление
//! точки, цена DEX на её объём; сторона биржи — полный стакан окна строго до момента (core/window_at.rs books_before:
//! кадры бирж разбирает адаптер своей площадки — функция decode, как Venue::decode_tap).
//! Кто вызывает: replay/run.rs.
//! От чего зависит: storage/episode_files.rs (чтение .jsonl.zst окна), core/window_at.rs, core/window_dex.rs,
//! core/window.rs (WindowInfo), replay/moments.rs (Moment, Feed).
//! Настройки: нет.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::core::types::{Direction, Side, VenueId};
use crate::core::window::WindowInfo;
use crate::core::window_at::{Decode, books_before};
use crate::core::window_dex::DexPoint;

use super::moments::{Feed, Moment};

/// Что делает: моменты одного окна (точки DEX). Принимает: папку windows, сводку окна, разбор кадров.
/// Возвращает: моменты по порядку строк; файл не читается — один момент Missing. Ошибок нет.
pub fn of_window(dir: &Path, w: &WindowInfo, decode: Decode<'_>) -> Vec<Moment> {
    let path = dir.join(format!("{}.jsonl.zst", w.id));
    let rows = match crate::storage::episode_files::read(&path, usize::MAX) {
        Ok((rows, _)) => rows,
        Err(err) => {
            if w.dex_points == 0 {
                return vec![];
            }
            let dir = w.directions.first().cloned().unwrap_or(Direction {
                asset: w.asset.clone(),
                buy_on: VenueId(String::new()),
                sell_on: VenueId(String::new()),
            });
            return vec![Moment {
                id: format!("win:{}:file", w.id),
                t: w.started_at,
                dir,
                feed: Feed::Missing(format!("файл окна {}: {err}", path.display())),
            }];
        }
    };
    let mut out = vec![];
    for (i, r) in rows.iter().enumerate() {
        let Ok(v) = serde_json::from_str::<Value>(r) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) != Some("dex") {
            continue;
        }
        let id = format!("win:{}:{i:08}", w.id);
        let p: DexPoint = match v.get("point").cloned().map(serde_json::from_value) {
            Some(Ok(p)) => p,
            _ => continue,
        };
        let dir = Direction {
            asset: w.asset.clone(),
            buy_on: p.buy_on.clone(),
            sell_on: p.sell_on.clone(),
        };
        // Сторона биржи — противоположная стороне DEX точки (Sell — продаём на DEX, покупаем на бирже).
        let cex = match p.side {
            Side::Sell => p.buy_on.clone(),
            Side::Buy => p.sell_on.clone(),
        };
        let feed = match p.at.timestamp_nanos_opt() {
            None => Feed::Missing("время точки вне диапазона".into()),
            Some(ns) => {
                let got = books_before(&rows, std::slice::from_ref(&cex), &w.asset, ns, decode);
                let books: BTreeMap<String, Result<_, String>> = got
                    .into_iter()
                    .map(|(v, b)| (v.0, b.map(|b| b.book)))
                    .collect();
                Feed::Point {
                    price: p.price,
                    dex: p.venue.0.clone(),
                    books,
                }
            }
        };
        out.push(Moment {
            id,
            t: p.at,
            dir,
            feed,
        });
    }
    out
}
