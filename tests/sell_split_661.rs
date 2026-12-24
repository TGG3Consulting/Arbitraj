//! Файл: tests/sell_split_661.rs
//! Что делает: решение 661 — отрез хвоста и предел части чистыми функциями на записанных стаканах BingX DEOD
//! (tests/data/deod_2026-12-23): №67 и №75, три примера «отрезать не надо», пределы пары 1 308 и 500, все 210 кадров.
//! Предел №528 (relay_part): живёт до исполнения, не больше доли, в продолжение продажи не переходит.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell_split, relay_part), tests/deod_661_common.
mod deod_661_common;

use arb::core::relay_part::{Cap, capped, outside, qty, scoped, split};
use arb::core::sell_split::{fit, walk};
use arb::gateway::frozen;
use deod_661_common::*;
use rust_decimal::Decimal;

const K: &str = "0.999";

/// Граница в цене стакана: E × h / k.
fn border(e: &str, h: &str) -> Decimal {
    d(e) * d(h) / d(K)
}

/// №67 и №75: годный верх кончается уровнем 0,0122, первый невошедший — мусорная заявка 0,000126.
#[test]
fn deod_top_is_cut_above_the_junk_level() {
    for h in ["0.7704", "0.8"] {
        let b = border("0.0084465", h);
        let top = (Some(d("0.0122")), Some(d("0.000126")));
        assert_eq!(walk(&frame(N67), d(Q), b), (d("82216.39"), top.0, top.1));
        assert_eq!(walk(&frame(N75), d(Q), b), (d("50031.85"), top.0, top.1));
    }
    // Обычная продажа: 80 000 на №67 кончаются до мусора — невошедших нет.
    let all = walk(&frame(N67), d("80000"), border("0.0084465", "0.8"));
    assert_eq!(all, (d("80000"), Some(d("0.0122")), None));
}

/// Б5: цена входа 0,0125, последний нужный уровень 0,0122 — нормальная заявка, отреза нет ни при σ, ни без неё; граница
/// ровно по цене входа (запас 1) отрезала бы её себе в убыток.
#[test]
fn three_frames_near_cost_are_not_cut() {
    let all = frames();
    for (ms, q) in [(8060, Q), (23959, "60000"), (26360, "20000")] {
        let f = all.iter().min_by_key(|f| (f.1 - ms).abs()).unwrap();
        for h in ["0.7704", "0.8"] {
            let (got, last, next) = walk(&f.2, d(q), border("0.0125", h));
            assert_eq!((got, last, next), (d(q), Some(d("0.0122")), None), "кадр {}", f.0);
        }
        assert!(walk(&f.2, d(q), border("0.0125", "1")).0 < d(q));
    }
}

/// Предел суммы пары: 1 308 часть не трогает, 500 оставляет 40 983,60 по 0,0122; предел количества; 0 — предела нет.
#[test]
fn pair_limits_shrink_the_part() {
    let (b, s) = (frame(N67), d("82216.39"));
    assert_eq!(fit(&b, s, &pair(Some("1308"))), Some((s, d("0.0122"))));
    assert_eq!(fit(&b, s, &pair(Some("500"))), Some((d("40983.60"), d("0.0122"))));
    assert_eq!(fit(&b, s, &pair(Some("0"))), Some((s, d("0.0122"))));
    let mut p = pair(None);
    p.max_qty = Some(d("6000.005"));
    // Количество кончается на уровне 0,014951 — цена заявки его, а не 0,0122.
    assert_eq!(fit(&b, s, &p), Some((d("6000"), d("0.014951"))));
}

/// Все 210 кадров записи (МОДЕЛЬ: хвост продаётся на площадке покупки по одной средней — 0,931 цены входа, комиссия
/// вывода 33): ни один отрез не хуже продажи всего здесь, часть не дешевле границы и не больше количества.
#[test]
fn no_recorded_frame_is_worse_after_the_cut() {
    let (e, q) = (d("0.0084465"), d(Q));
    let mut cuts = 0;
    for h in ["0.7704", "0.8"] {
        for (i, _, b) in frames() {
            let sum = |x: Decimal| frozen::walk(&b, x).1 * d(K);
            let (got, last, next) = walk(&b, q, border("0.0084465", h));
            if frozen::walk(&b, q).0 < q || next.is_none() || got.is_zero() {
                continue;
            }
            let tail = q - got;
            if tail < d("304.56") || (tail - d("33")) * e * d(h) <= sum(q) - sum(got) {
                continue;
            }
            cuts += 1;
            assert!(got < q && last.unwrap() * d(K) >= e * d(h), "кадр {i}");
            let new = sum(got) + (tail - d("33")) * e * d("0.931");
            assert!(new > sum(q), "кадр {i}: {new} против {}", sum(q));
        }
    }
    assert!(cuts > 20, "отрезов {cuts}");
}

/// Предел №528: min(предел, доля); доля выросла — предел прежний; гаснет после продажи; своя сделка; в продолжение
/// продажи (sell_loop.rs carry → outside) не переходит.
#[tokio::test]
async fn cap_lives_until_the_sale_and_not_in_continuations() {
    let mut x = deal("661-CAP", "4233.93", "286.93");
    let cap = Cap::of(&x, d("3188.28"));
    scoped(Some(cap), async {
        assert_eq!((qty(&x), capped(&x), split(&x)), (d("3188.28"), true, false));
        x.qty = d("3000");
        assert_eq!(qty(&x), d("3000"));
        x.qty = d("5000");
        assert_eq!(qty(&x), d("3188.28"));
        let y = x.clone();
        outside(Box::pin(async move {
            assert_eq!((qty(&y), capped(&y)), (d("5000"), false));
        }))
        .await;
        assert_eq!(qty(&x), d("3188.28"));
        let sale = rest("661-S", "1", "1", "1").sells.remove(0);
        x.sells.push(sale);
        assert_eq!((qty(&x), capped(&x)), (d("5000"), false));
    })
    .await;
}
