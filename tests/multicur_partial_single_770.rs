//! Файл: tests/multicur_partial_single_770.rs
//! Что проверяет: решение 770, П7.2, часть 4 — у бота без списка валют выбор пути частичной покупки (partial.rs) байт в байт тот же, что у прежней сборки (3f590460e): решение с числом,
//! строки сделки и каждый вопрос о цене. Снимок tests/data/multicur_770/single/partial.txt снят этим же тестом на ней.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_cases,multicur_guard}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_cases_common;
mod multicur_guard_common;
mod t533_common;

use arb::core::deal::Deal;
use arb::core::types::*;
use arb::core::{deal_cash, dex_account, fills, ledger, partial};
use multicur_cases_common::{BASE, BSC, Desk, X, big, d};
use multicur_guard_common::same;

/// Покупка 500 монет по 1 на `way.buy_on` исполнена и в учёте сделки.
async fn bought(t: &Desk, way: &Direction, id: &str) -> Deal {
    let plan = t.plan(way, "1000").await;
    let mut x = Deal::new(id.into(), way.clone(), serde_json::to_value(&plan).unwrap(), plan.profit_usd);
    x.cash = deal_cash::entry(&t.core, way, &plan).unwrap();
    x.dex_account = dex_account::of_direction_now(&t.core, way);
    let request = TradeRequest {
        venue: way.buy_on.clone(),
        asset: way.asset.clone(),
        side: Side::Buy,
        qty: d("1000"),
        worst_price: OwnPx::for_test(d("1")),
        deal_id: id.into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: way.buy_cash.clone(),
        client_id: None,
    };
    let r = TradeResult {
        request,
        status: TradeStatus::PartiallyFilled,
        filled_qty: d("500"),
        avg_price: d("1"),
        fees: vec![],
        venue_ref: "стенд".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    };
    fills::trade(&t.core, &mut x, &r).await;
    x.buy = Some(r);
    ledger::save(&t.core, &x).await;
    x
}

#[test]
fn single_currency_partial_buy_is_as_before() {
    big(async {
        let mut rows = vec![];
        for (net, main) in [(BSC, "USDT"), (BASE, "USDC")] {
            for (n, buy, sell) in [("биржа → биржа", ("mexc", main), ("bingx", main)), ("DEX → биржа", (net.dex, ""), ("bingx", main)), ("биржа → DEX", ("mexc", main), (net.dex, ""))] {
                let t = Desk::new(&format!("partial-{}-{}-{}", net.dex, buy.0, sell.0), net, main, &[]).await;
                t.price(net.dex, X, net.d, if sell.0 == net.dex { "1.0110" } else { "1" });
                t.price("mexc", X, main, "1");
                t.price("bingx", X, main, "1.0110");
                let way = t.way(buy, sell);
                for (k, back, step) in [("всё открыто", "1", 0), ("на площадке покупки дороже", "1.0200", 0), ("продать на площадке продажи некому", "0.9900", 1), ("и здесь цены нет", "", 2), ("возврат мал", "0.9900", 3)] {
                    t.price(buy.0, X, if buy.0 == net.dex { net.d } else { main }, "1");
                    t.price(sell.0, X, if sell.0 == net.dex { net.d } else { main }, "1.0110");
                    t.nets(&["USDT", "USDC", "FDUSD"]);
                    let mut x = bought(&t, &way, &format!("p{step}{}", rows.len())).await;
                    if back.is_empty() {
                        t.no_price(buy.0, X, if buy.0 == net.dex { net.d } else { main });
                    } else {
                        t.price(buy.0, X, if buy.0 == net.dex { net.d } else { main }, back);
                    }
                    if (1..3).contains(&step) {
                        t.no_price(sell.0, X, if sell.0 == net.dex { net.d } else { main });
                    }
                    if step == 3 {
                        for id in ["mexc", "bingx"] {
                            t.edit(id, main, |i| (i.withdraw_min, i.deposit_min) = (Some(d("600")), Some(d("600"))));
                        }
                    }
                    let _ = (t.asked(), t.sized());
                    let lines = x.timeline.len();
                    let got = partial::choose(&t.core, &mut x).await;
                    let asked: Vec<_> = t.asked().into_iter().map(|q| format!("{} {} {} {}", q.at, q.coin, q.cur, if q.last { "итог" } else { "подбор" })).collect();
                    let said: Vec<_> = x.timeline[lines..].iter().map(|l| l.1.clone()).collect();
                    rows.push(format!("{} {main}, {n}, {k}: {got:?}; строки {said:?}; вопросы {asked:?}; обмен {:?}", net.dex, t.sized()));
                }
            }
        }
        same("partial", &rows);
    });
}
