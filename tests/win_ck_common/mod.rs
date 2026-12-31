//! Файл: tests/win_ck_common/mod.rs
//! Что делает: общее для tests/replay_win_ck.rs и tests/replay_win_unsorted.rs — разбор кадра из текста (TapView),
//! строки окна с потоком изменений стакана (версии, разрывы, ждущие, снимки, не-стакан; время кадров — по порядку
//! или иногда назад), запись окна, текст момента, сводка окна.
//! Кто вызывает: тесты выше.
//! От чего зависит: tests/replay_scale_common, arb::core, arb::replay::moments.
#![allow(dead_code)]

use arb::core::types::{Direction, PriceLevel, TapDecoded, TapView, VenueId};
use arb::gateway::tap::{TapData, TapStream};
use arb::replay::moments::{Feed, Moment};
use rust_decimal::Decimal;

use super::replay_scale_common as c;

pub fn decode(_v: &VenueId, _s: TapStream, d: &TapData) -> Result<TapDecoded, String> {
    let TapData::Text(t) = d else {
        return Err("двоичный".into());
    };
    let view: TapView = serde_json::from_str(t).map_err(|e| e.to_string())?;
    Ok(TapDecoded {
        view,
        exchange_ms: None,
    })
}

pub fn lv(p: u64, q: u64) -> PriceLevel {
    PriceLevel {
        price: Decimal::from(p),
        qty: Decimal::from(q),
    }
}

/// Строки окна: кадры и точки; inv — время кадров иногда назад. Детерминированно (LCG).
pub fn lines(t0: i64, n: usize, inv: bool) -> Vec<String> {
    let mut x: u64 = 7;
    let mut r = |m: u64| {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (x >> 33) % m
    };
    let mut out = vec![];
    let mut ver = 0i64;
    for i in 0..n as i64 {
        let ns = t0 + i * 1000 - if inv && r(9) == 0 { 2500 } else { 0 };
        let k = r(20);
        let lvls = |r: &mut dyn FnMut(u64) -> u64| {
            (0..3).map(|_| lv(90 + r(20), r(3))).collect::<Vec<_>>()
        };
        let (s, view) = match k {
            0 => (
                "Diff",
                TapView::Diff {
                    bids: lvls(&mut r),
                    asks: lvls(&mut r),
                    full: true,
                    from: None,
                    to: Some(ver),
                },
            ),
            1 => (
                "Book",
                TapView::Book {
                    bids: vec![lv(95, 1)],
                    asks: vec![lv(105, 1)],
                },
            ),
            2 => ("Book", TapView::Other("ответ подписки".into())),
            3 => (
                "Diff",
                TapView::Diff {
                    bids: lvls(&mut r),
                    asks: vec![],
                    full: false,
                    from: Some(ver + 5),
                    to: Some(ver + 6),
                },
            ),
            4 => (
                "Diff",
                TapView::Diff {
                    bids: lvls(&mut r),
                    asks: vec![],
                    full: false,
                    from: Some(ver - 3),
                    to: Some(ver - 2),
                },
            ),
            _ => {
                ver += 1;
                (
                    "Diff",
                    TapView::Diff {
                        bids: lvls(&mut r),
                        asks: lvls(&mut r),
                        full: false,
                        from: Some(ver),
                        to: Some(ver),
                    },
                )
            }
        };
        out.push(c::frame(
            "bingx",
            s,
            ns,
            &serde_json::to_string(&view).unwrap(),
        ));
        if i % 3 == 0 {
            out.push(c::point(
                t0 + i * 1000 + 500,
                "Sell",
                Decimal::from(100 + i),
            ));
        }
    }
    out
}

pub fn put(dir: &std::path::Path, id: &str, l: &[String]) {
    let body = l.join("\n") + "\n";
    std::fs::write(
        dir.join(format!("{id}.jsonl.zst")),
        zstd::encode_all(body.as_bytes(), 3).unwrap(),
    )
    .unwrap();
}

pub fn text(m: &Moment) -> String {
    match &m.feed {
        Feed::Point { books, price, dex } => format!("{} {} {price} {dex} {books:?}", m.id, m.t),
        Feed::Missing(w) => format!("{} нет: {w}", m.id),
        Feed::Ep { .. } => "эпизод".into(),
    }
}

pub fn info(id: &str, pts: usize) -> arb::core::window::WindowInfo {
    let d = Direction {
        asset: c::cake(),
        buy_on: VenueId("bingx".into()),
        sell_on: VenueId("bsc_dex".into()),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let t0 = chrono::DateTime::<chrono::Utc>::from_timestamp_nanos(1_792_770_724_000_000_000);
    c::wins::info(id, c::cake(), d, t0, pts)
}
