//! Файл: tests/replay_scale_common/mod.rs
//! Что делает: папка данных прогона cycle_replay на СТРУКТУРЕ бота для тестов масштаба (tests/replay_scale.rs):
//! эпизоды (как tests/cycle_replay.rs — стаканы из записанного кадра BingX CAKE-USDT@depth20), записанные расчёты
//! направлений bingx → mexc (биржа ↔ биржа) и bingx → bsc_dex (сторона DEX с маршрутом — «приблизительно»), окна:
//! лёгкое с не монотонным временем кадров mexc (старый путь feed_window.rs), тяжёлое (много кадров BingX —
//! CAKE-USDT@depth20, TWT-USDT@depth5 и ответ подписки из tests/data/bingx/ws_spot_2026-10-23.jsonl — и точек DEX;
//! часть точек записана не по порядку времени), окно без файла. Цена DEX точки — лучшая цена покупателя записанного
//! кадра CAKE. Параметры модели (ставка 0,1 %, σ, пороги, size.*) — как tests/cycle_replay.rs.
//! Кто вызывает: tests/replay_scale.rs.
//! От чего зависит: arb (storage, settings, core, venues::bingx::tap).

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use arb::core::episode::EpisodeInfo;
use arb::core::types::{Asset, Direction, Side, TapDecoded, VenueId};
use arb::gateway::tap::{TapData, TapStream};
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use chrono::{DateTime, Utc};
use rusqlite::params;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Разбор кадров: все id — разбор BingX.
pub fn decode(_v: &VenueId, s: TapStream, data: &TapData) -> Result<TapDecoded, String> {
    arb::venues::bingx::tap::decode(s, data).map_err(|e| e.message)
}

pub fn cake() -> Asset {
    Asset {
        chain: None,
        ticker: "CAKE".into(),
        contract: Some(
            "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"
                .parse()
                .unwrap(),
        ),
    }
}

fn dir(b: &str, s: &str) -> Direction {
    Direction {
        asset: cake(),
        buy_on: VenueId(b.into()),
        sell_on: VenueId(s.into()),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    }
}

/// Папка теста (новая): episodes/, windows/.
pub fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("arb_replay_scale_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(p.join("episodes")).unwrap();
    std::fs::create_dir_all(p.join("windows")).unwrap();
    p
}

/// Записанные сообщения BingX: стакан CAKE, стакан TWT, ответ подписки.
pub fn msgs() -> [String; 3] {
    let text = std::fs::read_to_string("tests/data/bingx/ws_spot_2026-10-23.jsonl").unwrap();
    let all: Vec<String> = text
        .lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["m"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    let find = |p: &dyn Fn(&String) -> bool| all.iter().find(|m| p(m)).unwrap().clone();
    [
        find(&|m| m.contains("CAKE-USDT@depth") && m.contains("\"data\"")),
        find(&|m| m.contains("TWT-USDT@depth") && m.contains("\"data\"")),
        find(&|m| m.contains("\"code\":0") && m.contains("SUCCESS")),
    ]
}

/// Строка кадра окна.
pub fn frame(v: &str, s: &str, ns: i64, t: &str) -> String {
    json!({"type": "f", "v": v, "s": s, "c": "t", "ns": ns, "t": t}).to_string()
}

/// Строка точки DEX: Sell — bingx → bsc_dex, Buy — bsc_dex → bingx.
pub fn point(ns: i64, side: &str, price: Decimal) -> String {
    let at = DateTime::<Utc>::from_timestamp_nanos(ns);
    let (b, s) = if side == "Sell" {
        ("bingx", "bsc_dex")
    } else {
        ("bsc_dex", "bingx")
    };
    json!({"type": "dex", "point": {"at": at, "buy_on": b, "sell_on": s, "venue": "bsc_dex", "side": side,
        "price": price, "qty": "1", "block": null, "pools": []}})
    .to_string()
}

/// Что делает: папка данных (см. шапку). Принимает: папку, эпизодов, точек тяжёлого окна. Возвращает: t0 (нс).
pub async fn build(p: &Path, eps: usize, heavy: usize) -> i64 {
    let t0: DateTime<Utc> = "2026-10-23T12:00:00Z".parse().unwrap();
    let ns0 = t0.timestamp_nanos_opt().unwrap();
    let (a, b) = (
        calc::book(ns0 + 1_000_000, "bingx"),
        calc::book(ns0 + 1_000_000, "mexc"),
    );
    let db = Db::open(&p.join("arb.sqlite")).unwrap();
    let (c, _) = broadcast::channel(16);
    let (j, _) = broadcast::channel(16);
    let s = Store::load(db.clone(), c, Journal::new(db.clone(), j))
        .await
        .unwrap();
    let list = calc::settings();
    for (n, sc, v) in list {
        s.set(n, sc, Some(v), "тест").await.unwrap();
    }
    let mk = |d: Direction, bq: Value, sq: Value| {
        json!({"direction": d, "at": t0, "qty": "30", "arrive": "30", "sell_qty": "30", "sigma": "0.0005",
            "transit_s": "120", "costs": [], "buy_quote": bq, "sell_quote": sq, "size": {"budget": "100"}})
    };
    let mut dexq = calc::quote(&b, Side::Sell, "bsc_dex");
    dexq["route"] = calc::route();
    let calcs = vec![
        mk(
            dir("bingx", "mexc"),
            calc::quote(&a, Side::Buy, "bingx"),
            calc::quote(&b, Side::Sell, "mexc"),
        ),
        mk(
            dir("bingx", "bsc_dex"),
            calc::quote(&a, Side::Buy, "bingx"),
            dexq,
        ),
    ];
    let price = a.bids[0].price;
    let rec = json!({"type": "calc", "t": t0 + chrono::Duration::milliseconds(5), "qty": "30", "profit_usd": "0",
        "profit_pct": "0", "buy_avg": "1", "sell_avg": "1", "books": [a, b], "pools": [], "card": null});
    let file = zstd::encode_all(format!("{rec}\n").as_bytes(), 3).unwrap();
    let mut rows: Vec<(String, String, String)> = vec![];
    for k in 1..=eps {
        std::fs::write(p.join(format!("episodes/e{k}.jsonl.zst")), &file).unwrap();
        let ep = EpisodeInfo {
            id: format!("e{k}"),
            direction: dir("bingx", "mexc"),
            dry: true,
            started_at: t0,
            ended_at: None,
            max_profit: Default::default(),
            max_profit_unbounded: None,
            records: 1,
            close_reason: None,
            stopped: None,
        };
        rows.push((
            "episodes".into(),
            ep.id.clone(),
            serde_json::to_string(&ep).unwrap(),
        ));
    }
    for (id, lines, pts) in wins::all(ns0, heavy, price) {
        if !lines.is_empty() {
            let body = lines.join("\n") + "\n";
            std::fs::write(
                p.join(format!("windows/{id}.jsonl.zst")),
                zstd::encode_all(body.as_bytes(), 3).unwrap(),
            )
            .unwrap();
        }
        let w = wins::info(&id, cake(), dir("bingx", "bsc_dex"), t0, pts);
        rows.push(("windows".into(), id, serde_json::to_string(&w).unwrap()));
    }
    db.call(move |c| {
        c.execute("DELETE FROM settings_history", [])?;
        for (t, id, body) in &rows {
            let sql = if t == "episodes" {
                "INSERT INTO episodes (id, started_at, body, updated_at) VALUES (?1, '', ?2, '')"
            } else {
                "INSERT INTO windows (id, started_at, ticker, deal, outcome, body, updated_at) \
                 VALUES (?1, '', 'CAKE', 0, NULL, ?2, '')"
            };
            c.execute(sql, params![id, body])?;
        }
        for cl in &calcs {
            c.execute(
                "INSERT INTO journal (at, level, kind, venue, message, data) VALUES ('', 'info', 'core.candidate', 'bingx', '', ?1)",
                params![cl.to_string()],
            )?;
        }
        Ok(())
    })
    .await
    .unwrap();
    ns0
}

pub mod calc;
pub mod refrun;
pub mod wins;
