//! Файл: tests/sell_split_rest_661.rs
//! Что делает: решение 661 — остаток после частичной продажи на живом ядре (стенд tests/deod_661_common, ПРОВЕРКА
//! МЕХАНИЗМА: цены площадок заданы тестом): продаётся здесь, только если он сам не ниже себестоимости или его
//! собственный убыток в пороге; иначе — человеку. Сравнение с площадками — tests/sell_split_compare_661.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, sell_rest, remeasure), tests/deod_661_common.
mod deod_661_common;

use arb::core::deal::Step;
use arb::core::remeasure::{Guard, of_at};
use arb::core::sell::sell_after_relay;
use arb::core::sell_rest::{Own, loss, ok};
use deod_661_common::shop::Reply;
use deod_661_common::*;
use rust_decimal::Decimal;
use serde_json::json;

const ID: &str = "661-DEAL";

/// Правила остатка: не ниже себестоимости; без прежних продаж и без покупки — прежние; куплено неизвестно сколько — нет.
#[test]
fn rest_is_judged_by_its_own_cost() {
    big(async {
        let s = stand("cost", frame(N67)).await;
        let c = &s.core;
        let (q, mut x) = (d(LEFT), tail());
        assert!(!ok(c, &x, q, d("264.98")) && ok(c, &x, q, d("264.99")));
        let Some(Own::Pct(l)) = loss(c, &x, q, d("246.34")) else {
            panic!("убыток остатка не посчитан")
        };
        assert_eq!(l.round_dp(1), d("7.0"));
        assert_eq!(loss(c, &deal(ID, Q, "960"), q, Decimal::ONE), None);
        assert!(ok(c, &deal(ID, Q, "960"), q, Decimal::ONE));
        // Граница пере-замера DEX: 264,98 × (1 − 20 %) — от остатка, хотя сделка в плюсе.
        let m = Guard::MaxLoss(d("20"));
        let f = of_at(c, &x, d("250"), d("250"), m).await.unwrap().floor;
        assert_eq!(f.round_dp(2), d("211.98"));
        x.buy.as_mut().unwrap().filled_qty = Decimal::ZERO;
        assert_eq!(loss(c, &x, q, d("1000")), Some(Own::Unknown));
        assert!(!ok(c, &x, q, d("1000")));
        assert!(of_at(c, &x, d("250"), d("250"), m).await.is_none());
        // «Вернуть боту»: покупки нет — себестоимости нет, правила прежние (известное ограничение).
        x.buy = None;
        assert!(ok(c, &x, q, Decimal::ONE) && loss(c, &x, q, Decimal::ONE).is_none());
    });
}

/// Б3: остаток приехал на площадку. Чуть ниже себестоимости (−6,9 %) — порог на остатке, продажа; вдвое ниже — человеку,
/// хотя сделка в плюсе; не ниже себестоимости — сразу.
#[test]
fn arrived_rest_uses_its_own_threshold() {
    big(async {
        for (price, sold) in [("0.00788", true), ("0.004", false), ("0.0086", true)] {
            let s = stand(&format!("arrived-{price}"), level(price, "500000")).await;
            *s.bingx.0.coin.lock().unwrap() = d(LEFT);
            let mut x = tail();
            x.relays = 1;
            sell_after_relay(&s.core, x).await;
            let t = s.lines(REST);
            if sold {
                assert_eq!(s.orders(), vec![(false, d(LEFT), d(price))], "{t:#?}");
                assert_eq!(s.saved(REST).step, Step::Closed, "{t:#?}");
            } else {
                waits(&s, &t);
            }
        }
    });
}

/// НБ1, остаток, вывод закрыт — сравнить не с чем: по дну не продан.
#[test]
fn rest_with_closed_withdrawal_waits() {
    big(async {
        let s = both("closed", "0.000126", "0.0078").await;
        s.coins(false, &["bingx", "bsc_dex"]);
        let t = run(&s, tail()).await;
        waits(&s, &t);
        assert!(t.iter().any(|l| l.contains("здесь 3.95 USDT, цена покупки 264.98 USDT")), "{t:#?}");
    });
}

/// Порог не задан — остаток ниже себестоимости ждёт человека и при полном сравнении.
#[test]
fn unset_threshold_asks_the_human() {
    big(async {
        let s = both("unset", "0.0080", "0.0077").await;
        s.unset("stuck.relay_max_loss_pct").await;
        let t = run(&s, tail()).await;
        waits(&s, &t);
        assert!(t.iter().any(|l| l.contains("не задана настройка stuck.relay_max_loss_pct")), "{t:#?}");
    });
}

/// Б4: лимит на остаток отклонён по цене, верх ушёл — ветка 268 считает убыток остатка: рыночного по дну нет.
#[test]
fn range_branch_judges_the_rest() {
    big(async {
        let s = stand("range", level("0.00788", "500000")).await;
        *s.bingx.0.coin.lock().unwrap() = d(LEFT);
        s.replies(&[Reply::Refuse("price")]);
        s.bingx.0.after_order.lock().unwrap().push_back(level("0.000126", "500000"));
        let mut x = tail();
        x.relays = 1;
        sell_after_relay(&s.core, x).await;
        let t = s.lines(REST);
        assert_eq!(s.orders(), vec![(false, d(LEFT), d("0.00788"))], "{t:#?}");
        assert_eq!(s.saved(REST).step, Step::WaitingHuman, "{t:#?}");
    });
}

/// «Ожидание»: остаток ниже себестоимости при сделке в плюсе не «стало выгодно»; «Порог убытка» — по остатку.
#[test]
fn other_modes_judge_the_rest() {
    big(async {
        let s = stand("loss-limit", level("0.004", "500000")).await;
        s.set("stuck.mode", None, json!("loss_limit")).await;
        s.set("stuck.max_loss_pct", None, json!("20")).await;
        let t = run(&s, tail()).await;
        waits(&s, &t);
        assert!(t.iter().any(|l| l.contains("Остаток 31345.47 DEOD")), "{t:#?}");
    });
}
