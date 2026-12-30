//! Файл: tests/multicur_route_770.rs
//! Что проверяет: решение 770, П4.2 — выбор валюты возврата до сделки: причина по каждой валюте (К6), монета Base у бирж с двумя валютами (С7), промежуточные
//! монеты кошелька (К9), минимумы бирж, контекст и отсев в валюте сети (О14), возврат не в каждой сделке (М3), докупка, замок обмена до П7.5, просадка.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_cases_common.

mod multicur_cases_common;
#[path = "multicur_cases_common/route.rs"]
mod route;
mod t533_common;

use std::sync::atomic::Ordering;

use arb::core::coin_key::CoinKey;
use arb::core::coin_ride::Ride;
use arb::core::costs::{self, Calc, Live, Source};
use arb::core::deal::Deal;
use arb::core::deal_cash::{self, SwapPlan};
use arb::core::dirctx::DirCtx;
use arb::core::dry::Mode;
use arb::core::profit::{Verdict, decide};
use arb::core::sieve::{self, Sieve};
use arb::core::size::Fail;
use arb::core::types::*;
use arb::core::{buy_replan, candidates, cash_route, drawdown_pending, ledger, refit};
use arb::settings::scope::Scope;
use multicur_cases_common::{BASE, BSC, Desk, X, big, cost, d};
use route::routes;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use t533_common::{set, v};

async fn planned(t: &Desk, way: &Direction) -> Calc {
    match decide(&t.core, way, &Mode::Live).await {
        Verdict::Accept(c) => c,
        Verdict::Reject { reason, .. } => panic!("{reason}"),
    }
}

/// Д3: бот Base, покупка на mexc за USDT, продажа на DEX.
async fn d03(name: &str) -> (Desk, Direction) {
    let t = Desk::new(name, BASE, "USDT", &["USDT", "USDC"]).await;
    t.depth("1000");
    t.price("mexc", X, "USDT", "1");
    t.price("mexc", "USDC", "USDT", "0.9991");
    t.price("base_dex", X, "USDC", "1.0110");
    let way = t.way(("mexc", "USDT"), ("base_dex", ""));
    (t, way)
}

/// Биржа ↔ биржа сети BSC, обе пары к USDT; обмен есть на обеих биржах.
async fn pair(name: &str) -> (Desk, Direction) {
    let t = Desk::new(name, BSC, "USDT", &["USDT", "USDC"]).await;
    t.depth("1000");
    t.price("mexc", X, "USDT", "1");
    t.price("bingx", X, "USDT", "1.0110");
    for id in ["mexc", "bingx"] {
        t.price(id, "USDC", "USDT", "0.9995");
    }
    let way = t.way(("mexc", "USDT"), ("bingx", "USDT"));
    (t, way)
}

/// О14: контекст — в валюте сети, вывод возврата приведён к ней; отсев действует и границу не занижает.
#[test]
fn d06_context_and_sieve_apply() {
    big(async {
        let t = Desk::new("d06-cx", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDC", "1.0110");
        t.edit("bingx", "USDC", |i| (i.withdraw_max, i.withdraw_fee_pct) = (Some(d("9000")), Some(d("0.001"))));
        let way = t.way(("bsc_dex", ""), ("bingx", "USDC"));
        let cx = t.cx(&way);
        assert_eq!((cx.quote, cx.usdt.ticker.as_str()), (vec!["USDT".to_string(); 2], "USDT"));
        let out = cx.usdt_b.unwrap();
        assert_eq!((out.asset.ticker.as_str(), out.network.as_str()), ("USDT", "BEP20"));
        // 0,30 USDC, минимум 5 и максимум 9000 USDC — по K 0,9990; доля от валюты не зависит.
        assert_eq!((out.withdraw_fee, out.withdraw_min, out.withdraw_max, out.withdraw_fee_pct), (Some(d("0.2997")), Some(d("4.995")), Some(d("8991")), Some(d("0.001"))));
        assert!(matches!(sieve::check(&t.core, &way).await.sieve, Sieve::Pass));
        t.price("bingx", X, "USDC", "0.9900");
        assert!(matches!(sieve::check(&t.core, &way).await.sieve, Sieve::Cut { .. }));
    });
}

/// Отсев при двух маршрутах вычитает меньшую из комиссий вывода: иначе верхняя граница прибыли вышла бы ниже настоящей.
#[test]
fn sieve_takes_cheapest_withdraw() {
    big(async {
        let (t, way) = pair("route-cheap").await;
        t.edit("bingx", "USDT", |i| i.withdraw_fee = Some(d("1")));
        let cx = t.cx(&way);
        assert_eq!(routes(&cx), ["— | USDT | —", "USDT→USDC на bingx | USDC | USDC→USDT на mexc"]);
        assert_eq!(cx.usdt_b.unwrap().withdraw_fee, Some(d("0.2997")));
        // Прямой возврат при этом платит свою комиссию, а не наименьшую: по этой цене маршруты и сравниваются.
        t.edit("bingx", "USDC", |i| i.withdraw_enabled = false);
        assert_eq!(cost(&t.plan(&way, "1000").await, CostKind::UsdtReturn), d("1"));
    });
}

/// К6: ни одна валюта не годится — направления нет, причина названа по каждой и видна в отказе кандидата. Каждая причина — своими словами.
#[test]
fn no_route_reason_is_shown() {
    big(async {
        let (t, way) = d03("route-why").await;
        let why = async || match decide(&t.core, &way, &Mode::Live).await {
            Verdict::Reject { reason, .. } => reason,
            Verdict::Accept(_) => panic!("сделки быть не должно"),
        };
        t.edit("mexc", "USDC", |i| i.deposit_enabled = false);
        let e = why().await;
        assert!(e.contains("USDC — mexc: депозит USDC в сети BASE не подтверждён"), "{e}");
        assert!(e.contains("USDT — продажа на DEX — только за валюту сети"), "{e}");
        t.edit("mexc", "USDC", |i| (i.deposit_enabled, i.updated_at) = (true, i.updated_at - chrono::Duration::hours(5)));
        assert!(why().await.contains("USDC — mexc: справочник сетей (USDC BASE) старше venue.networks_stale_s"), "{}", why().await);
        t.nets(&["USDT", "USDC"]);
        t.core.inner.market.write().unwrap().apply(arb::gateway::events::MarketEvent::Invalidated { venue: v("mexc"), ticker: "USDC".into(), address: None, cash: Cash::Base });
        t.market_with("mexc", |p| p.api_sell = p.ticker != "USDC");
        assert!(why().await.contains("обмен USDC → USDT на MEXC: торги парой USDC/USDT через API закрыты"), "{}", why().await);
        t.market_with("mexc", |p| p.online = p.ticker != "USDC");
        assert!(why().await.contains("торги парой USDC/USDT через API закрыты"));
        t.market_with("mexc", |p| p.order_block = (p.ticker == "USDC").then(|| "составлено: ордера закрыты".into()));
        assert!(why().await.contains("обмен USDC → USDT на MEXC: составлено: ордера закрыты"));
        t.market("mexc");
        set(&t.core, "venue.book_stale_ms", Scope::Venue("mexc".into()), json!(1)).await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(DirCtx::build(&t.core, &way).err().unwrap().contains("стакан USDC/USDT старше 1 мс"));
    });
}

/// С7: монета Base, биржи покупают и продают за USDT, а сеть Base принимает USDC. Без списка — отказ, как прежде; со списком деньги едут в USDC.
#[test]
fn base_coin_with_both_currencies_goes_through_usdc() {
    big(async {
        for list in [&[][..], &["USDT", "USDC"]] {
            let t = Desk::new(&format!("c7-{}", list.len()), BASE, "USDT", list).await;
            t.nets(&["USDC"]);
            t.price("mexc", X, "USDT", "1");
            t.price("bingx", X, "USDT", "1.0110");
            for id in ["mexc", "bingx"] {
                t.price(id, "USDC", "USDT", "0.9995");
            }
            let way = t.way(("mexc", "USDT"), ("bingx", "USDT"));
            if list.is_empty() {
                assert!(t.refused(&way).starts_with("биржа ↔ биржа, сеть base: USDT не принимается"));
                continue;
            }
            assert_eq!(routes(&t.cx(&way)), ["USDT→USDC на bingx | USDC | USDC→USDT на mexc"]);
            let p = t.plan(&way, "1000").await;
            assert!(p.profit_usd > d("5") && cost(&p, CostKind::SwapCex) > Decimal::ONE, "{}", p.profit_usd);
        }
    });
}

/// К9: на кошельке валюта возврата меняется, только если она — промежуточная монета сети; иначе сказано, что добавить.
#[test]
fn missing_intermediate_is_explained() {
    big(async {
        let t = Desk::new("route-mid", BSC, "USDT", &["USDT", "USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDC", "1.0095");
        let way = t.way(("bsc_dex", ""), ("bingx", "USDC"));
        let text = "обмен USDC → USDT на кошельке: добавьте USDC в промежуточные монеты сети (dex.intermediate_tokens)";
        assert!(t.refused(&way).contains(text), "{}", t.refused(&way));
        t.wallet(&["FDUSD"]).await;
        assert!(t.refused(&way).contains(text), "в списке другая монета");
        t.wallet(&["USDC"]).await;
        t.cx(&way);
    });
}

/// Меньше минимума ордера обмена, вывода или депозита — TooSmall: подбор ищет объём больше. Минимум сверяется и по худшей цене плана.
#[test]
fn below_minimum_is_too_small() {
    big(async {
        let (t, way) = d03("route-min").await;
        let refused = async |qty: &str| match costs::evaluate(&t.core, &t.cx(&way), d(qty)).await {
            Err(Fail::TooSmall(e)) => e,
            other => panic!("{:?}", other.map(|c| c.profit_usd)),
        };
        assert!(refused("5").await.starts_with("обмен USDC → USDT на MEXC: сумма "), "{}", refused("5").await);
        let (t2, way2) = pair("route-min2").await;
        t2.edit("bingx", "USDT", |i| i.withdraw_enabled = false);
        t2.edit("bingx", "USDC", |i| i.withdraw_min = Some(d("500")));
        let small = |r: Result<Calc, Fail>, text: &str| match r {
            Err(Fail::TooSmall(e)) => assert!(e.contains(text), "{e}"),
            other => panic!("{text}: {:?}", other.map(|c| c.profit_usd)),
        };
        small(costs::evaluate(&t2.core, &t2.cx(&way2), d("400")).await, "меньше минимума вывода 500");
        t2.edit("bingx", "USDC", |i| i.withdraw_min = None);
        t2.edit("mexc", "USDC", |i| i.deposit_min = Some(d("500")));
        small(costs::evaluate(&t2.core, &t2.cx(&way2), d("400")).await, "меньше минимального депозита 500");
        t2.market_with("mexc", |p| p.min_notional = Some(if p.ticker == X { d("5") } else { d("2000") }));
        small(costs::evaluate(&t2.core, &t2.cx(&way2), d("1000")).await, "меньше минимума ордера 2000");
        t2.market_with("mexc", |p| p.max_notional = (p.ticker != X).then(|| d("900")));
        assert!(matches!(costs::evaluate(&t2.core, &t2.cx(&way2), d("1000")).await, Err(Fail::TooLarge(_))));
    });
}

/// По средней цене выручка проходит минимум вывода, а по худшей цене плана — нет: сделки нет, иначе деньги застряли бы на бирже.
#[test]
fn worst_price_must_pass_minimum() {
    big(async {
        let (t, way) = pair("route-worst").await;
        t.edit("bingx", "USDC", |i| i.withdraw_enabled = false);
        t.edit("bingx", "USDT", |i| i.withdraw_min = Some(d("700")));
        t.worst("bingx", "0.9");
        assert!(planned(&t, &way).await.profit_usd > d("5"));
        t.worst("bingx", "0.5");
        match decide(&t.core, &way, &Mode::Live).await {
            Verdict::Reject { reason, .. } => assert!(reason.contains("меньше минимума вывода 700"), "{reason}"),
            Verdict::Accept(c) => panic!("{}", c.qty),
        }
    });
}

/// М3: возврат не в каждой сделке — валюту возврата не ищем, сети и обмен не проверяются, выручка остаётся на месте и считается по K.
#[test]
fn mode_off_needs_no_route() {
    big(async {
        let (t, way) = d03("route-off").await;
        t.edit("mexc", "USDC", |i| i.deposit_enabled = false);
        assert!(t.refused(&way).contains("выручку не вернуть"));
        set(&t.core, "usdt_return.mode", Scope::Global, json!("separate")).await;
        let cx = t.cx(&way);
        assert!(cx.cash.is_none() && cx.usdt_b.is_none());
        assert_eq!(cx.quote, ["USDC", "USDC"]);
        let p = planned(&t, &way).await;
        // 1008,978 − 1001 / 0,999 − газ продажи 0,01.
        assert_eq!(p.profit_usd.round_dp(2), d("6.97"));
        assert!(p.cash.as_ref().unwrap().route.is_none() && cash_route::unready(&p).is_none());
    });
}

/// Пока обмен не включён (П7.5), план с обменом сделкой не становится: ни у кандидата, ни при открытии, ни при пересчёте под замком монеты.
#[test]
fn swap_is_locked_until_it_works() {
    big(async {
        let (t, way) = d03("route-lock").await;
        let p = planned(&t, &way).await;
        let why = "обмен выручки ещё не включён: возврат требует USDC → USDT на MEXC (решение 770)";
        assert_eq!(cash_route::unready(&p).as_deref(), Some(why));
        candidates::accepted(&t.core, &way, p.clone(), &Mode::Live).await;
        assert!(t.core.inner.deals.lock().unwrap().is_empty(), "сделки нет");
        let row = t.core.inner.candidates.lock().unwrap()[&way].clone();
        assert!(row["start"].as_str().unwrap().contains(why), "{}", row["start"]);
        let mut deal = ledger::open(&t.core, &way, Value::Null, Decimal::ZERO, None);
        assert_eq!(deal_cash::open(&t.core, &mut deal, &p), Err(format!("{why} — ордер не ставился")));
        assert!(deal.cash.is_none());
        assert_eq!(buy_replan::accept(Verdict::Accept(p.clone()), d("5000")).err().as_deref(), Some(why));
        assert_eq!(refit::plan(&t.core, &way, d("900"), &p).await.err().as_deref(), Some(why));
        // Маршрут плана — в снимке сделки: пакет П7.5 снимет замок, и сделка поедет по нему.
        let cash = deal_cash::entry(&t.core, &way, &p).unwrap().unwrap();
        let back = cash.back.unwrap();
        assert_eq!((back.cur.as_str(), &back.asset, back.net.as_str(), &back.before), ("USDC", &t.asset("USDC"), "BASE", &None));
        let swap = SwapPlan { at: v("mexc"), give: "USDC".into(), take: "USDT".into(), base: "USDC".into(), buy: false };
        assert_eq!(back.after, Some(swap));
    });
}

/// Кандидат — без обмена, а при пересчёте под свободный остаток вывод валюты сети закрылся, и план стал с обменом: ордера нет.
#[test]
fn swap_after_recount_places_no_order() {
    big(async {
        let (t, way) = pair("route-recount").await;
        let p = planned(&t, &way).await;
        assert!(p.cash.is_none() && cash_route::unready(&p).is_none(), "кандидат — прямой возврат");
        let same = refit::plan(&t.core, &way, d("900"), &p).await.unwrap();
        assert!(same.spend_max <= d("900") && cash_route::unready(&same).is_none());
        t.edit("bingx", "USDT", |i| i.withdraw_enabled = false);
        let e = refit::plan(&t.core, &way, d("900"), &p).await.err().unwrap();
        assert!(e.starts_with("обмен выручки ещё не включён: возврат требует USDT → USDC на BingX, USDC → USDT на MEXC"), "{e}");
    });
}

/// Идущая сделка доводится и без годного маршрута, если её деньги — в валюте сети: возврат прежний. В чужой валюте — причина.
#[test]
fn running_deal_keeps_plain_return() {
    big(async {
        let (t, way) = pair("route-held").await;
        let deal = ledger::open(&t.core, &way, Value::Null, Decimal::ZERO, None);
        assert_eq!(routes(&DirCtx::build_held(&t.core, &deal).unwrap()).len(), 2);
        t.edit("mexc", "USDT", |i| i.deposit_enabled = false);
        t.edit("mexc", "USDC", |i| i.deposit_enabled = false);
        assert!(t.refused(&way).contains("выручку не вернуть"));
        let cx = DirCtx::build_held(&t.core, &deal).unwrap();
        assert!(cx.cash.is_none());
        assert_eq!(cx.usdt_b.unwrap().withdraw_fee, Some(d("0.30")));
    });
}

/// Докупка: фиксированная часть вывода — у первой сделки группы; со своим возвратом (решение 738) — полная. Цена обмена — на свою сумму.
#[test]
fn top_up_shares_fixed_fee() {
    big(async {
        let (t, way) = pair("route-ride").await;
        t.edit("bingx", "USDC", |i| i.withdraw_enabled = false);
        t.edit("bingx", "USDT", |i| i.withdraw_fee_pct = Some(d("0.001")));
        set(&t.core, "exec.top_up", Scope::Global, json!(true)).await;
        let ride = Ride { deal_id: "a".into(), buy_on: way.buy_on.clone(), sell_on: way.sell_on.clone(), group: Some("a".into()) };
        let cx = t.cx(&way);
        let live = Live { core: &t.core, src: None };
        let fee = async || live.ret(&cx, d("1000")).await.unwrap().iter().map(|c| c.amount).sum::<Decimal>();
        assert_eq!(fee().await, d("1.3"));
        t.core.inner.rides.lock().unwrap().insert(CoinKey::of(&way.asset), vec![ride]);
        t.core.inner.group_live.store(1, Ordering::SeqCst);
        assert_eq!(fee().await, d("1"));
        // Минимум вывода у докупки проверяется на общем возврате группы, а не здесь.
        assert_eq!(live.ret(&cx, d("2")).await.unwrap()[0].amount, d("0.002"));
        set(&t.core, "exec.top_up_own_return", Scope::Venue("bingx".into()), json!(true)).await;
        assert_eq!(fee().await, d("1.3"));
    });
}

/// П5.2: плановые затраты возврата для просадки — вместе с обменом: их кладёт в сделку план, этап у статей один.
#[test]
fn pending_plan_includes_swap() {
    big(async {
        let (t, way) = d03("route-pending").await;
        let p = planned(&t, &way).await;
        let deal = Deal::new("p".into(), way, serde_json::to_value(&p).unwrap(), Decimal::ZERO);
        assert_eq!(drawdown_pending::plan_return(&deal), cost(&p, CostKind::SwapCex) + d("0.01"));
    });
}

/// У биржи со списком и пара к основной валюте требует K, если основная — не валюта сети: 1:1 не бывает. Основная валюта площадки DEX — только валюта сети.
#[test]
fn main_currency_needs_k_too() {
    big(async {
        let (t, way) = d03("route-k").await;
        t.cx(&way);
        t.core.inner.deps.settings.set("venue.quote_k", Scope::Venue("mexc".into()), None, "тест").await.unwrap();
        for _ in 0..500 {
            if t.core.inner.cash_rates.all().get(&v("mexc")).is_none_or(|m| m.is_empty()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(t.refused(&way).starts_with("нет K для USDC на MEXC: XCOIN/USDT не пересчитать"), "{}", t.refused(&way));
        set(&t.core, "venue.quote_asset", Scope::Venue("base_dex".into()), json!("USDT")).await;
        assert_eq!(t.refused(&way), "валюта площадки base_dex (venue.quote_asset) — USDT, а не валюта сети USDC");
    });
}
