//! Файл: tests/cycle_replay.rs
//! Что проверяет: этапы 5–7 полного цикла на записанных данных (src/replay/, программа cycle_replay).
//! Записанных окон и эпизодов бота в репозитории нет — тест собирает папку данных НА СТРУКТУРЕ бота (таблицы Db::open,
//! файлы .jsonl.zst, запись эпизода core/episode_snap.rs record, запись журнала core.candidate с Calc) из реального
//! записанного кадра стакана BingX CAKE-USDT@depth20 (tests/data/bingx/ws_spot_2026-10-23.jsonl); стаканы не
//! придумываются. Вторая биржа «mexc» — тот же кадр (как tests/uncapped_recompute.rs: записанных стаканов MEXC нет).
//! Параметры модели, которых в кадре нет (ставка тейкера 0,1 %, σ, время в пути, пороги, size.*), — те же, что в
//! tests/uncapped_recompute.rs; это настройки и расчёт, не рыночные цифры.
//! 1) Прогон даёт строку «точно» (биржа ↔ биржа, стаканы эпизода) с итогом подбора.
//! 2) Детерминированность: два прогона одного входа — байт в байт одинаковый текст файла.
//! 3) --threads: 1 и 4 потока на 9 эпизодах (копии записи e1) — байт в байт одинаковый файл.
//! 4) compare: одинаковые файлы — всё совпало; изменённая строка — одно расхождение, в тексте нет сумм.
//!
//! Настройки на момент — tests/cycle_replay_settings.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay, arb::core::window_at, arb::venues::bingx::tap, storage (Db, episode_files формат).

use std::path::{Path, PathBuf};

use arb::core::episode::EpisodeInfo;
use arb::core::types::{Asset, Direction, OrderBook, Side, TapDecoded, VenueId};
use arb::core::window_at::books_before;
use arb::gateway::frozen::{BookFee, FrozenBook};
use arb::gateway::tap::{TapData, TapStream};
use arb::replay::{compare, row, run};
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use chrono::{DateTime, Duration, Utc};
use rusqlite::params;
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Разбор кадров: оба id — разбор BingX (см. шапку).
fn decode(_v: &VenueId, s: TapStream, data: &TapData) -> Result<TapDecoded, String> {
    arb::venues::bingx::tap::decode(s, data).map_err(|e| e.message)
}

fn cake() -> Asset {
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

fn dir() -> Direction {
    Direction {
        asset: cake(),
        buy_on: VenueId("bingx".into()),
        sell_on: VenueId("mexc".into()),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    }
}

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("arb_cycle_replay_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(p.join("episodes")).unwrap();
    std::fs::create_dir_all(p.join("windows")).unwrap();
    p
}

/// Записанный кадр CAKE-USDT@depth20 (текст сообщения).
fn frame() -> String {
    let text = std::fs::read_to_string("tests/data/bingx/ws_spot_2026-10-23.jsonl").unwrap();
    text.lines()
        .map(|l| {
            serde_json::from_str::<Value>(l).unwrap()["m"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .find(|m| m.contains("CAKE-USDT@depth") && m.contains("\"data\""))
        .unwrap()
}

/// Стаканы обеих бирж из записанного кадра (core/window_at.rs, как у окна).
fn books(t: DateTime<Utc>) -> (OrderBook, OrderBook) {
    let ns = t.timestamp_nanos_opt().unwrap();
    let f = frame();
    let line = |v: &str| {
        json!({"type": "f", "v": v, "s": "Book", "c": "t", "ns": ns - 1, "t": f}).to_string()
    };
    let rows = vec![line("bingx"), line("mexc")];
    let want = [VenueId("bingx".into()), VenueId("mexc".into())];
    let mut b = books_before(&rows, &want, &cake(), ns, &decode);
    let a = b.remove(&want[0]).unwrap().unwrap().book;
    let s = b.remove(&want[1]).unwrap().unwrap().book;
    (a, s)
}

/// Котировка стороны по стакану (план комиссии как у адаптера BingX: покупка — в монете, продажа — в USDT).
fn quote(b: &OrderBook, side: Side, qty: &str) -> Value {
    let (per_coin, asset) = if side == Side::Buy {
        (true, "CAKE")
    } else {
        (false, "USDT")
    };
    let fb = FrozenBook {
        venue: b.venue.clone(),
        asset: cake(),
        side,
        fee: BookFee {
            rate: "0.001".parse().unwrap(),
            per_coin,
            asset: asset.into(),
            paid_in: None,
        },
        book: b.clone(),
        taken_at: b.received_at,
    };
    serde_json::to_value(fb.price(qty.parse().unwrap())).unwrap()
}

async fn store(db: &Db) -> Store {
    let (c, _) = broadcast::channel(16);
    let (j, _) = broadcast::channel(16);
    Store::load(db.clone(), c, Journal::new(db.clone(), j))
        .await
        .unwrap()
}

/// Папка данных на структуре бота (см. шапку). Возвращает момент записи эпизода.
async fn data(dirp: &Path) -> DateTime<Utc> {
    let t0: DateTime<Utc> = "2026-10-23T12:00:00Z".parse().unwrap();
    let t = t0 + Duration::milliseconds(5);
    let (a, b) = books(t0 + Duration::milliseconds(1));
    let db = Db::open(&dirp.join("arb.sqlite")).unwrap();
    let s = store(&db).await;
    let g = |n: &'static str, v: Value| (n, Scope::Global, v);
    let mut list = vec![
        g("money.min_profit_usd", json!(0.01)),
        g("money.min_profit_pct", json!(0.01)),
        g("size.bisect_steps", json!(30)),
        g("size.grid_points", json!(20)),
        g("size.refine_steps", json!(30)),
        g("size.tolerance_pct", json!(0.1)),
        g("size.max_evals", json!(300)),
        g("profit.price_move_k", json!(1)),
    ];
    for v in ["bingx", "mexc"] {
        list.push(("venue.quote_asset", Scope::Venue(v.into()), json!("USDT")));
        list.push(("profit.liquidity_share_h", Scope::Venue(v.into()), json!(1)));
    }
    for (n, sc, v) in list {
        s.set(n, sc, Some(v), "тест").await.unwrap();
    }
    let calc = json!({
        "direction": dir(), "at": t0, "qty": "30", "arrive": "30", "sell_qty": "30", "sigma": "0.0005",
        "transit_s": "120", "costs": [], "buy_quote": quote(&a, Side::Buy, "30"),
        "sell_quote": quote(&b, Side::Sell, "30"), "size": {"budget": "100"},
    });
    let rec = json!({"type": "calc", "t": t, "qty": "30", "profit_usd": "0", "profit_pct": "0", "buy_avg": "1",
        "sell_avg": "1", "books": [a, b], "pools": [], "card": null});
    let file = zstd::encode_all(format!("{rec}\n").as_bytes(), 3).unwrap();
    std::fs::write(dirp.join("episodes/e1.jsonl.zst"), file).unwrap();
    let ep = EpisodeInfo {
        id: "e1".into(),
        direction: dir(),
        dry: true,
        started_at: t0,
        ended_at: None,
        max_profit: Default::default(),
        max_profit_unbounded: None,
        records: 1,
        close_reason: None,
        stopped: None,
    };
    let body = serde_json::to_string(&ep).unwrap();
    db.call(move |c| {
        // История настроек теста — не нужна (изменения сделаны «сейчас», позже момента записи).
        c.execute("DELETE FROM settings_history", [])?;
        c.execute("INSERT INTO episodes (id, started_at, body, updated_at) VALUES ('e1', '', ?1, '')", params![body])?;
        c.execute(
            "INSERT INTO journal (at, level, kind, venue, message, data) VALUES ('', 'info', 'core.candidate', 'bingx', '', ?1)",
            params![calc.to_string()],
        )
    })
    .await
    .unwrap();
    t
}

async fn go(dirp: &Path, n: &str) -> String {
    go_n(dirp, n, 1).await
}

async fn go_n(dirp: &Path, n: &str, threads: usize) -> String {
    let mut o = run::Opts::new(dirp.to_path_buf(), dirp.with_extension(n));
    o.threads = threads;
    row::text(run::run(&o, &decode).await.unwrap().rows)
}

#[tokio::test]
async fn exact_and_deterministic() {
    let dirp = tmp("det");
    data(&dirp).await;
    let (x, y) = (go(&dirp, "a").await, go(&dirp, "b").await);
    assert_eq!(x, y, "один вход — одинаковый файл");
    let rows = row::parse(&x).unwrap();
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!((r.dir.as_str(), r.net.as_str()), ("cex_cex", "bsc"));
    assert_eq!(r.category, row::EXACT, "{r:?}");
    assert!(r.result.is_some() || r.fail.is_some(), "{r:?}");
    let same = compare::compare(&rows, &rows);
    assert!(same.equal());
    let mut other = rows.clone();
    other[0].rec_qty = Some("31".into());
    let c = compare::compare(&rows, &other);
    assert_eq!(c.diffs.len(), 1);
    assert!(!c.text().contains("31"), "без сумм");
}

#[tokio::test]
async fn threads_same_file() {
    let dirp = tmp("thr");
    data(&dirp).await;
    let file = std::fs::read(dirp.join("episodes/e1.jsonl.zst")).unwrap();
    let db = Db::open(&dirp.join("arb.sqlite")).unwrap();
    let body: String = db
        .call(|c| c.query_row("SELECT body FROM episodes WHERE id='e1'", [], |r| r.get(0)))
        .await
        .unwrap();
    for k in 2..=9 {
        let id = format!("e{k}");
        std::fs::write(dirp.join(format!("episodes/{id}.jsonl.zst")), &file).unwrap();
        let mut ep: EpisodeInfo = serde_json::from_str(&body).unwrap();
        ep.id = id.clone();
        let b = serde_json::to_string(&ep).unwrap();
        db.call(move |c| {
            c.execute(
                "INSERT INTO episodes (id, started_at, body, updated_at) VALUES (?1, '', ?2, '')",
                params![id, b],
            )
        })
        .await
        .unwrap();
    }
    let one = go_n(&dirp, "t1", 1).await;
    let four = go_n(&dirp, "t4", 4).await;
    assert_eq!(row::parse(&one).unwrap().len(), 9);
    assert_eq!(one, four, "1 и 4 потока — одинаковый файл");
}
