//! Файл: tests/replay_book_walk.rs
//! Что проверяет: инкрементальный стакан окна (src/replay/book_walk.rs) и моменты окна (src/replay/feed_window.rs)
//! дают РОВНО то же, что core/window_at.rs books_before на каждую точку (байт в байт по Debug-тексту стакана/причины).
//! Окно собрано на структуре бота (строки window_tap::line, точки DexPoint) из реально записанных кадров BingX
//! (tests/data/bingx/ws_spot_2026-10-23.jsonl: CAKE-USDT@depth20, TWT-USDT@depth5 и ответ подписки — у адаптера это
//! TapView::Other, сбрасывающий снимок). Вторая биржа «mexc» — те же кадры (записанных стаканов MEXC нет), у неё время
//! кадров в файле НЕ монотонно — проверяется запасной путь через books_before. Поток Snapshot у BingX — ошибка разбора
//! (счётчик «не разобрано»), Trades — пропускается.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay::{book_walk, feed_window, moments}, arb::core::window_at, arb::venues::bingx::tap.

use arb::core::types::{Asset, Direction, TapDecoded, VenueId};
use arb::core::window_at::books_before;
use arb::core::window_info::WindowInfo;
use arb::gateway::tap::{TapData, TapStream};
use arb::replay::book_walk::Walk;
use arb::replay::feed_window::of_window;
use arb::replay::moments::Feed;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

/// Разбор кадров: оба id — разбор BingX (см. шапку).
fn decode(_v: &VenueId, s: TapStream, data: &TapData) -> Result<TapDecoded, String> {
    arb::venues::bingx::tap::decode(s, data).map_err(|e| e.message)
}

fn cake() -> Asset {
    Asset {
        chain: None,
        ticker: "CAKE".into(),
        contract: None,
    }
}

/// Записанные сообщения BingX: два стакана и ответ подписки.
fn msgs() -> (String, String, String) {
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
    (
        find(&|m| m.contains("CAKE-USDT@depth") && m.contains("\"data\"")),
        find(&|m| m.contains("TWT-USDT@depth") && m.contains("\"data\"")),
        find(&|m| m.contains("\"code\":0") && m.contains("SUCCESS")),
    )
}

/// Строки окна: кадры (биржа, поток, нс, текст) и точки DEX (нс, сторона).
fn rows(t0: i64) -> Vec<String> {
    let (cake, twt, ack) = msgs();
    let f = |v: &str, s: &str, ns: i64, t: &str| {
        json!({"type": "f", "v": v, "s": s, "c": "t", "ns": t0 + ns, "t": t}).to_string()
    };
    let p = |ns: i64, side: &str| {
        let at = DateTime::<Utc>::from_timestamp_nanos(t0 + ns);
        json!({"type": "dex", "point": {"at": at, "buy_on": if side == "Sell" {"bingx"} else {"pancake"},
            "sell_on": if side == "Sell" {"pancake"} else {"mexc"}, "venue": "pancake", "side": side,
            "price": "1", "qty": "1", "block": null, "pools": []}})
        .to_string()
    };
    vec![
        p(5, "Sell"),
        f("bingx", "Book", 10, &cake),
        f("mexc", "Book", 40, &twt),
        f("bingx", "Trades", 15, "{}"),
        p(15, "Sell"),
        p(45, "Buy"),
        "не JSON".into(),
        f("bingx", "Snapshot", 20, &cake),
        f("mexc", "Book", 20, &cake),
        f("bingx", "Book", 30, &ack),
        p(35, "Sell"),
        p(25, "Buy"),
        f("bingx", "Book", 30, &twt),
        f("bingx", "Book", 50, &cake),
        p(30, "Sell"),
        p(31, "Sell"),
        p(60, "Buy"),
        p(60, "Sell"),
        f("mexc", "Book", 70, &ack),
        p(80, "Buy"),
        p(10, "Sell"),
    ]
}

/// Эталон: books_before по одной бирже, Debug-текст.
fn want(rows: &[String], v: &VenueId, ns: i64) -> String {
    let mut b = books_before(rows, std::slice::from_ref(v), &cake(), ns, &decode);
    format!("{:?}", b.remove(v).unwrap())
}

#[test]
fn walk_equals_books_before() {
    let t0 = 1_792_770_724_000_000_000;
    let rows = rows(t0);
    let mut moments: Vec<i64> = (0..=90).map(|d| t0 + d).collect();
    // Вперёд, затем назад (сброс), затем снова вперёд.
    let back: Vec<i64> = moments.iter().rev().copied().collect();
    moments.extend(back);
    moments.extend((0..=90).map(|d| t0 + d));
    for v in ["bingx", "mexc", "gate"] {
        let v = VenueId(v.into());
        let mut w = Walk::new(&rows, &cake(), &decode);
        for &ns in &moments {
            let got = format!("{:?}", w.at(&v, ns));
            assert_eq!(got, want(&rows, &v, ns), "{} на {}", v.0, ns - t0);
        }
    }
}

#[test]
fn window_moments_equal_books_before() {
    let t0 = 1_792_770_724_000_000_000;
    let rows = rows(t0);
    let dir = std::env::temp_dir().join(format!("arb_book_walk_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let body = rows.join("\n") + "\n";
    std::fs::write(
        dir.join("w1.jsonl.zst"),
        zstd::encode_all(body.as_bytes(), 3).unwrap(),
    )
    .unwrap();
    let d = Direction {
        asset: cake(),
        buy_on: VenueId("bingx".into()),
        sell_on: VenueId("pancake".into()),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let w = WindowInfo {
        id: "w1".into(),
        asset: cake(),
        dry: true,
        directions: vec![d],
        venues: vec![],
        started_at: DateTime::<Utc>::from_timestamp_nanos(t0),
        ended_at: None,
        max_profit: Default::default(),
        max_profit_unbounded: None,
        deals: vec![],
        outcome: None,
        frames: 0,
        lost: 0,
        bytes: 0,
        dex_points: 11,
        maxwins: vec![],
        rejects: vec![],
        busy: vec![],
        queue_traces: vec![],
        stopped: None,
        close_reason: None,
    };
    let ms = of_window(&dir, &w, &decode);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(ms.len(), 11, "все точки окна — моменты");
    let ids: Vec<&str> = ms.iter().map(|m| m.id.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "моменты — по порядку строк");
    for m in &ms {
        let Feed::Point { books, .. } = &m.feed else {
            panic!("{}: не точка", m.id);
        };
        assert_eq!(books.len(), 1);
        let (v, got) = books.iter().next().unwrap();
        let cex = if m.dir.sell_on.0 == "pancake" {
            &m.dir.buy_on
        } else {
            &m.dir.sell_on
        };
        assert_eq!(v, &cex.0);
        let ns = m.t.timestamp_nanos_opt().unwrap();
        let mut b = books_before(&rows, std::slice::from_ref(cex), &cake(), ns, &decode);
        let exp = b.remove(cex).unwrap().map(|b| b.book);
        assert_eq!(format!("{got:?}"), format!("{exp:?}"), "{}", m.id);
    }
}
