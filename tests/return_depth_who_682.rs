//! Файл: tests/return_depth_who_682.rs
//! Что делает: проверка механизма — решение 682: кто сосед на площадке-цели (шаги, место, возраст, сеть, единицы) и что помнит
//! сверка перед записью «перевод»: оценка снимает свою прежнюю запись, пересчёт — один.
//! Кто вызывает: cargo test. От чего зависит: arb::core (return_depth, return_again), tests/deod_661_common.
mod deod_661_common;
mod return_depth_682_common;

use alloy_primitives::Address;
use arb::core::coin_account::remember;
use arb::core::deal::{Deal, Step};
use arb::core::return_again::rival;
use arb::core::return_depth::{near, riders};
use arb::core::types::*;
use deod_661_common::*;
use return_depth_682_common::*;
use rust_decimal::Decimal;
use serde_json::json;

fn ids(s: &Stand, to: &str, a: &Asset) -> Vec<String> {
    riders(&s.core, REST, &v(to), a).into_iter().map(|r| r.id).collect()
}

#[test]
fn only_deals_the_bot_will_sell_there_are_neighbours() {
    big(async {
        let s = stand("682-who", level("0.0080", "1000")).await;
        let way = |f: &dyn Fn(&mut Deal)| {
            let mut x = rider("682-N", "bsc_dex", "poloniex", "100");
            f(&mut x);
            put(&s.core, x);
            !ids(&s, "poloniex", &asset()).is_empty()
        };
        assert!(way(&|_| ()), "возврат в пути");
        assert!(way(&|x| (x.transit_to, x.direction.sell_on) = (None, v("poloniex"))), "первый перевод");
        assert!(!way(&|x| x.transit_to = Some(v("bingx"))), "едет не сюда");
        let there = |x: &mut Deal, step| (x.at, x.transit_to, x.step) = (v("poloniex"), None, step);
        assert!(way(&|x| there(x, Step::Selling)) && way(&|x| there(x, Step::Stuck)));
        assert!(!way(&|x| (x.at, x.transit_to) = (v("poloniex"), Some(v("bingx")))), "уезжает отсюда");
        for step in [Step::WaitingHuman, Step::Halted, Step::Buying, Step::Closed, Step::TakenOver] {
            assert!(!way(&|x| there(x, step)), "{step:?} на цели");
        }
        assert!(!way(&|x| x.step = Step::Halted), "остановлена в пути");
        assert!(!way(&|x| (x.at, x.transit_to, x.step) = (v("bingx"), None, Step::Selling)), "другая площадка");
        assert!(!way(&|x| x.qty = Decimal::ZERO));
        assert!(!way(&|x| x.direction.asset.contract = Some(Address::repeat_byte(0x67))), "другая монета");
        drop_deal(&s.core, "682-N");
        put(&s.core, rider(REST, "bsc_dex", "poloniex", "100"));
        assert!(ids(&s, "poloniex", &asset()).is_empty(), "себя не считаем");
    });
}

/// Сделка без движения дольше предела перевода цели — не сосед; предел не задан — сосед.
#[test]
fn a_hung_neighbour_stops_counting() {
    big(async {
        let s = stand("682-old", level("0.0080", "1000")).await;
        let mut x = rider("682-N", "bsc_dex", "poloniex", "100");
        x.updated_at = chrono::Utc::now() - chrono::Duration::seconds(700);
        for (max, want) in [(None, 1), (Some(600), 0), (Some(800), 1)] {
            if let Some(m) = max {
                s.set("transfer.max_time_s", Some("poloniex"), json!(m)).await;
            }
            for (step, at) in [(Step::Transfer, "bsc_dex"), (Step::Stuck, "poloniex"), (Step::Selling, "poloniex")] {
                (x.step, x.at) = (step, v(at));
                put(&s.core, x.clone());
                assert_eq!(ids(&s, "poloniex", &asset()).len(), want, "{step:?} {max:?}");
            }
        }
    });
}

/// Одна монета биржи в двух сетях — один стакан; на DEX сеть разделяет.
#[test]
fn the_exchange_book_is_one_for_all_networks() {
    big(async {
        let s = stand("682-nets", level("0.0080", "1000")).await;
        let coin = |net: &str, n: u8| Asset { ticker: COIN.into(), chain: Some(ChainId(net.into())), contract: Some(Address::repeat_byte(n)) };
        let (one, two) = (coin("bsc", 0xa1), coin("arbitrum", 0xa2));
        for a in [&one, &two] {
            remember(&v("poloniex"), a.chain.as_ref().unwrap(), a.contract.unwrap(), "NETS682");
        }
        for (to, from, want) in [("poloniex", "bingx", 1), ("bsc_dex", "bingx", 0)] {
            let mut x = rider("682-N", from, to, "100");
            x.direction.asset = two.clone();
            put(&s.core, x);
            assert_eq!(ids(&s, to, &one).len(), want, "{to}");
        }
    });
}

/// Единица тикера цели — 2 токена: монеты в пути переводятся, лежащие на цели — нет. Единиц нет — причина с ID сделки.
#[test]
fn coins_are_counted_in_the_units_of_the_target() {
    big(async {
        let s = stand("682-units", level("0.0080", "1000")).await;
        for x in ["poloniex", "bingx"] {
            s.set("venue.ticker_units", Some(x), json!(["DEOD=2"])).await;
        }
        s.coins(true, &["bingx", "bsc_dex", "poloniex"]);
        let off = |x: Deal| {
            put(&s.core, x);
            near(&s.core, &ours("1000"), &v("poloniex"), &asset()).unwrap().off
        };
        assert_eq!(off(rider("682-N", "bsc_dex", "poloniex", "100")), Ok(d("50")));
        let mut there = rider("682-N", "poloniex", "poloniex", "100");
        there.step = Step::Selling;
        assert_eq!(off(there), Ok(d("100")));
        assert!(off(rider("682-N", "bingx", "poloniex", "100")).unwrap_err().contains("682-N"));
    });
}

/// Сверка: учтённый сосед — не новый; каждая оценка забывает прежнюю; после пересчёта новых не ищем.
#[test]
fn the_check_sees_only_what_the_last_estimate_missed() {
    big(async {
        let s = stand("682-rival", level("0.0080", "1000")).await;
        let (mut me, to, a) = (ours("1000"), v("poloniex"), asset());
        put(&s.core, me.clone());
        let look = |me: &Deal| rival(&s.core, me, &to, &a);
        let n = || rider("682-N", "bsc_dex", "poloniex", "100");
        assert_eq!(look(&me), None);
        put(&s.core, n());
        assert_eq!(look(&me).as_deref(), Some("682-N"));
        assert!(near(&s.core, &me, &to, &a).is_some());
        assert_eq!(look(&me), None, "оценка его видела");
        // Сосед ушёл, цель оценили без него, он вернулся — это новый сосед.
        assert!(near(&s.core, &me, &to, &a).is_some());
        drop_deal(&s.core, "682-N");
        assert!(near(&s.core, &me, &to, &a).is_none());
        put(&s.core, n());
        assert_eq!(look(&me).as_deref(), Some("682-N"));
        // Видели одного, появился второй.
        assert!(near(&s.core, &me, &to, &a).is_some());
        put(&s.core, rider("682-M", "bsc_dex", "poloniex", "100"));
        assert_eq!(look(&me).as_deref(), Some("682-M"));
        me.recounted = true;
        assert_eq!(look(&me), None, "пересчёт уже был");
    });
}
