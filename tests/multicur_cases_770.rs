//! Файл: tests/multicur_cases_770.rs
//! Что проверяет: решение 770, раздел 5.3 проекта — планы случаев Д1–Д13 в числах: какой валютой вернётся выручка, где обмен, сколько он стоит и
//! сколько остаётся. Суммы — из таблицы проекта. Не здесь: Д2 и Д13а (продажа на DEX за R ≠ D) — пакет П4.3; Д11 (своя и чужая пара при продаже на
//! месте) — П7.2; факт сделок — tests/multicur_ledger_770.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_cases_common.

mod multicur_cases_common;
#[path = "multicur_cases_common/route.rs"]
mod route;
mod t533_common;

use arb::core::costs::Calc;
use arb::core::dirctx::DirCtx;
use arb::core::dry::Mode;
use arb::core::profit::{Verdict, decide};
use arb::core::types::*;
use multicur_cases_common::{BASE, BSC, Desk, X, big, cost, d};
use route::{routes, told};
use rust_decimal::Decimal;

/// Итог плана до цента и цена обменов на бирже и на кошельке до 6 знаков.
fn sums(p: &Calc) -> (String, String, String) {
    let six = |k| cost(p, k).round_dp(6).normalize().to_string();
    (p.profit_usd.round_dp(2).to_string(), six(CostKind::SwapCex), six(CostKind::SwapDex))
}

fn all(profit: &str, cex: &str, dex: &str) -> (String, String, String) {
    (profit.into(), cex.into(), dex.into())
}

/// Полный расчёт сделки: подбор объёма, финальный план с маршрутом.
async fn final_plan(t: &Desk, way: &Direction) -> Calc {
    match decide(&t.core, way, &Mode::Live).await {
        Verdict::Accept(c) => c,
        Verdict::Reject { reason, .. } => panic!("{reason}"),
    }
}

/// Маршрут, записанный в план.
fn kept(p: &Calc) -> String {
    p.cash.as_ref().and_then(|c| c.route.as_deref()).map_or("нет".into(), told)
}

/// Д1: биржа → DEX, всё в валюте сети: обмена нет, план тот же, что без списка, и маршрут в нём не пишется.
#[test]
fn d01_same_currency() {
    big(async {
        let mut plans = vec![];
        for list in [&["USDT", "USDC"][..], &[]] {
            let t = Desk::new(&format!("d01-{}", list.len()), BSC, "USDT", list).await;
            t.depth("1000");
            t.price("mexc", X, "USDT", "1");
            t.price("bsc_dex", X, "USDT", "1.0100");
            let way = t.way(("mexc", "USDT"), ("bsc_dex", ""));
            let cx = t.cx(&way);
            assert_eq!(routes(&cx), if list.is_empty() { vec![] } else { vec!["— | USDT | —"] });
            let p = final_plan(&t, &way).await;
            assert_eq!((p.qty, sums(&p)), (d("1000"), all("6.91", "0", "0")));
            assert!(p.cash.is_none(), "обмена и K нет — плана денег нет");
            plans.push((p.costs.len(), p.profit_usd, p.spend_max, t.plan(&way, "1000").await.profit_usd));
        }
        assert_eq!(plans[0], plans[1], "со списком — те же числа");
    });
}

/// Д3: бот Base, покупка за USDT, выручка в USDC — обмен на бирже покупки. В таблице обмен — 1008,97 USDC и 0,403538; на стенде газ продажи платится самой
/// валютой сети, поэтому едет на 0,01 меньше: 1008,96 USDC и 0,403534.
#[test]
fn d03_buy_in_other_currency() {
    big(async {
        let t = Desk::new("d03", BASE, "USDT", &["USDT", "USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDT", "1");
        t.price("mexc", "USDC", "USDT", "0.9991");
        t.price("base_dex", X, "USDC", "1.0110");
        let way = t.way(("mexc", "USDT"), ("base_dex", ""));
        assert_eq!(routes(&t.cx(&way)), ["— | USDC | USDC→USDT на mexc"]);
        assert_eq!(sums(&t.plan(&way, "1000").await), all("6.55", "0.403534", "0"));
        let p = final_plan(&t, &way).await;
        assert_eq!((p.qty, sums(&p), kept(&p)), (d("1000"), all("6.55", "0.403534", "0"), "— | USDC | USDC→USDT на mexc".into()));
        let line = p.costs.iter().find(|l| l.kind == CostKind::SwapCex).unwrap();
        assert_eq!((line.stage, line.asset.as_str()), (arb::core::costs_types::RETURN_STAGE, "USDC"));
        // Комиссия покупки — в валюте пары, границы ордера — в ней же.
        assert_eq!(p.own_spend_max(), d("1001"));
    });
}

/// Д4: DEX → биржа, всё в валюте сети: только комиссия вывода.
#[test]
fn d04_sell_in_net_currency() {
    big(async {
        let t = Desk::new("d04", BSC, "USDT", &["USDT", "USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bingx", X, "USDT", "1.0080");
        let way = t.way(("bsc_dex", ""), ("bingx", "USDT"));
        let p = t.plan(&way, "1000").await;
        assert_eq!((routes(&t.cx(&way)), sums(&p)), (vec!["— | USDT | —".to_string()], all("6.62", "0", "0")));
        assert_eq!(cost(&p, CostKind::UsdtReturn), d("0.30"));
    });
}

/// Д5: продажа к USDC, валюта сети USDT, пары обмена у биржи нет — обмен на кошельке.
#[test]
fn d05_swap_on_wallet() {
    big(async {
        let t = Desk::new("d05", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDC", "1.0095");
        let way = t.way(("bsc_dex", ""), ("bingx", "USDC"));
        assert_eq!(routes(&t.cx(&way)), ["— | USDC | USDC→USDT на bsc_dex"]);
        let p = t.plan(&way, "1000").await;
        assert_eq!(sums(&p), all("6.86", "0", "0.201638"));
        assert_eq!(cost(&p, CostKind::UsdtReturn), d("0.2997"), "0,30 USDC по K 0,9990");
    });
}

/// Д6: бот Base, продажа к USDT — обмен на бирже до вывода.
#[test]
fn d06_swap_before_withdraw() {
    big(async {
        let t = Desk::new("d06", BASE, "USDT", &["USDT", "USDC"]).await;
        t.price("base_dex", X, "USDC", "1");
        t.price("bingx", X, "USDT", "1.0100");
        t.price("bingx", "USDC", "USDT", "0.9992");
        let way = t.way(("base_dex", ""), ("bingx", "USDT"));
        assert_eq!(routes(&t.cx(&way)), ["USDT→USDC на bingx | USDC | —"]);
        let p = t.plan(&way, "1000").await;
        // Газ обмена и перевода Base — 0,02: таблица проекта складывает 1008,99 − 1000 − 0,02.
        assert_eq!(sums(&p).0, "8.97");
        assert!(cost(&p, CostKind::SwapCex) > Decimal::ZERO);
    });
}

/// Д7: продажа к FDUSD, валюта сети USDT: два обмена — на бирже в USDC и на кошельке.
#[test]
fn d07_two_swaps() {
    big(async {
        let t = Desk::new("d07", BSC, "USDT", &["USDT", "USDC", "FDUSD"]).await;
        t.wallet(&["USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "FDUSD", "1.0110");
        t.price("bingx", "USDC", "FDUSD", "0.9993");
        let way = t.way(("bsc_dex", ""), ("bingx", "FDUSD"));
        assert_eq!(routes(&t.cx(&way)), ["FDUSD→USDC на bingx | USDC | USDC→USDT на bsc_dex"]);
        // В таблице — 8,56: USDC на этой бирже дешевле, чем говорит K, и обмен даёт ещё 1,21. План такой доход не обещает: цена обмена — не меньше 0.
        let p = t.plan(&way, "1000").await;
        assert_eq!((sums(&p).0.as_str(), cost(&p, CostKind::SwapCex)), ("7.35", Decimal::ZERO));
    });
}

/// Д8: биржа ↔ биржа, покупка к USDC, продажа к USDT: годятся обе валюты, выбрана дешевле. Цена обмена сменилась — выбор сменился.
#[test]
fn d08_cheaper_route_wins() {
    big(async {
        let t = Desk::new("d08", BSC, "USDT", &["USDT", "USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("mexc", "USDC", "USDT", "0.9991");
        t.price("bingx", X, "USDT", "1.0110");
        t.price("bingx", "USDC", "USDT", "0.9993");
        let way = t.way(("mexc", "USDC"), ("bingx", "USDT"));
        assert_eq!(routes(&t.cx(&way)), ["— | USDT | USDT→USDC на mexc", "USDT→USDC на bingx | USDC | —"]);
        let p = final_plan(&t, &way).await;
        assert_eq!((sums(&p).0.as_str(), kept(&p).as_str()), ("7.07", "— | USDT | USDT→USDC на mexc"));
        t.price("mexc", "USDC", "USDT", "0.9999");
        let p = final_plan(&t, &way).await;
        assert_eq!((sums(&p).0.as_str(), kept(&p).as_str()), ("6.86", "USDT→USDC на bingx | USDC | —"));
    });
}

/// Д8 у бота Base на старой базе: деньги едут по сети монеты, валюта сделки — USDC.
#[test]
fn d08_legacy_base_net() {
    big(async {
        let t = Desk::new("d08-base", BASE, "USDC", &["USDT", "USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("mexc", "USDC", "USDT", "0.9991");
        t.price("bingx", X, "USDT", "1.0110");
        let way = t.way(("mexc", "USDC"), ("bingx", "USDT"));
        let cx = t.cx(&way);
        assert_eq!((cx.usdt.ticker.as_str(), cx.usdt.chain), ("USDC", t.chain()));
        assert_eq!(cx.cash.unwrap()[0].net, "BASE");
        // Пара «USDT к USDC» у бирж не заведена: обмен идёт её обратной стороной.
        assert_eq!(kept(&final_plan(&t, &way).await), "— | USDT | USDT→USDC на mexc");
    });
}

/// Д9: списка нет — маршрутов нет, план и его запись прежние.
#[test]
fn d09_without_list_nothing_new() {
    big(async {
        let t = Desk::new("d09", BASE, "USDC", &[]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("base_dex", X, "USDC", "1.0100");
        let way = t.way(("mexc", "USDC"), ("base_dex", ""));
        assert!(t.cx(&way).cash.is_none() && t.cx(&way).unit.is_none());
        let p = final_plan(&t, &way).await;
        assert_eq!(sums(&p), all("6.96", "0", "0"));
        assert!(serde_json::to_value(&p).unwrap().get("cash").is_none());
    });
}

/// Д10: перегон на биржу, где пара только к USDC: обмен — на бирже покупки. Газа перевода с DEX (0,02) в плане биржа → биржа нет.
#[test]
fn d10_other_exchange_in_usdc() {
    big(async {
        let t = Desk::new("d10", BSC, "USDT", &["USDT", "USDC"]).await;
        t.price("mexc", X, "USDT", "1");
        t.price("mexc", "USDC", "USDT", "0.9989");
        t.price("bingx", X, "USDC", "1.0040");
        let way = t.way(("mexc", "USDT"), ("bingx", "USDC"));
        assert_eq!(routes(&t.cx(&way)), ["— | USDC | USDC→USDT на mexc"]);
        assert_eq!(sums(&t.plan(&way, "1000").await).0, "-1.91");
    });
}

/// Д12: монета продана в двух парах — два возврата, у каждого свой маршрут: 600 к USDT прямо, 400 к USDC через обмен на кошельке.
#[test]
fn d12_two_returns() {
    big(async {
        let t = Desk::new("d12", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDT", "1.0080");
        t.price("bingx", X, "USDC", "1.0095");
        let mut left = Decimal::ZERO;
        for (cur, qty, route) in [("USDT", "600", "— | USDT | —"), ("USDC", "400", "— | USDC | USDC→USDT на bsc_dex")] {
            let way = t.way(("bsc_dex", ""), ("bingx", cur));
            let p = t.plan(&way, qty).await;
            assert_eq!(routes(&t.cx(&way)), [route]);
            // Покупка и перевод монеты — одни на обе части: их газ считается один раз.
            left += p.profit_usd + d("0.07");
        }
        assert_eq!((left - d("0.07")).round_dp(2), d("6.39"));
    });
}

/// Д13б: вывод валюты сети закрыт — выручка едет через USDC: обмен на бирже и обратно на кошельке. Валюты пар и есть валюта сети, а план денег есть.
#[test]
fn d13b_closed_withdraw_goes_around() {
    big(async {
        let t = Desk::new("d13b", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDT", "1.0100");
        t.price("bingx", "USDC", "USDT", "0.9992");
        let way = t.way(("bsc_dex", ""), ("bingx", "USDT"));
        assert_eq!(routes(&t.cx(&way)), ["— | USDT | —", "USDT→USDC на bingx | USDC | USDC→USDT на bsc_dex"]);
        assert_eq!(kept(&final_plan(&t, &way).await), "нет", "открыт — едет прямо, хотя путь через USDC есть");
        t.edit("bingx", "USDT", |i| i.withdraw_enabled = false);
        let p = final_plan(&t, &way).await;
        assert_eq!((p.qty, sums(&p).0.as_str()), (d("1000"), "7.66"));
        assert_eq!(kept(&p), "USDT→USDC на bingx | USDC | USDC→USDT на bsc_dex");
        assert!(cost(&p, CostKind::SwapCex) > Decimal::ZERO && cost(&p, CostKind::SwapDex) > Decimal::ZERO);
        let own = &p.cash.as_ref().unwrap().own;
        assert_eq!((own.spend_max, own.sell_worst.get()), (p.spend_max, d("1.0100")));
        // Решение о входе помнит маршрут плана: вывод USDT снова открыт, а контекст решения — с прежним.
        t.edit("bingx", "USDT", |i| i.withdraw_enabled = true);
        let s = &t.core.inner.deps.settings;
        let cx = DirCtx::build_decided(&t.core, &way, p.sigma, p.transit_s, p.units_b_per_a, s, p.cash.as_deref()).unwrap();
        assert_eq!(routes(&cx), [kept(&p)]);
    });
}
