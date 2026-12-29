//! Файл: tests/ride_pair_680.rs
//! Что проверяет: решение 680 — две котировки точки докупки, посчитанные одновременно (core/ride_pair.rs together), дают то
//! же, что подряд (one_by_one):
//! 1) точка: обе котировки, их разность (marginal), вид и текст ошибки — на записанных пулах CAKE 29.10, режимы classic и
//!    graph, с коробом подбора и без, разные «монеты впереди», объёмы до неисполнимых; sell_after = прежняя формула,
//!    посчитанная отдельно;
//! 2) подбор объёма целиком через настоящий ride_quote::sell_after, по 1 и по 4 точки: объём, прибыль, границы, число расчётов;
//! 3) признак площадки quote_local: у адаптера записи — да, при включённом PancakeSwap X — нет, у биржи — нет.
//!
//! Порядок ошибок — ride_pair_order_680.rs; когда пара идёт одновременно — ride_pair_cancel_680.rs; места — ride_pair_places_680.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{ride_680_common, route_common, size_common}, arb::core::{ride_pair, ride_quote, costs_quote}, arb::gateway::cpu_budget.

mod ride_680_common;
mod route_common;
#[path = "ride_680_common/search.rs"]
mod search;
mod size_common;

use rust_decimal::Decimal;
use serde_json::json;

use arb::core::costs_quote::fetch;
use arb::core::ride_pair::{allowed, one_by_one, together};
use arb::core::ride_quote::{marginal, sell_after};
use arb::core::size::Fail;
use arb::core::types::{Quote, Side};
use arb::gateway::cpu_budget::{self, Tier};

use ride_680_common::{Places, Stand, as_point, cake, d, dex_set, plain, seen, stand};

/// Места счёта: хватает всем тестам файла сразу.
const WIDE: Places = (64, 8, 8);

type Pair = Result<(Quote, Quote), Fail>;

/// Пара котировок в одном из двух порядков.
async fn pair(st: &Stand, qty: Decimal, off: Decimal, at_once: bool) -> Pair {
    let total = Box::pin(fetch(&st.core, &st.dir, true, qty + off, None));
    let ahead = Box::pin(fetch(&st.core, &st.dir, true, off, None));
    if at_once { together(total, ahead).await } else { one_by_one(total, ahead).await }
}

/// Котировки пары и их разность — без времени расчёта.
fn view(r: &Pair, qty: Decimal, off: Decimal) -> Result<[serde_json::Value; 3], Fail> {
    let (t, a) = r.as_ref().map_err(Clone::clone)?;
    Ok([plain(t), plain(a), plain(&marginal(t, a, qty, off))])
}

/// Прежняя формула sell_after отдельно от её кода: две котировки по очереди и их разность.
async fn by_hand(st: &Stand, qty: Decimal, off: Decimal) -> Result<Quote, Fail> {
    let total = fetch(&st.core, &st.dir, true, qty + off, None).await?;
    let ahead = fetch(&st.core, &st.dir, true, off, None).await?;
    Ok(marginal(&total, &ahead, qty, off))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn point_is_the_same_in_both_orders() {
    let (mut whole, mut short) = (0, 0);
    for router in ["classic", "graph"] {
        let st = stand("point", router, WIDE).await;
        for off in ["3", "309.05", "5000", "200000", "9000000"].map(d) {
            for e in 0..8u32 {
                let qty = Decimal::from(10u64.pow(e));
                let (want, got) = (by_hand(&st, qty, off).await, as_point(sell_after(&st.core, &st.dir, qty, off)).await);
                assert_eq!(seen(&got), seen(&want), "{router}: sell_after {qty} после {off}");
                for share in [true, false] {
                    let (a, b) = if share {
                        (as_point(pair(&st, qty, off, false)).await, as_point(pair(&st, qty, off, true)).await)
                    } else {
                        (pair(&st, qty, off, false).await, pair(&st, qty, off, true).await)
                    };
                    assert_eq!(view(&a, qty, off), view(&b, qty, off), "{router}: {qty} после {off}, короб {share}");
                    match a {
                        Ok((t, a)) if marginal(&t, &a, qty, off).fillable_qty == qty => whole += 1,
                        Ok(_) | Err(Fail::TooLarge(_)) => short += 1,
                        Err(e) => panic!("{router}: {qty} после {off}: стенд не считает: {e:?}"),
                    }
                }
            }
        }
    }
    println!("исполнимых целиком {whole}, неисполнимых {short}");
    assert!(whole > 0 && short > 0, "сетка должна пересечь границу исполнимости: {whole} и {short}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whole_size_search_is_the_same() {
    let rec = size_common::Rec::load("ride-pair-680").await;
    let mut found = 0;
    for router in ["classic", "graph"] {
        let st = stand("search", router, WIDE).await;
        for (budget, off, points) in [("300", "309.05", 1), ("300", "5000", 4), ("100000", "309.05", 4)] {
            let (budget, off) = (d(budget), d(off));
            // Подбор — из кучи, как core/profit.rs: по значению он без оптимизации не помещается в поток теста (2 МиБ) в обоих
            // порядках (замер — ride_pair_stack_680.rs).
            let run = || as_point(Box::pin(search::run(&st, &rec, budget, off, points)));
            // Ярус сделки — котировки подряд (ride_pair::searching); кандидат — одновременно.
            let old = cpu_budget::scope(Tier::Deal, run()).await;
            assert!(as_point(allowed(&st.core, &st.dir)).await, "{router}: второй прогон шёл бы подряд");
            let new = run().await;
            let what = format!("{router}, бюджет {budget}, впереди {off}, точек {points}");
            let (old, new) = match (old, new) {
                (Ok(o), Ok(n)) => (o, n),
                (o, n) => {
                    assert_eq!(o.err(), n.err(), "{what}");
                    continue;
                }
            };
            found += 1;
            println!("{what}: объём {}, расчётов {}", new.choice.qty, new.choice.evals);
            assert_eq!(json!(old.choice), json!(new.choice), "{what}");
            assert_eq!(old.best.data.costs_usdt, new.best.data.costs_usdt, "{what}");
            assert_eq!(old.best.data.sell_avg, new.best.data.sell_avg, "{what}");
            assert_eq!((old.early, old.late, old.pct_moved), (new.early, new.late, new.pct_moved), "{what}");
        }
    }
    assert!(found > 0, "ни один подбор не нашёл объём — сравнивать нечего");
}

#[tokio::test]
async fn venue_says_whether_its_quote_is_local() {
    let st = stand("local", "graph", WIDE).await;
    let gw = &st.core.inner.deps.gw;
    let (dex, cex) = (gw.get(&st.dir.sell_on).await.unwrap(), gw.get(&st.dir.buy_on).await.unwrap());
    assert!(dex.quote_local(&arb::core::types::Pair::for_test(&cake(), arb::core::types::Cash::Base), Side::Sell));
    assert!(!cex.quote_local(&arb::core::types::Pair::for_test(&cake(), arb::core::types::Cash::Base), Side::Sell), "биржа — по умолчанию нет");
    dex_set(&st.p, "pancakex.trading", json!(true)).await;
    assert!(!dex.quote_local(&arb::core::types::Pair::for_test(&cake(), arb::core::types::Cash::Base), Side::Sell), "PancakeSwap X ходит наружу на каждой котировке");
}
