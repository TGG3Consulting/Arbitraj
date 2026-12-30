//! Файл: tests/multicur_cases_770.rs
//! Что проверяет: решение 770, раздел 5.3 проекта — планы случаев Д1–Д13 в числах: какой валютой вернётся выручка, где обмен, сколько он стоит и
//! сколько остаётся. Суммы — из таблицы проекта. Не здесь: выбор из нескольких валют продажи на DEX — tests/multicur_sale_770.rs; Д11 (своя и чужая пара при продаже на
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
use multicur_cases_common::{BASE, BSC, Desk, Fee, X, big, cost, d};
use route::{routes, told};
use rust_decimal::Decimal;

/// Итог плана и цена возврата без газа (вывод, обмены, разница K), до 6 знаков. Ожидаемые — docs/notes/scripts/multicur_770_cases.py.
fn sums(p: &Calc) -> (Decimal, Decimal) {
    let back = [CostKind::UsdtReturn, CostKind::SwapCex, CostKind::SwapDex].map(|k| cost(p, k)).iter().sum::<Decimal>();
    (p.profit_usd.round_dp(6), back.round_dp(6))
}

fn all(profit: &str, back: &str) -> (Decimal, Decimal) {
    (d(profit), d(back))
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
            assert_eq!((p.qty, sums(&p)), (d("1000"), all("6.91", "0")));
            assert!(p.cash.is_none(), "обмена и K нет — плана денег нет");
            plans.push((p.costs.len(), p.profit_usd, p.spend_max, t.plan(&way, "1000").await.profit_usd));
        }
        assert_eq!(plans[0], plans[1], "со списком — те же числа");
    });
}

/// Д2: валюта сети USDT, покупка за USDC — DEX продаёт монету сразу за USDC: обменов нет, а цена и граница ордера — в USDC.
#[test]
fn d02_dex_sells_for_return_currency() {
    big(async {
        let t = Desk::new("d02", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("bsc_dex", X, "USDC", "1.0110");
        let way = t.way(("mexc", "USDC"), ("bsc_dex", ""));
        assert_eq!(routes(&t.cx(&way)), ["— | USDC | —"]);
        let p = final_plan(&t, &way).await;
        assert_eq!((p.qty, sums(&p), kept(&p)), (d("1000"), all("7.892044", "0"), "— | USDC | —".into()));
        // Выручка в валюте сети — по K биржи покупки; худшая цена ордера — в USDC.
        assert_eq!((p.sell_avg, p.cash.as_ref().unwrap().own.sell_worst.get()), (d("1.0110") * d("0.9980"), d("1.0110") * d("0.995")));
        assert_eq!(p.direction, way, "направление плана — прежнее");
    });
}

/// Д13а: ввод USDT на биржу покупки закрыт — DEX продаёт за USDC, а на бирже USDC меняется на USDT. Открыт — едет прямо.
#[test]
fn d13a_closed_deposit_goes_around() {
    big(async {
        let t = Desk::new("d13a", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDT", "1");
        t.price("mexc", "USDC", "USDT", "0.9981");
        t.price("bsc_dex", X, "USDC", "1.0110");
        t.price("bsc_dex", X, "USDT", "1.0100");
        let way = t.way(("mexc", "USDT"), ("bsc_dex", ""));
        assert_eq!(routes(&t.cx(&way)), ["— | USDT | —"]);
        let p = final_plan(&t, &way).await;
        assert_eq!((sums(&p), kept(&p)), (all("6.91", "0"), "нет".into()));
        t.edit("mexc", "USDT", |i| i.deposit_enabled = false);
        let p = final_plan(&t, &way).await;
        assert_eq!((p.qty, sums(&p), kept(&p)), (d("1000"), all("5.487415", "0.402629"), "— | USDC | USDC→USDT на mexc".into()));
    });
}

/// Д3: бот Base, покупка за USDT, выручка в USDC — обмен на бирже покупки. Обмен выгоднее K — план эту выгоду не обещает.
#[test]
fn d03_buy_in_other_currency() {
    big(async {
        let t = Desk::new("d03", BASE, "USDT", &["USDT", "USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDT", "1");
        t.price("mexc", "USDC", "USDT", "0.9981");
        t.price("base_dex", X, "USDC", "1.0110");
        let way = t.way(("mexc", "USDT"), ("base_dex", ""));
        assert_eq!(routes(&t.cx(&way)), ["— | USDC | USDC→USDT на mexc"]);
        assert_eq!(sums(&t.plan(&way, "1000").await), all("5.548532", "0.403436"));
        let p = final_plan(&t, &way).await;
        assert_eq!((p.qty, sums(&p), kept(&p)), (d("1000"), all("5.548532", "0.403436"), "— | USDC | USDC→USDT на mexc".into()));
        let line = p.costs.iter().find(|l| l.kind == CostKind::SwapCex).unwrap();
        assert_eq!((line.stage, line.asset.as_str()), (arb::core::costs_types::RETURN_STAGE, "USDC"));
        // Комиссия покупки — в валюте пары, границы ордера — в ней же.
        assert_eq!(p.own_spend_max(), d("1001"));
        t.price("mexc", "USDC", "USDT", "0.9991");
        assert_eq!(sums(&t.plan(&way, "1000").await), all("5.951968", "0"));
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
        assert_eq!((routes(&t.cx(&way)), sums(&p)), (vec!["— | USDT | —".to_string()], all("6.622", "0.3")));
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
        assert_eq!(sums(&p), all("6.860671", "0.501338"));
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
        assert_eq!(sums(&t.plan(&way, "1000").await), all("8.973174", "1.006806"));
    });
}

/// Д7: продажа к FDUSD, валюта сети USDT: два обмена — на бирже в USDC и на кошельке. Комиссию обмена биржа берёт третьей монетой — BNB.
#[test]
fn d07_two_swaps() {
    big(async {
        let t = Desk::new("d07", BSC, "USDT", &["USDT", "USDC", "FDUSD"]).await;
        t.wallet(&["USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "FDUSD", "1.0110");
        t.price("bingx", "USDC", "FDUSD", "0.9993");
        t.fee("bingx", Fee::Coin("BNB", "500"));
        let way = t.way(("bsc_dex", ""), ("bingx", "FDUSD"));
        assert_eq!(routes(&t.cx(&way)), ["FDUSD→USDC на bingx | USDC | USDC→USDT на bsc_dex"]);
        // На деле 8,559011: USDC на bingx дешевле, чем говорит K. Эту выгоду план не обещает — она гасит только потерю на кошельке.
        assert_eq!(sums(&t.plan(&way, "1000").await), all("7.044331", "0.804691"));
    });
}

/// Д8: биржа ↔ биржа, покупка к USDC, продажа к USDT: годятся обе валюты, выбрана дешевле. Цена обмена сменилась — выбор сменился.
#[test]
fn d08_cheaper_route_wins() {
    big(async {
        let t = Desk::new("d08", BSC, "USDT", &["USDT", "USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("mexc", "USDC", "USDT", "0.9981");
        t.price("bingx", X, "USDT", "1.0110");
        t.price("bingx", "USDC", "USDT", "0.9993");
        let way = t.way(("mexc", "USDC"), ("bingx", "USDT"));
        assert_eq!(routes(&t.cx(&way)), ["— | USDT | USDT→USDC на mexc", "USDT→USDC на bingx | USDC | —"]);
        let p = final_plan(&t, &way).await;
        assert_eq!((sums(&p), kept(&p).as_str()), (all("8.066533", "0.904489"), "— | USDT | USDT→USDC на mexc"));
        t.price("mexc", "USDC", "USDT", "0.9999");
        let p = final_plan(&t, &way).await;
        assert_eq!((sums(&p), kept(&p).as_str()), (all("6.857269", "2.113753"), "USDT→USDC на bingx | USDC | —"));
        // Комиссия монетой скидки MX: биржа называет её сумму в USDT, из обмена она не вычитается.
        t.price("mexc", "USDC", "USDT", "0.9981");
        t.fee("mexc", Fee::Discount("MX"));
        assert_eq!(sums(&final_plan(&t, &way).await), all("8.066233", "0.904789"));
    });
}

/// Д8 у бота Base на старой базе: деньги едут по сети монеты, валюта сделки — USDC.
#[test]
fn d08_legacy_base_net() {
    big(async {
        let t = Desk::new("d08-base", BASE, "USDC", &["USDT", "USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("mexc", "USDC", "USDT", "0.9981");
        t.price("bingx", X, "USDT", "1.0110");
        let way = t.way(("mexc", "USDC"), ("bingx", "USDT"));
        let cx = t.cx(&way);
        assert_eq!((cx.usdt.ticker.as_str(), cx.usdt.chain), ("USDC", t.chain()));
        assert_eq!(cx.cash.unwrap().all[0].net, "BASE");
        // Пара «USDT к USDC» у бирж не заведена: обмен идёт её обратной стороной.
        let p = final_plan(&t, &way).await;
        assert_eq!((sums(&p), kept(&p).as_str()), (all("7.6777", "0.3003"), "— | USDT | USDT→USDC на mexc"));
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
        assert_eq!(sums(&p), all("6.95998", "0"));
        assert!(serde_json::to_value(&p).unwrap().get("cash").is_none());
    });
}

/// Д10: перегон на биржу, где пара только к USDC: обмен — на бирже покупки. Дошедшие USDC стоят по её K — 0,9980, а не по 0,9990 биржи продажи. Газа
/// перевода с DEX в плане биржа → биржа нет.
#[test]
fn d10_other_exchange_in_usdc() {
    big(async {
        let t = Desk::new("d10", BSC, "USDT", &["USDT", "USDC"]).await;
        t.price("mexc", X, "USDT", "1");
        t.price("mexc", "USDC", "USDT", "0.9981");
        t.price("bingx", X, "USDC", "1.0040");
        let way = t.way(("mexc", "USDT"), ("bingx", "USDC"));
        assert_eq!(routes(&t.cx(&way)), ["— | USDC | USDC→USDT на mexc"]);
        assert_eq!(sums(&t.plan(&way, "1000").await), all("-2.710697", "1.699715"));
    });
}

/// Обмена нет, а K бирж разные: обе пары к USDC, валюта сети USDT. По K биржи продажи вышла бы прибыль 0,69 — на деле убыток.
#[test]
fn different_k_is_a_loss() {
    big(async {
        let t = Desk::new("d-k", BSC, "USDT", &["USDT", "USDC"]).await;
        t.price("mexc", X, "USDC", "1");
        t.price("bingx", X, "USDC", "1.0040");
        let way = t.way(("mexc", "USDC"), ("bingx", "USDC"));
        assert_eq!(routes(&t.cx(&way)), ["— | USDC | —"]);
        let p = t.plan(&way, "1000").await;
        assert_eq!((sums(&p), cost(&p, CostKind::SwapCex)), (all("-0.309372", "1.30039"), Decimal::ZERO));
    });
}

/// О1: три оборота возврата — обмен на бирже продажи, разница K, обмен на бирже покупки — и среди них есть выгода. Она гасит потери один раз, где бы ни
/// стояла, а сверх них в прибыль не идёт. Обе пары к USDT, вывод USDT закрыт.
#[test]
fn gain_covers_losses_once() {
    big(async {
        let t = Desk::new("d-gain", BSC, "USDT", &["USDT", "USDC"]).await;
        t.price("mexc", X, "USDT", "1");
        t.price("bingx", X, "USDT", "1.0110");
        t.edit("bingx", "USDT", |i| i.withdraw_enabled = false);
        let cases = [
            ("выгода больше двух потерь", "0.9950", "0.9983", all("6.669322", "0.2997")),
            ("меньше первой потери", "0.9980", "0.9975", all("5.157973", "1.811049")),
            ("больше первой, меньше обеих", "0.9970", "0.9970", all("5.662613", "1.306409")),
            ("две выгоды и потеря", "0.9983", "0.9990", all("6.36808", "0.600942")),
            ("выгода последняя", "0.9988", "0.9993", all("6.166005", "0.803017")),
        ];
        for (name, first, last, want) in cases {
            t.price("bingx", "USDC", "USDT", first);
            t.price("mexc", "USDC", "USDT", last);
            let way = t.way(("mexc", "USDT"), ("bingx", "USDT"));
            assert_eq!(routes(&t.cx(&way)), ["USDT→USDC на bingx | USDC | USDC→USDT на mexc"]);
            let p = t.plan(&way, "1000").await;
            assert_eq!(sums(&p), want, "{name}");
            assert!(p.costs.iter().all(|l| l.amount >= Decimal::ZERO), "{name}: затрата меньше нуля");
        }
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
        let parts = [("USDT", "600", "— | USDT | —", all("3.8252", "0.3")), ("USDC", "400", "— | USDC | USDC→USDT на bsc_dex", all("2.492485", "0.380319"))];
        for (cur, qty, route, want) in parts {
            let way = t.way(("bsc_dex", ""), ("bingx", cur));
            assert_eq!((routes(&t.cx(&way)), sums(&t.plan(&way, qty).await)), (vec![route.to_string()], want));
        }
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
        assert_eq!(routes(&t.cx(&way)), ["— | USDT | —"], "прямой путь есть — кошелёк не считается");
        assert_eq!(kept(&final_plan(&t, &way).await), "нет", "открыт — едет прямо");
        t.edit("bingx", "USDT", |i| i.withdraw_enabled = false);
        let p = final_plan(&t, &way).await;
        assert_eq!((p.qty, sums(&p)), (d("1000"), all("7.662403", "1.207597")));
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
