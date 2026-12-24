//! Файл: tests/sell_split_range_661.rs
//! Что делает: решение 661 — запасной ордер после отказа «цена вне диапазона» (ветка решения 268) и запас без σ на
//! живом ядре (стенд tests/deod_661_common; тексты отказов — записанные, ответы составлены по формату).
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, relay_reserve), tests/deod_661_common.
mod deod_661_common;

use arb::core::deal::Step;
use arb::core::sell::sell_or_stuck;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use serde_json::json;

const ID: &str = "661-RANGE";

/// Отклонена заявка на всё, на свежем стакане верх дороже отклонённой цены — LIMIT на часть, рыночного нет.
#[test]
fn rejected_whole_becomes_a_limit_part() {
    big(async {
        let s = stand("r-part", level("0.0121", "200000")).await;
        s.replies(&[Reply::Refuse("price")]);
        s.bingx.0.after_order.lock().unwrap().push_back(frame(N67));
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        let want = vec![(false, d(Q), d("0.0121")), (false, d("82216.39"), d("0.0122"))];
        assert_eq!(s.orders(), want, "{t:#?}");
        assert!(t.iter().any(|l| l.contains("продаём часть 82216.39 из 113561.86 лимитным ордером")), "{t:#?}");
        assert_eq!(s.saved(ID).range_market(), vec![v("bingx")]);
    });
}

/// Запасной LIMIT на часть оставил хвост-пыль (№21) — сделка закрыта, пыль оценена по цене стакана.
#[test]
fn dust_after_the_reserve_limit_closes_the_deal() {
    big(async {
        let s = stand("r-dust", level("0.0121", "200000")).await;
        s.replies(&[Reply::Refuse("price")]);
        s.bingx.0.after_order.lock().unwrap().push_back(frame(N21));
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let (x, t) = (s.saved(ID), s.lines(ID));
        assert_eq!(s.orders()[1], (false, d("113485.35"), d("0.0122")), "{t:#?}");
        assert_eq!((x.step, x.dust, s.orders().len()), (Step::Closed, d("76.51"), 2), "{t:#?}");
        assert!(t.iter().any(|l| l.starts_with("Пыль 76.51: по стакану 0.0096")), "{t:#?}");
    });
}

/// Отклонена часть, дороже продать нечего: рыночного на хвост нет, один раз «Перегон», второй отказ — человеку.
#[test]
fn rejected_part_never_becomes_market() {
    big(async {
        let s = stand("r-again", frame(N67)).await;
        s.replies(&[Reply::Refuse("price"), Reply::Refuse("price")]);
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        let part = (false, d("82216.39"), d("0.0122"));
        assert_eq!(s.orders(), vec![part, part], "{t:#?}");
        let x = s.saved(ID);
        assert_eq!((x.step, x.range_stuck().len()), (Step::WaitingHuman, 1), "{t:#?}");
        assert!(x.range_market().is_empty());
    });
}

/// Без хвоста — как раньше: LIMIT, один рыночный на то же количество; его отказ 100400 («объём велик») — алерт, третьего
/// ордера нет. Рыночный на этой площадке уже был — второго нет.
#[test]
fn market_without_tail_is_unchanged() {
    big(async {
        let s = stand("r-market", level("0.0121", "200000")).await;
        s.replies(&[Reply::Refuse("price"), Reply::Refuse("volume")]);
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        let kinds: Vec<_> = s.orders().iter().map(|o| (o.0, o.1)).collect();
        assert_eq!(kinds, vec![(false, d(Q)), (true, d(Q))], "{t:#?}");
        assert_eq!(s.saved(ID).step, Step::WaitingHuman, "{t:#?}");
        let s = stand("r-marked", frame(N67)).await;
        s.replies(&[Reply::Refuse("price"), Reply::Refuse("price")]);
        let mut x = deal(ID, Q, "960");
        x.mark_range_market(v("bingx"));
        sell_or_stuck(&s.core, x).await;
        assert!(s.orders().iter().all(|o| !o.0), "{:#?}", s.lines(ID));
    });
}

/// Отклонена часть, а новый стакан весь годный — рыночный не больше отклонённого количества, остаток — своим ордером.
#[test]
fn market_is_not_larger_than_the_rejected_order() {
    big(async {
        let s = stand("r-size", frame(N67)).await;
        s.replies(&[Reply::Refuse("price")]);
        s.bingx.0.after_order.lock().unwrap().push_back(level("0.0121", "200000"));
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        let sent: Vec<_> = s.orders().iter().map(|o| (o.0, o.1)).collect();
        let (top, left) = (d("82216.39"), d("31345.47"));
        assert_eq!(sent, vec![(false, top), (true, top), (false, left)], "{t:#?}");
        assert_eq!(s.saved(ID).step, Step::Closed, "{t:#?}");
    });
}

/// Порог stuck.relay_max_loss_pct не задан или 0, σ нет — отреза нет, заявка на всё, как раньше. σ есть — отрез по ней,
/// а остаток ниже себестоимости ждёт человека.
#[test]
fn reserve_without_threshold_needs_sigma() {
    big(async {
        for (n, sigma, max) in [(0, false, None), (1, false, Some("0")), (2, true, None), (3, true, Some("0"))] {
            let s = stand(&format!("r-sigma-{n}"), frame(N67)).await;
            match max {
                Some(m) => s.set("stuck.relay_max_loss_pct", None, json!(m)).await,
                None => s.unset("stuck.relay_max_loss_pct").await,
            }
            if sigma {
                s.sigma("bsc_dex").await;
                let (a, b) = (v("bingx"), v("bsc_dex"));
                let p = arb::core::relay_reserve::params_at(&s.core, &a, &b, &asset(), chrono::Utc::now());
                assert!(p.unwrap().keep > d("0.7"));
            }
            sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
            let t = s.lines(ID);
            let want = if sigma {
                (false, d("82216.39"), d("0.0122"))
            } else {
                (false, d(Q), d("0.000126"))
            };
            assert_eq!(s.orders(), vec![want], "{t:#?}");
            let end = if sigma { Step::WaitingHuman } else { Step::Closed };
            assert_eq!(s.saved(ID).step, end, "{t:#?}");
        }
    });
}

/// Перегон невозможен (вывод закрыт или режим другой) — отреза нет, продажа прежняя.
#[test]
fn no_relay_no_cut() {
    big(async {
        for closed in [true, false] {
            let s = stand(&format!("r-norelay-{closed}"), frame(N67)).await;
            if closed {
                s.coins(false, &["bingx", "bsc_dex"]);
            } else {
                s.set("stuck.mode", None, json!("wait")).await;
            }
            sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
            assert_eq!(s.orders(), vec![(false, d(Q), d("0.000126"))], "{:#?}", s.lines(ID));
        }
    });
}
