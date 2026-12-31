//! Файл: tests/multicur_route_770.rs
//! Что проверяет: решение 770, П4.2 — выбор валюты возврата до сделки: причина по каждой валюте (К6), монета Base у бирж с двумя валютами (С7), промежуточные
//! монеты кошелька (К9), минимумы бирж, контекст и отсев в валюте сети (О14), возврат не в каждой сделке (М3), докупка, замок обмена до П7.5, просадка.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_cases_common.

mod multicur_cases_common;
#[path = "multicur_cases_common/route.rs"]
mod route;
mod t533_common;

use arb::core::costs::{self, Calc, Live, Source};
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::{self, Goes, SwapPlan};
use arb::core::deal_group::DealGroup;
use arb::core::dirctx::DirCtx;
use arb::core::dry::Mode;
use arb::core::precheck::replan_sized;
use arb::core::precheck_fast::Want;
use arb::core::profit::{Verdict, decide};
use arb::core::sieve::{self, Sieve};
use arb::core::size::Fail;
use arb::core::types::*;
use arb::core::{buy_replan, candidates, cash_route, coin_ride, drawdown_pending, ledger, refit};
use arb::settings::scope::Scope;
use multicur_cases_common::{Asked, BASE, BSC, Desk, Fee, X, big, cost, d};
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
    t.price("mexc", "USDC", "USDT", "0.9981");
    t.price("base_dex", X, "USDC", "1.0110");
    let way = t.way(("mexc", "USDT"), ("base_dex", ""));
    (t, way)
}

/// Д8: биржа ↔ биржа, покупка к USDC, продажа к USDT: годятся обе валюты возврата.
async fn d08(name: &str) -> Desk {
    let t = Desk::new(name, BSC, "USDT", &["USDT", "USDC"]).await;
    t.price("mexc", X, "USDC", "1");
    t.price("mexc", "USDC", "USDT", "0.9981");
    t.price("bingx", X, "USDT", "1.0110");
    t.price("bingx", "USDC", "USDT", "0.9993");
    t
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

/// Отсев при двух маршрутах вычитает меньшую из комиссий вывода: иначе верхняя граница прибыли вышла бы ниже настоящей. Прямой возврат платит свою.
#[test]
fn sieve_takes_cheapest_withdraw() {
    big(async {
        let t = d08("route-cheap").await;
        t.edit("bingx", "USDT", |i| i.withdraw_fee = Some(d("1")));
        let cx = t.cx(&t.way(("mexc", "USDC"), ("bingx", "USDT")));
        assert_eq!((routes(&cx).len(), cx.usdt_b.unwrap().withdraw_fee), (2, Some(d("0.2997"))));
        let (t, way) = pair("route-own").await;
        t.edit("bingx", "USDT", |i| i.withdraw_fee = Some(d("1")));
        assert_eq!(t.cx(&way).usdt_b.unwrap().withdraw_fee, Some(d("1")));
        assert_eq!(cost(&t.plan(&way, "1000").await, CostKind::UsdtReturn), d("1"));
    });
}

/// Прямой маршрут есть: путь через кошелёк DEX не считается никогда, а обмен на бирже — только когда замок снимут (П7.5).
#[test]
fn straight_route_is_not_pushed_out() {
    big(async {
        let t = Desk::new("route-keep", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        for (cur, price) in [("USDT", "1.0100"), ("USDC", "1.0110")] {
            t.price("bingx", X, cur, price);
        }
        t.price("bingx", "USDC", "USDT", "0.9992");
        let mut all = vec![];
        // Прямой, обмен на бирже и кошелёк: каждый — единственный на своём стенде.
        all.extend(t.cx(&t.way(("bsc_dex", ""), ("bingx", "USDT"))).cash.unwrap().all);
        let both = t.cx(&t.way(("bsc_dex", ""), ("bingx", "USDC"))).cash.unwrap().all;
        assert_eq!(both.len(), 2, "прямого нет — считаются оба");
        all.extend(both);
        let told = |locked| cash_route::keep(all.clone(), locked).iter().map(route::told).collect::<Vec<_>>();
        assert_eq!(told(true), ["— | USDT | —"]);
        assert_eq!(told(false), ["— | USDT | —", "USDC→USDT на bingx | USDT | —"]);
        assert_eq!(cash_route::keep(all[1..].to_vec(), true).len(), 2);
    });
}

/// О5: обычная сделка DEX → биржа со списком валют и промежуточной USDC спрашивает у DEX ровно то же, что без списка; у бирж пары обмена не смотрит.
#[test]
fn ordinary_deal_asks_nothing_new() {
    big(async {
        let mut asked = vec![];
        for list in [&["USDT", "USDC"][..], &[]] {
            let t = Desk::new(&format!("route-ask-{}", list.len()), BSC, "USDT", list).await;
            t.wallet(&["USDC"]).await;
            t.depth("1000");
            t.price("bsc_dex", X, "USDT", "1");
            t.price("bsc_dex", "USDC", "USDT", "0.9988");
            t.price("bingx", X, "USDT", "1.0100");
            t.price("bingx", "USDC", "USDT", "0.9992");
            let way = t.way(("bsc_dex", ""), ("bingx", "USDT"));
            t.asked();
            let p = planned(&t, &way).await;
            assert!(p.cash.is_none());
            asked.push(t.asked());
        }
        assert!(asked[0].iter().any(|q| q.at == "bsc_dex") && asked[0].iter().all(|q| q.coin != "USDC"));
        assert_eq!(asked[0], asked[1], "тот же порядок и те же вопросы");
    });
}

/// О5: обмен на кошельке нужен — его цена только из снимка пулов (не живой котировкой, у которой бывают внешние источники): одна на весь подбор и одна на
/// окончательный расчёт, спрошенная до котировки продажи.
#[test]
fn wallet_price_is_asked_twice_at_most() {
    big(async {
        let t = Desk::new("route-once", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDC", "1.0095");
        let way = t.way(("bsc_dex", ""), ("bingx", "USDC"));
        t.asked();
        let from = std::time::Instant::now();
        let p = planned(&t, &way).await;
        let spent = from.elapsed();
        assert_eq!(p.profit_usd.round_dp(6), d("6.860671"));
        let all = t.asked();
        let swap: Vec<_> = all.iter().filter(|q| q.at == "bsc_dex" && q.coin == "USDC").collect();
        let coin = all.iter().filter(|q| q.at == "bsc_dex" && q.coin == X).count();
        println!("@@ котировок DEX: монета {coin}, обмен {}; расчёт {spent:?}", swap.len());
        assert!(swap.iter().all(|q| q.snap), "{swap:?}");
        assert_eq!(swap.iter().map(|q| q.last).collect::<Vec<_>>(), [false, true]);
        let at = |what: &dyn Fn(&&Asked) -> bool| all.iter().position(|q| what(&q)).unwrap();
        assert!(at(&|q| q.last && q.coin == "USDC") < at(&|q| q.last && q.at == "bingx" && q.coin == X), "рядом с покупкой, до продажи");
    });
}

/// Н2: цена обмена на кошельке падает с объёмом. Подбор спрашивает её один раз — на верхний объём, весь лимит сделки в отдаваемой валюте, — и берёт её для
/// всех точек: прибыль точек не завышена. Окончательный расчёт спрашивает цену своего объёма.
#[test]
fn wide_price_never_flatters_smaller_size() {
    big(async {
        let t = Desk::new("route-slope", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.slope("0.000001");
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDC", "1.0095");
        let way = t.way(("bsc_dex", ""), ("bingx", "USDC"));
        t.sized();
        let p = planned(&t, &way).await;
        // Лимит 5000 USDT × продажа 1,02 / покупка 1 / K(USDC) 0,9990. Окончательный расчёт — на выручку по лучшей цене без комиссии: 1009,2 USDC.
        let asked: Vec<_> = t.sized().iter().map(|q| q.round_dp(6)).collect();
        assert_eq!(asked.first(), Some(&d("5105.105105")), "{asked:?}");
        assert_eq!(asked[1..], [d("1009.2")]);
        assert_eq!((p.qty, p.profit_usd.round_dp(6)), (d("1000"), d("5.843206")));
        let sized = p.size.as_ref().unwrap().profit;
        assert!(sized < p.profit_usd && sized > Decimal::ZERO, "подбор: {sized}");
    });
}

/// О3: маршрут плана — тот, чья цена вошла в прибыль, даже если стакан обмена сменился сразу после неё: второго выбора нет.
#[test]
fn plan_keeps_the_priced_route() {
    big(async {
        let t = d08("route-priced").await;
        t.depth("1000");
        let way = t.way(("mexc", "USDC"), ("bingx", "USDT"));
        t.flip("mexc", "USDC", "USDT", "1.0500");
        let p = planned(&t, &way).await;
        assert_eq!(p.profit_usd.round_dp(6), d("8.066533"), "цена — до смены стакана");
        assert_eq!(p.cash.as_ref().unwrap().route.as_deref().map(route::told).unwrap(), "— | USDT | USDT→USDC на mexc");
        // Смена была: новый расчёт едет другим путём.
        let p = planned(&t, &way).await;
        assert_eq!(p.cash.as_ref().unwrap().route.as_deref().map(route::told).unwrap(), "USDT→USDC на bingx | USDC | —");
    });
}

/// О3: план «прямо, в валюте сети» — тоже решение: контекст решения о входе других маршрутов не ищет, даже когда прямой закрылся.
#[test]
fn straight_plan_is_not_searched_again() {
    big(async {
        let (t, way) = pair("route-decided").await;
        let p = planned(&t, &way).await;
        assert!(p.cash.is_none());
        let s = &t.core.inner.deps.settings;
        let decided = || DirCtx::build_decided(&t.core, &way, p.sigma, p.transit_s, p.units_b_per_a, s, p.cash.as_deref()).unwrap();
        t.edit("mexc", "USDT", |i| i.deposit_enabled = false);
        assert_eq!(routes(&t.cx(&way)), ["USDT→USDC на bingx | USDC | USDC→USDT на mexc"], "новый план поехал бы в обход");
        let cx = decided();
        assert!(cx.cash.is_none());
        assert_eq!((cx.usdt_b.as_ref().unwrap().asset.ticker.as_str(), cx.usdt_b.as_ref().unwrap().withdraw_fee), ("USDT", Some(d("0.30"))));
        let live = Live { core: &t.core, src: None };
        let back = live.ret(&cx, d("1000")).await.unwrap();
        assert_eq!(back.iter().map(|c| c.amount).collect::<Vec<_>>(), [d("0.30")]);
    });
}

/// О4: маршруты сравниваются по полной цене: у кошелька пул лучше биржи, а вместе с газом (3 USDT) — хуже. Газ подешевел — выбор сменился.
#[test]
fn gas_counts_when_routes_compete() {
    big(async {
        let t = Desk::new("route-gas", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9989");
        t.price("bingx", X, "USDC", "1.0150");
        t.price("bingx", "USDC", "USDT", "0.9985");
        let way = t.way(("bsc_dex", ""), ("bingx", "USDC"));
        t.swap_gas("0.006");
        let p = planned(&t, &way).await;
        assert_eq!((p.profit_usd.round_dp(6), route::told(p.cash.as_ref().unwrap().route.as_ref().unwrap()).as_str()), (d("8.637795"), "USDC→USDT на bingx | USDT | —"));
        t.swap_gas("0.0001");
        let p = planned(&t, &way).await;
        assert_eq!(route::told(p.cash.as_ref().unwrap().route.as_ref().unwrap()), "— | USDC | USDC→USDT на bsc_dex");
        // Комиссия третьей монетой: 0,05 % суммы, взятые BNB по 20 вместо 500, — 12,5 USDT: биржа хуже кошелька и с дорогим газом.
        t.swap_gas("0.006");
        t.fee("bingx", Fee::Coin("BNB", "20"));
        let p = planned(&t, &way).await;
        assert_eq!(route::told(p.cash.as_ref().unwrap().route.as_ref().unwrap()), "— | USDC | USDC→USDT на bsc_dex");
    });
}

/// М2: у пулов нет пути на большой объём — это «много», а не «нельзя»: подбор находит меньший. М3: один маршрут отказал насовсем, другой — «мало»: подбор не
/// обрывается.
#[test]
fn refusals_leave_room_for_other_size() {
    big(async {
        let t = Desk::new("route-wall", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDC", "1.0095");
        t.wall("600");
        let way = t.way(("bsc_dex", ""), ("bingx", "USDC"));
        assert!(matches!(costs::evaluate(&t.core, &t.cx(&way), d("1000")).await, Err(Fail::TooLarge(_))));
        let p = planned(&t, &way).await;
        assert!(p.qty > d("500") && p.qty < d("600"), "{}", p.qty);
        t.price("bingx", "USDC", "USDT", "0.9992");
        t.edit("bingx", "USDT", |i| i.withdraw_fee = None);
        t.edit("bingx", "USDC", |i| i.withdraw_min = Some(d("500")));
        let cx = t.cx(&way);
        assert_eq!(routes(&cx), ["USDC→USDT на bingx | USDT | —", "— | USDC | USDC→USDT на bsc_dex"]);
        assert!(matches!(costs::evaluate(&t.core, &cx, d("400")).await, Err(Fail::TooSmall(_))));
        t.edit("bingx", "USDC", |i| (i.withdraw_fee, i.withdraw_min) = (None, None));
        assert!(matches!(costs::evaluate(&t.core, &t.cx(&way), d("400")).await, Err(Fail::Stop(_))));
    });
}

/// М6: биржа не назвала минимум депозита валюты возврата — не отказ, как и без списка валют, а оговорка в плане.
#[test]
fn unknown_deposit_minimum_is_told() {
    big(async {
        let (t, way) = pair("route-nomin").await;
        let why = |p: Calc| p.size.unwrap().why;
        assert!(!why(planned(&t, &way).await).contains("минимальный депозит"));
        t.edit("mexc", "USDT", |i| i.deposit_min = None);
        let text = why(planned(&t, &way).await);
        let told = "; MEXC: минимальный депозит USDT неизвестен — возврат по нему не проверен";
        assert!(text.contains(told), "{text}");
        // Быстрый пересчёт предпроверки по объёму кандидата — та же оговорка.
        let c = planned(&t, &way).await;
        let Verdict::Accept(fast) = replan_sized(&t.core, &way, None, Some(&mut Want::new(c.qty))).await else { panic!("пересчёт отказал") };
        let text = why(fast);
        assert!(text.ends_with(told) && text.contains("повторный подбор объёма не выполнялся"), "{text}");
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
        assert!(e.contains("USDT — продажа на DEX за USDT: добавьте USDT в промежуточные монеты сети (dex.intermediate_tokens)"), "{e}");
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

/// М5: справочник биржи о валюте молчит — причина называет, какая из двух бирж.
#[test]
fn silent_exchange_is_named() {
    big(async {
        let (t, way) = pair("route-silent").await;
        for (id, other) in [("mexc", "bingx"), ("bingx", "mexc")] {
            t.nets(&["USDT", "USDC", "FDUSD"]);
            for cur in ["USDT", "USDC"] {
                t.edit(id, cur, |i| i.network = "ДРУГАЯ".into());
            }
            let e = t.refused(&way);
            let text = format!("USDT — {id}: Биржа не подтвердила сеть и контракт расчётного токена");
            assert!(e.contains(&text) && !e.contains(&format!("{other}: Биржа")), "{e}");
        }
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
            t.price("mexc", "USDC", "USDT", "0.9979");
            t.price("bingx", "USDC", "USDT", "0.9992");
            let way = t.way(("mexc", "USDT"), ("bingx", "USDT"));
            if list.is_empty() {
                assert!(t.refused(&way).starts_with("биржа ↔ биржа, сеть base: USDT не принимается"));
                continue;
            }
            assert_eq!(routes(&t.cx(&way)), ["USDT→USDC на bingx | USDC | USDC→USDT на mexc"]);
            let p = t.plan(&way, "1000").await;
            assert_eq!((p.profit_usd.round_dp(6), (cost(&p, CostKind::SwapCex) + cost(&p, CostKind::UsdtReturn)).round_dp(6)), (d("4.360963"), d("1.611025")));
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
        // Продажа на DEX: по средней 1008,978 USDC, по худшей (допуск 0,5 %) — 1003,93.
        let (t, way) = d03("route-worst-dex").await;
        for (min, ok) in [("1003", true), ("1004", false)] {
            t.edit("mexc", "USDC", |i| i.deposit_min = Some(d(min)));
            costs::evaluate(&t.core, &t.cx(&way), d("1000")).await.unwrap();
            match decide(&t.core, &way, &Mode::Live).await {
                Verdict::Accept(_) => assert!(ok, "{min}"),
                Verdict::Reject { reason, .. } => assert!(!ok && reason.contains("меньше минимального депозита 1004"), "{min}: {reason}"),
            }
        }
        t.edit("mexc", "USDC", |i| i.deposit_min = None);
        t.market_with("mexc", |p| p.min_notional = Some(if p.ticker == X { d("5") } else { d("1003") }));
        costs::evaluate(&t.core, &t.cx(&way), d("1000")).await.unwrap();
        let Verdict::Reject { reason, .. } = decide(&t.core, &way, &Mode::Live).await else { panic!("по худшей цене — меньше минимума обмена") };
        assert!(reason.contains("меньше минимума ордера 1003"), "{reason}");
    });
}

/// О6: пересчёт перед ордером дал прямой возврат — прежний маршрут в снимке сделки стёрт, иначе выручка поехала бы в обход. Прямо, «возврат выключен» и запись
/// прежней сборки в сделке различимы.
#[test]
fn recount_clears_old_route() {
    big(async {
        let (t, way) = pair("route-renew").await;
        let straight = planned(&t, &way).await;
        t.edit("bingx", "USDT", |i| i.withdraw_enabled = false);
        let around = planned(&t, &way).await;
        let mut deal = ledger::open(&t.core, &way, Value::Null, Decimal::ZERO, None);
        let state = |deal: &Deal| deal.cash.as_ref().map(|c| (c.back.is_some(), c.goes));
        deal.cash = deal_cash::entry(&t.core, &way, &straight).unwrap();
        assert_eq!(state(&deal), Some((false, Some(Goes::Straight))));
        deal_cash::renew(&t.core, &mut deal, &around);
        assert_eq!(state(&deal), Some((true, Some(Goes::Route))));
        let k = deal.cash.as_ref().unwrap().k.clone();
        deal_cash::renew(&t.core, &mut deal, &straight);
        assert_eq!(state(&deal), Some((false, Some(Goes::Straight))));
        assert_eq!(deal.cash.as_ref().unwrap().k, k, "K входа прежние");
        set(&t.core, "usdt_return.mode", Scope::Global, json!("separate")).await;
        deal_cash::renew(&t.core, &mut deal, &straight);
        assert_eq!(state(&deal), Some((false, Some(Goes::Off))));
        // Сделка без снимка (списков при открытии не было), перегнанная на биржу со списком: как едет выручка — записано и у неё.
        for (mode, want) in [("per_trade", Goes::Straight), ("separate", Goes::Off)] {
            set(&t.core, "usdt_return.mode", Scope::Global, json!(mode)).await;
            let mut late = ledger::open(&t.core, &way, Value::Null, Decimal::ZERO, None);
            deal_cash::learn(&t.core, &mut late, &v("bingx"));
            assert_eq!(state(&late), Some((false, Some(want))));
        }
        let mut old = serde_json::to_value(deal.cash.as_ref().unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("goes");
        assert_eq!(serde_json::from_value::<deal_cash::DealCash>(old).unwrap().goes, None);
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
        assert_eq!(p.profit_usd.round_dp(6), d("5.961978"));
        assert!(p.cash.as_ref().unwrap().route.is_none());
        // Обмена нет, а деньги покупки — не в валюте сети: до П7.5 это не сделка.
        let why = "сделка с деньгами в USDT ещё не подключена: валюта сети — USDC (решение 770)";
        locked(&t, &way, &p, why).await;
    });
}

/// Обе пары к USDC, валюта сети USDT, обмена в маршруте нет: до П7.5 и это не сделка — предпроверка и возврат в чужой валюте ещё не сделаны.
#[test]
fn foreign_money_without_swap_is_locked() {
    big(async {
        let t = Desk::new("route-foreign", BSC, "USDC", &["USDT", "USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("bingx", X, "USDC", "1.0110");
        let way = t.way(("mexc", "USDC"), ("bingx", "USDC"));
        let p = planned(&t, &way).await;
        assert_eq!(p.cash.as_ref().unwrap().route.as_deref().map(route::told).unwrap(), "— | USDC | —");
        locked(&t, &way, &p, "сделка с деньгами в USDC ещё не подключена: валюта сети — USDT (решение 770)").await;
    });
}

/// План `p` сделкой не становится ни в одном месте: кандидат, открытие сделки, пересчёт под остаток и после срыва покупки.
async fn locked(t: &Desk, way: &Direction, p: &Calc, why: &str) {
    assert_eq!(cash_route::unready(p).as_deref(), Some(why));
    candidates::accepted(&t.core, way, p.clone(), &Mode::Live).await;
    assert!(t.core.inner.deals.lock().unwrap().is_empty(), "сделки нет");
    let row = t.core.inner.candidates.lock().unwrap()[way].clone();
    assert!(row["start"].as_str().unwrap().contains(why), "{}", row["start"]);
    let mut deal = ledger::open(&t.core, way, Value::Null, Decimal::ZERO, None);
    assert_eq!(deal_cash::open(&t.core, &mut deal, p), Err(format!("{why} — ордер не ставился")));
    assert!(deal.cash.is_none());
    assert_eq!(buy_replan::accept(Verdict::Accept(p.clone()), d("5000")).err().as_deref(), Some(why));
    assert_eq!(refit::plan(&t.core, way, d("900"), p).await.err().as_deref(), Some(why));
}

/// Пока обмен не включён (П7.5), план с обменом сделкой не становится: ни у кандидата, ни при открытии, ни при пересчёте под замком монеты.
#[test]
fn swap_is_locked_until_it_works() {
    big(async {
        let (t, way) = d03("route-lock").await;
        let p = planned(&t, &way).await;
        locked(&t, &way, &p, "обмен выручки ещё не включён: возврат требует USDC → USDT на MEXC (решение 770)").await;
        // Маршрут плана — в снимке сделки: пакет П7.5 снимет замок, и сделка поедет по нему.
        let cash = deal_cash::entry(&t.core, &way, &p).unwrap().unwrap();
        let back = cash.back.clone().unwrap();
        assert_eq!((back.cur.as_str(), &back.asset, back.net.as_str(), &back.before), ("USDC", &t.asset("USDC"), "BASE", &None));
        let swap = SwapPlan { at: v("mexc"), give: "USDC".into(), take: "USDT".into(), base: "USDC".into(), buy: false };
        assert_eq!((back.after, cash.goes), (Some(swap), Some(Goes::Route)));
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
        assert_eq!(routes(&DirCtx::build_held(&t.core, &deal).unwrap()), ["— | USDT | —"]);
        t.edit("mexc", "USDT", |i| i.deposit_enabled = false);
        t.edit("mexc", "USDC", |i| i.deposit_enabled = false);
        assert!(t.refused(&way).contains("выручку не вернуть"));
        let cx = DirCtx::build_held(&t.core, &deal).unwrap();
        assert!(cx.cash.is_none());
        assert_eq!(cx.usdt_b.unwrap().withdraw_fee, Some(d("0.30")));
    });
}

/// Докупка: фиксированная часть вывода — у первой сделки группы; со своим возвратом (решение 738) — полная. Маршруты с обменом — multicur_group_price_770.
#[test]
fn top_up_shares_fixed_fee() {
    big(async {
        let (t, way) = pair("route-ride").await;
        t.edit("bingx", "USDC", |i| i.withdraw_enabled = false);
        t.edit("bingx", "USDT", |i| i.withdraw_fee_pct = Some(d("0.001")));
        set(&t.core, "exec.top_up", Scope::Global, json!(true)).await;
        let live = Live { core: &t.core, src: None };
        let fee = async |sum: &str| live.ret(&t.cx(&way), d(sum)).await.map(|all| all.iter().map(|c| c.amount).sum::<Decimal>());
        assert_eq!(fee("1000").await.unwrap(), d("1.3"));
        assert!(matches!(fee("2").await, Err(Fail::TooSmall(_))));
        let plan = planned(&t, &way).await;
        let mut first = Deal::new("a".into(), way.clone(), serde_json::to_value(&plan).unwrap(), Decimal::ZERO);
        (first.step, first.group) = (Step::Transfer, Some(Box::new(DealGroup::new("a"))));
        first.cash = deal_cash::entry(&t.core, &way, &plan).unwrap();
        assert_eq!(first.cash.as_ref().unwrap().goes, Some(Goes::Straight));
        ledger::save(&t.core, &first).await;
        coin_ride::board(&t.core, &way, "a", Some("a".into()));
        assert_eq!(fee("1000").await.unwrap(), d("1"));
        // Возврат выключен: выручка первой остаётся на бирже — вывод у докупки свой.
        first.cash.as_mut().unwrap().goes = Some(Goes::Off);
        ledger::save(&t.core, &first).await;
        assert_eq!(fee("1000").await.unwrap(), d("1.3"));
        first.cash.as_mut().unwrap().goes = Some(Goes::Straight);
        ledger::save(&t.core, &first).await;
        // Минимум вывода — на сумме группы.
        assert_eq!(fee("2").await.unwrap(), d("0.002"));
        set(&t.core, "exec.top_up_own_return", Scope::Venue("bingx".into()), json!(true)).await;
        assert_eq!(fee("1000").await.unwrap(), d("1.3"));
    });
}

/// П5.2: плановые затраты возврата для просадки — вместе с обменом: их кладёт в сделку план, этап у статей один.
#[test]
fn pending_plan_includes_swap() {
    big(async {
        let (t, way) = d03("route-pending").await;
        let p = planned(&t, &way).await;
        let deal = Deal::new("p".into(), way, serde_json::to_value(&p).unwrap(), Decimal::ZERO);
        assert_eq!(drawdown_pending::plan_return(&deal), cost(&p, CostKind::SwapCex) + cost(&p, CostKind::TransferGas));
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
