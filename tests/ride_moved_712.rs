//! Файл: tests/ride_moved_712.rs
//! Что делает: проверка механизма — решение 712: продажа новой сделки считается после монет своих перегонов на ту же площадку.
//! Сцена — ARTX 26.12.2026 (BingX → DEX, рядом сделка BingX → Bitget, которую везут на тот же DEX): количество 8721 — из записи,
//! монета и единицы стенда условные.
//! Кто вызывает: cargo test. От чего зависит: arb::core (ride_quote, ride_moved, coin_ride), tests/deod_661_common, return_depth_682_common.
mod deod_661_common;
mod return_depth_682_common;

use arb::core::coin_ride::board;
use arb::core::deal::{Deal, Step};
use arb::core::ride_moved::moved;
use arb::core::ride_quote::sell_ahead;
use arb::core::types::Direction;
use deod_661_common::*;
use return_depth_682_common::*;
use rust_decimal::Decimal;
use serde_json::json;

const MOVED: &str = "8721";

fn way(from: &str, to: &str) -> Direction {
    Direction { asset: asset(), buy_on: v(from), sell_on: v(to), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base }
}

/// Сделка bingx → poloniex; её монеты едут с poloniex на `to`.
fn ride(to: &str) -> Deal {
    let mut x = rider("712-R", "poloniex", to, MOVED);
    x.direction = way("bingx", "poloniex");
    x
}

#[test]
fn coins_on_the_way_back_are_sold_before_the_new_deal() {
    big(async {
        let s = stand("712-ride", level("0.0080", "1000")).await;
        s.set("exec.top_up", None, json!(true)).await;
        s.settled().await;
        let new = way("bingx", "bsc_dex");
        assert_eq!(sell_ahead(&s.core, &new), Ok(Decimal::ZERO), "идущих нет");
        let x = ride("bsc_dex");
        board(&s.core, &x.direction, &x.id, Some("712-R".into()));
        put(&s.core, x);
        assert_eq!(sell_ahead(&s.core, &new), Ok(d(MOVED)), "едет сюда");
        let mut here = ride("bsc_dex");
        (here.at, here.transit_to, here.step) = (v("bsc_dex"), None, Step::Selling);
        put(&s.core, here);
        assert_eq!(sell_ahead(&s.core, &new), Ok(d(MOVED)), "уже здесь");
        // Без движения дольше предела перевода площадки — зависла и цену новым не занижает; предел не задан — считается.
        let mut hung = ride("bsc_dex");
        hung.updated_at = chrono::Utc::now() - chrono::Duration::seconds(700);
        for (max, want) in [(None, MOVED), (Some(600), "0"), (Some(800), MOVED)] {
            if let Some(m) = max {
                s.set("transfer.max_time_s", Some("bsc_dex"), json!(m)).await;
                s.settled().await;
            }
            put(&s.core, hung.clone());
            assert_eq!(sell_ahead(&s.core, &new), Ok(d(want)), "предел {max:?}");
        }
        put(&s.core, ride("gate"));
        assert_eq!(sell_ahead(&s.core, &new), Ok(Decimal::ZERO), "едет не сюда");
        let mut sold = ride("bsc_dex");
        sold.qty = Decimal::ZERO;
        put(&s.core, sold);
        assert_eq!(sell_ahead(&s.core, &new), Ok(Decimal::ZERO), "продана");
        let mut leaving = ride("bsc_dex");
        (leaving.at, leaving.transit_to) = (v("bingx"), None);
        assert!(!moved(&leaving, &v("bingx")), "куплена здесь и ещё не уехала");
        leaving.step = Step::Selling;
        assert!(!moved(&leaving, &v("bingx")), "перегона не было — прежнее правило");
        leaving.relays = 1;
        assert!(moved(&leaving, &v("bingx")), "перегон привёз назад");
        // Обычная сделка на эту площадку считается один раз — прежним путём.
        let mut plain = rider("712-P", "bingx", "bsc_dex", "100");
        plain.direction = new.clone();
        assert!(!moved(&plain, &v("bsc_dex")));
        board(&s.core, &new, "712-P", Some("712-P".into()));
        put(&s.core, plain);
        assert_eq!(sell_ahead(&s.core, &new), Ok(d("100")));
        s.set("exec.top_up", None, json!(false)).await;
        put(&s.core, ride("bsc_dex"));
        assert_eq!(sell_ahead(&s.core, &new), Ok(Decimal::ZERO), "докупка выключена — как раньше");
    });
}
