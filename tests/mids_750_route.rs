//! Файл: tests/mids_750_route.rs
//! Что проверяет: решение 750 — котировка графа через промежуточную на записи случая SPCXB (tests/mids_750_common) не зависит от
//! порядка списка промежуточных:
//! - цена — с налогом общей пары V2 (по записи 3 % в обе стороны) и равна последовательному расчёту по квотерам сети; раньше у
//!   перевёрнутой записи пары налог брался наименьший по другим пулам, то есть 0, и план был на 3 % лучше сети;
//! - путь через промежуточную, которую сборка отвергнет (не проверена), не вытесняет исправный — без dex.graph_exec_fallback;
//! - продажа налоговой монеты двумя долями через исполнитель неисполнима при любом виде записи первого пула;
//! - порог покупки tax.max_buy_pct держится; у продажи купленного порог снят только у первого пула;
//! - общая ликвидность пары двумя долями не посчитана дважды.
//!
//! Каждый тест сверяет пулы маршрута. Кто вызывает: cargo test. От чего зависит: tests/{mids_750_common, route_common}.

mod mids_750_common;
mod route_common;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{CheckState, PoolRef, Quote, Side};
use arb::gateway::errors::GatewayResult;
use arb::gateway::exit_scope;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::graph_route;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::via::Via;
use mids_750_common::{
    BACK, MARS, PAIR, PCS, SPCXB, UNI, USDT, asset, built, cell, check, coins, facts, pool_taxes, scene, set, zero,
};

async fn quote(p: &Parts, coin: Address, side: Side, qty: Decimal) -> GatewayResult<Quote> {
    let (q, taxes) = (p.quoting(), zero());
    let ticker = if coin == SPCXB { "SPCXB" } else { "MARSCOIN" };
    let v = Via { q: &q, coin, usdt: USDT, side, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
    let names = Names { usdt: (USDT, "USDT"), coin: (coin, ticker), mids: &p.mids, gas: "BNB" };
    graph_route::quote(&v, &names, &asset(ticker, coin), qty, U256::from(50_000_000u64)).await
}

/// Пулы маршрута по долям.
fn pools(q: &Quote) -> Vec<Vec<PoolRef>> {
    q.route.as_ref().unwrap().legs.iter().map(|l| l.hops.iter().map(|h| h.pool.clone()).collect()).collect()
}

/// Пул остаётся в реестре (курс встречного токена), но в сделку не идёт: сверка с квотером не прошла.
fn close(p: &Parts, r: &PoolRef) {
    p.checks.update_pool(r, |f| (f.quoter.buy, f.quoter.sell) = (Some(Err("закрыт тестом".into())), Some(Err("закрыт тестом".into()))));
}

async fn limits(p: &Parts, buy: &str, sell: &str) {
    for (n, v) in [("tax.max_buy_pct", buy), ("tax.max_sell_pct", sell)] {
        p.ctx.settings.set(n, Scope::Global, Some(json!(v)), "тест").await.unwrap();
    }
}

fn near(a: Decimal, b: Decimal) -> bool {
    (a - b).abs() < Decimal::new(1, 12)
}

/// Монета × сторона × порядок списка: план = расчёт записи по квотерам сети с налогом пары.
#[tokio::test]
async fn the_price_has_the_tax_of_the_shared_pair_in_any_order() {
    let mut wrong = Vec::new();
    for spcxb_first in [true, false] {
        for (name, coin, side, route) in [
            ("покупка, одна доля", SPCXB, Side::Buy, [PCS, PAIR]),
            ("продажа, одна доля", SPCXB, Side::Sell, [PAIR, PCS]),
            ("покупка MARSCOIN через SPCXB", MARS, Side::Buy, [BACK, PAIR]),
            ("продажа MARSCOIN через SPCXB", MARS, Side::Sell, [PAIR, BACK]),
        ] {
            let p = scene(spcxb_first).await;
            set(&p, "smart.max_splits", json!(1)).await;
            for r in if coin == SPCXB { vec![UNI, BACK] } else { vec![UNI, PCS] } {
                close(&p, &r);
            }
            let leg = &cell(name)["legs"][0];
            let (qty, usdt) = match side {
                Side::Buy => (coins(&leg["expected"][1]), coins(&leg["amount_in"])),
                Side::Sell => (coins(&leg["amount_in"]), coins(&leg["expected"][1])),
            };
            let q = quote(&p, coin, side, qty).await.unwrap_or_else(|e| panic!("{name}: {}", e.message));
            assert_eq!(pools(&q), vec![route.to_vec()], "{name}, SPCXB первым = {spcxb_first}");
            assert_eq!(q.fillable_qty, qty, "{name}");
            let r = q.route.as_ref().unwrap();
            assert!(r.executable, "{name}: {:?}", r.exec_note);
            let plan = q.avg_price * q.fillable_qty;
            if !near(plan, usdt) {
                wrong.push(format!("{name}, SPCXB первым = {spcxb_first}: план {plan} USDT, по квотерам сети с налогом {usdt}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn an_unchecked_mid_does_not_push_out_a_good_route() {
    for spcxb_first in [true, false] {
        let p = scene(spcxb_first).await;
        set(&p, "smart.max_splits", json!(1)).await;
        // Условное: у пары налога нет — путь через MARSCOIN выгоднее прямого пула.
        facts(&p, &PAIR, pool_taxes(Decimal::ZERO, Decimal::ZERO));
        let qty = Decimal::new(4576, 3);
        let good = quote(&p, SPCXB, Side::Buy, qty).await.unwrap();
        assert_eq!(pools(&good), vec![vec![PCS, PAIR]]);
        for why in [CheckState::NotChecked, CheckState::Failed { reason: "проба не прошла".into() }] {
            check(&p, "MARSCOIN", MARS, why);
            let next = quote(&p, SPCXB, Side::Buy, qty).await.unwrap();
            assert_eq!(pools(&next), vec![vec![BACK]], "SPCXB первым = {spcxb_first}: сборка этот путь отвергнет");
            assert!(next.route.as_ref().unwrap().executable && next.avg_price > good.avg_price);
        }
        // Других путей нет — отказ с причиной монеты, а не исполнимый план.
        close(&p, &BACK);
        let err = quote(&p, SPCXB, Side::Buy, qty).await.expect_err("пути нет");
        assert!(err.message.contains("MARSCOIN: проба не прошла"), "{}", err.message);
    }
}

#[tokio::test]
async fn two_shares_of_a_taxed_sale_are_not_executable_in_any_order() {
    for spcxb_first in [true, false] {
        let p = scene(spcxb_first).await;
        close(&p, &BACK);
        let q = quote(&p, SPCXB, Side::Sell, Decimal::from(40)).await.unwrap();
        let mut got = pools(&q);
        got.sort_by_key(|l| l[1] != PCS);
        assert_eq!(got, vec![vec![PAIR, PCS], vec![PAIR, UNI]], "сплит через общую пару");
        let r = q.route.as_ref().unwrap();
        let why = r.exec_note.clone().unwrap_or_default();
        assert!(!r.executable && why.contains("налог на входе"), "SPCXB первым = {spcxb_first}: {} {why}", r.executable);
    }
}

#[tokio::test]
async fn the_buy_limit_holds_in_any_order() {
    for spcxb_first in [true, false] {
        let p = scene(spcxb_first).await;
        limits(&p, "1", "5").await;
        close(&p, &BACK);
        let err = quote(&p, SPCXB, Side::Buy, Decimal::ONE).await.map(|q| pools(&q)).expect_err("налог 3 % выше порога покупки 1 %");
        assert!(err.message.contains("tax.max_buy_pct"), "SPCXB первым = {spcxb_first}: {}", err.message);
        let err = built(&p, &cell("покупка, одна доля")).await.map(|_| ()).expect_err("и сборка");
        assert!(err.message.contains("tax.max_buy_pct"), "SPCXB первым = {spcxb_first}: {}", err.message);
        // Продажу держит её порог.
        limits(&p, "5", "1").await;
        let err = quote(&p, SPCXB, Side::Sell, Decimal::ONE).await.map(|q| pools(&q)).expect_err("порог продажи");
        assert!(err.message.contains("tax.max_sell_pct"), "SPCXB первым = {spcxb_first}: {}", err.message);
    }
}

#[tokio::test]
async fn a_held_coin_is_sold_past_the_limit_of_its_own_pool_only() {
    for spcxb_first in [true, false] {
        let p = scene(spcxb_first).await;
        limits(&p, "1", "1").await;
        close(&p, &BACK);
        close(&p, &UNI);
        let (one, c) = (Decimal::ONE, cell("продажа, одна доля"));
        let sold = exit_scope::scope(None, async { (quote(&p, SPCXB, Side::Sell, one).await, built(&p, &c).await.map(|_| ())) }).await;
        assert_eq!(pools(&sold.0.unwrap_or_else(|e| panic!("SPCXB первым = {spcxb_first}: {}", e.message))), vec![vec![PAIR, PCS]]);
        sold.1.unwrap_or_else(|e| panic!("SPCXB первым = {spcxb_first}: {}", e.message));
        // Второй пул — не монеты сделки: его налог в цену не входит, порог остаётся.
        facts(&p, &PCS, pool_taxes(Decimal::from(3), Decimal::from(3)));
        let kept = exit_scope::scope(None, quote(&p, SPCXB, Side::Sell, one)).await.map(|q| pools(&q)).expect_err("порог второго пула");
        assert!(kept.message.contains("tax.max_sell_pct"), "{}", kept.message);
    }
}

#[tokio::test]
async fn the_shared_pair_is_not_counted_twice() {
    for spcxb_first in [true, false] {
        let p = scene(spcxb_first).await;
        let c = cell("продажа, две доли");
        let got = |r: &[(arb::venues::bsc_dex::quote::path::Path, Decimal)]| -> Decimal { r.iter().map(|(x, _)| x.usdt).sum() };
        let (both, _) = built(&p, &c).await.unwrap_or_else(|e| panic!("SPCXB первым = {spcxb_first}: {}", e.message));
        let mut alone = Decimal::ZERO;
        for leg in c["legs"].as_array().unwrap() {
            let mut one = c.clone();
            one["legs"] = json!([leg]);
            alone += got(&built(&p, &one).await.unwrap().0);
        }
        let recorded: Decimal = c["legs"].as_array().unwrap().iter().map(|l| coins(&l["expected"][1])).sum();
        assert_eq!(got(&both), recorded, "последовательный расчёт записи — до единицы");
        assert!(got(&both) < alone, "{} и {alone}: вторая доля видит пару после первой", got(&both));
    }
}
