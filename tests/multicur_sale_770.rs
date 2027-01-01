//! Файл: tests/multicur_sale_770.rs
//! Что проверяет: решение 770, раздел 5.1 проекта п. 4 и 6 — DEX продаёт монету за валюту возврата, а не за валюту сети: выбор из нескольких валют продажи один
//! раз на найденном объёме, одна финальная котировка, запись плана в сделку, снимок момента решения, отказ без промежуточной монеты.
//! Числа — docs/notes/scripts/multicur_770_cases.py. Кто вызывает: cargo test. От чего зависит: tests/multicur_cases_common.

mod multicur_cases_common;
#[path = "multicur_cases_common/route.rs"]
mod route;
mod t533_common;

use arb::core::costs::Calc;
use arb::core::dry::Mode;
use arb::core::profit::{Verdict, decide};
use arb::core::types::*;
use arb::core::deal::Deal;
use arb::core::coin_key::CoinKey;
use arb::core::coin_ride::Ride;
use arb::core::precheck_fast::Opts;
use arb::core::{cash_route, deal_cash, frozen, precheck, precheck_dex_cut, precheck_sell, trade_ops};
use arb::gateway::tip_budget::{self, Gross, ProfitBudget};
use multicur_cases_common::{Asked, BASE, BSC, Desk, X, big, d};
use route::{other, routes, told};
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::set;

async fn planned(t: &Desk, way: &Direction) -> Calc {
    match decide(&t.core, way, &Mode::Live).await {
        Verdict::Accept(c) => c,
        Verdict::Reject { reason, .. } => panic!("{reason}"),
    }
}

fn kept(p: &Calc) -> String {
    p.cash.as_ref().and_then(|c| c.route.as_deref()).map_or("нет".into(), told)
}

/// Покупка за FDUSD, а ввод FDUSD закрыт: прямого возврата нет. DEX продаёт за USDT или за USDC, на бирже — обмен в FDUSD.
async fn two(name: &str, usdc: &str) -> (Desk, Direction) {
    let t = Desk::new(name, BSC, "USDT", &["USDT", "USDC", "FDUSD"]).await;
    t.wallet(&["USDC"]).await;
    t.depth("1000");
    t.price("mexc", X, "FDUSD", "1");
    t.price("mexc", "FDUSD", "USDT", "0.9975");
    t.price("mexc", "USDC", "FDUSD", "0.9995");
    t.price("bsc_dex", X, "USDT", "1.0130");
    t.price("bsc_dex", X, "USDC", usdc);
    let way = t.way(("mexc", "FDUSD"), ("bsc_dex", ""));
    t.edit("mexc", "FDUSD", |i| i.deposit_enabled = false);
    (t, way)
}

/// Подбор идёт по основной валюте, вторая считается один раз на найденном объёме; побеждает чистый итог — после обмена, а не цена продажи.
#[test]
fn best_sale_currency_wins_once() {
    big(async {
        // 1,0155 USDC по K дороже 1,0130 USDT (1,01347 против 1,01300), а после обмена в FDUSD — меньше (1,0114 против 1,0120): второй котировки нет.
        for (usdc, cur, profit) in [("1.0170", "USDC", "12.842446"), ("1.0155", "USDT", "11.895266"), ("1.0140", "USDT", "11.895266")] {
            let (t, way) = two(&format!("sale-{usdc}"), usdc).await;
            let cx = t.cx(&way);
            assert_eq!((routes(&cx), other(&cx)), (vec!["— | USDT | USDT→FDUSD на mexc".into()], vec![vec!["— | USDC | USDC→FDUSD на mexc".to_string()]]));
            t.asked();
            t.moves();
            let p = planned(&t, &way).await;
            // Сравнение газ перевода не спрашивает: по вопросу на каждый окончательный расчёт.
            assert_eq!(t.moves(), if cur == "USDC" { 2 } else { 1 });
            assert_eq!((p.qty, p.profit_usd.round_dp(6), kept(&p)), (d("1000"), d(profit), format!("— | {cur} | {cur}→FDUSD на mexc")));
            assert_eq!(p.direction, way);
            let all: Vec<Asked> = t.asked().into_iter().filter(|q| q.at == "bsc_dex" && q.coin == X).collect();
            assert!(all.iter().filter(|q| !q.snap && !q.last).all(|q| q.cur == "USDT"), "подбор — только по основной");
            assert!(all.iter().all(|q| !q.snap || q.quiet), "сравнение валют узел не ждёт");
            let snaps: Vec<&str> = all.iter().filter(|q| q.snap).map(|q| q.cur.as_str()).collect();
            assert_eq!(snaps, ["USDT", "USDC"], "каждая валюта — один снимок пулов");
            let last: Vec<_> = all.iter().filter(|q| q.last && !q.snap).collect();
            let mut order: Vec<&str> = last.iter().map(|q| q.cur.as_str()).collect();
            order.dedup();
            assert_eq!(order, if cur == "USDC" { vec!["USDT", "USDC"] } else { vec!["USDT"] }, "вторая котировка — только если победила другая");
        }
    });
}

/// У основной валюты пути продажи нет, у другой есть — направление не закрыто: сделка считается за другую.
#[test]
fn other_currency_replaces_main_without_pools() {
    big(async {
        let (t, way) = two("sale-next", "1.0170").await;
        t.no_price("bsc_dex", X, "USDT");
        let p = planned(&t, &way).await;
        assert_eq!((p.qty, p.profit_usd.round_dp(6), kept(&p)), (d("1000"), d("12.842446"), "— | USDC | USDC→FDUSD на mexc".to_string()));
        assert_eq!(p.direction, way);
        // Нет пути ни у одной — отказ, а не бесконечный перебор; в причине обе валюты.
        t.no_price("bsc_dex", X, "USDC");
        let Verdict::Reject { reason, .. } = decide(&t.core, &way, &Mode::Live).await else { panic!("пути нет ни у одной") };
        let at = |cur: &str| reason.find(&format!("пары (\"bsc_dex\", \"XCOIN\", \"{cur}\") нет")).unwrap_or_else(|| panic!("{cur}: {reason}"));
        let next = reason.find("; следующая валюта продажи, USDC: ").unwrap_or_else(|| panic!("{reason}"));
        assert!(at("USDT") < next && next < at("USDC"), "{reason}");
    });
}

/// Основная валюта отказана ранним выходом подбора «ниже порога», до сравнения валют: считается следующая. Мала прибыль и у неё — отказ с причинами обеих
/// и лучшим из двух расчётом. Одна валюта продажи — прежний отказ, второго подбора нет.
#[test]
fn poor_main_currency_yields_to_next() {
    big(async {
        let (t, way) = two("sale-early", "1.0170").await;
        set(&t.core, "size.early_exit_margin_usd", Scope::Global, json!("0")).await;
        t.price("bsc_dex", X, "USDT", "0.9900");
        let p = planned(&t, &way).await;
        assert_eq!((p.qty, p.profit_usd.round_dp(6), kept(&p)), (d("1000"), d("12.842446"), "— | USDC | USDC→FDUSD на mexc".to_string()));
        assert_eq!(p.direction, way);
        t.price("bsc_dex", X, "USDC", "0.9950");
        let Verdict::Reject { reason, best } = decide(&t.core, &way, &Mode::Live).await else { panic!("прибыли нет ни у одной") };
        let (main, next) = reason.split_once("; следующая валюта продажи, USDC: ").unwrap_or_else(|| panic!("{reason}"));
        assert!([main, next].iter().all(|x| x.contains("ранний выход подбора")), "{reason}");
        // У USDC убыток меньше: лучший расчёт — её, а не основной. Расчёт одной основной — когда пулов USDC нет.
        t.no_price("bsc_dex", X, "USDC");
        let Verdict::Reject { best: alone, .. } = decide(&t.core, &way, &Mode::Live).await else { panic!("прибыли нет") };
        assert!(best.unwrap().profit_usd > alone.unwrap().profit_usd);
        // Те же цены, но валюта продажи одна.
        let t = Desk::new("sale-early-one", BSC, "USDT", &["USDT", "USDC"]).await;
        set(&t.core, "size.early_exit_margin_usd", Scope::Global, json!("0")).await;
        t.depth("1000");
        t.price("mexc", X, "USDT", "1");
        t.price("bsc_dex", X, "USDT", "0.9900");
        let Verdict::Reject { reason, .. } = decide(&t.core, &t.way(("mexc", "USDT"), ("bsc_dex", "")), &Mode::Live).await else { panic!("прибыли нет") };
        assert!(reason.contains("ранний выход подбора") && !reason.contains("следующая валюта"), "{reason}");
    });
}

/// Подбор по основной валюте прошёл, а её окончательный расчёт отказал: план — за другую.
#[test]
fn refused_final_of_main_leaves_the_other() {
    big(async {
        let (t, way) = two("sale-final", "1.0170").await;
        t.shut("bsc_dex", X, "USDT");
        let p = planned(&t, &way).await;
        assert_eq!((p.qty, p.profit_usd.round_dp(6), kept(&p)), (d("1000"), d("12.842446"), "— | USDC | USDC→FDUSD на mexc".to_string()));
    });
}

/// Нижняя граница выручки — тоже в R: приход 998 × 1,0170 × (1 − 0,5 %) = 1009,89 USDC. Минимум ввода 1009 она проходит, 1010 — нет, и продажа идёт за USDT.
#[test]
fn lowest_proceeds_are_in_sale_currency() {
    big(async {
        for (min, cur, profit) in [("1009", "USDC", "12.842446"), ("1010", "USDT", "11.895266")] {
            let (t, way) = two(&format!("sale-low-{min}"), "1.0170").await;
            t.edit("mexc", "USDC", |i| i.deposit_min = Some(d(min)));
            let p = planned(&t, &way).await;
            assert_eq!((p.profit_usd.round_dp(6), kept(&p)), (d(profit), format!("— | {cur} | {cur}→FDUSD на mexc")));
        }
    });
}

/// Обычной сделке сравнивать нечего и после снятия замка: есть прямой возврат с продажей за валюту сети — путь через другую валюту отброшен.
#[test]
fn straight_sale_for_net_currency_compares_nothing() {
    big(async {
        let t = Desk::new("sale-straight", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.price("mexc", X, "USDT", "1");
        t.price("mexc", "USDC", "USDT", "0.9981");
        let way = t.way(("mexc", "USDT"), ("bsc_dex", ""));
        let straight = t.cx(&way).cash.unwrap().all;
        t.edit("mexc", "USDT", |i| i.deposit_enabled = false);
        let around = t.cx(&way).cash.unwrap().all;
        assert_eq!((told(&straight[0]), told(&around[0])), ("— | USDT | —".into(), "— | USDC | USDC→USDT на mexc".into()));
        for locked in [true, false] {
            let kept = cash_route::keep([straight.clone(), around.clone()].concat(), locked);
            assert_eq!(kept.iter().map(told).collect::<Vec<_>>(), ["— | USDT | —"]);
        }
    });
}

/// Пулов монеты к валюте возврата нет — отказ называет эту пару, а не продаёт за валюту сети: выручка осталась бы не в той валюте.
#[test]
fn main_currency_without_pools_is_named() {
    big(async {
        let t = Desk::new("sale-none", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDC", "1");
        t.price("bsc_dex", X, "USDT", "1.0110");
        let way = t.way(("mexc", "USDC"), ("bsc_dex", ""));
        let Verdict::Reject { reason, .. } = decide(&t.core, &way, &Mode::Live).await else { panic!("пулов X/USDC нет") };
        assert!(reason.contains("пары (\"bsc_dex\", \"XCOIN\", \"USDC\") нет") && !reason.contains("следующая валюта"), "{reason}");
    });
}

/// План с продажей за USDC сделкой не становится до П7.5, а в запись сделки кладёт валюту продажи, её адрес и K биржи покупки.
#[test]
fn sale_is_written_into_the_deal() {
    big(async {
        let (t, way) = two("sale-deal", "1.0170").await;
        let p = planned(&t, &way).await;
        let why = cash_route::unready(&p).unwrap();
        assert!(why.contains("USDC → FDUSD на MEXC"), "{why}");
        let cash = deal_cash::entry(&t.core, &way, &p).unwrap().unwrap();
        assert_eq!((cash.buy.as_str(), cash.sell.as_str(), cash.dex_out.as_ref()), ("FDUSD", "USDC", Some(&t.asset("USDC"))));
        let back = cash.back.as_ref().unwrap();
        assert_eq!((back.cur.as_str(), back.before.is_none(), back.after.as_ref().unwrap().take.as_str()), ("USDC", true, "FDUSD"));
        assert_eq!(cash.to_unit(&way.sell_on, "USDC", Decimal::ONE).unwrap(), d("0.9980"));
        // Снимок момента решения — тоже за USDC: цена та же, что в плане.
        let shot = frozen::take(&t.core, &p).await.unwrap();
        let q = shot.b.price_own(p.sell_qty).await.unwrap();
        assert_eq!((q.avg_price, q.cash), (d("1.0170"), Cash::Token(Box::new(("USDC".into(), t.asset("USDC").contract.unwrap())))));
        // Маршрут за валюту сети — записи о продаже нет.
        let (t, way) = two("sale-deal-net", "1.0140").await;
        let p = planned(&t, &way).await;
        let cash = deal_cash::entry(&t.core, &way, &p).unwrap().unwrap();
        assert_eq!((cash.sell.as_str(), cash.dex_out), ("USDT", None));
    });
}

/// Валюты нет в промежуточных монетах сети — её пулы не читаются, и причина говорит, что настроить (К9).
#[test]
fn missing_intermediate_is_named() {
    big(async {
        let t = Desk::new("sale-mid", BSC, "USDT", &["USDT", "USDC"]).await;
        t.price("mexc", X, "USDC", "1");
        t.price("bsc_dex", X, "USDC", "1.0110");
        let way = t.way(("mexc", "USDC"), ("bsc_dex", ""));
        let e = t.refused(&way);
        assert!(e.contains("USDC — продажа на DEX за USDC: добавьте USDC в промежуточные монеты сети (dex.intermediate_tokens)"), "{e}");
    });
}

/// Н1: до первой сделки площадка спрошена об обмене каждой валюты возврата из промежуточных — кошельком строки маппинга и по снимку, без живой котировки. Списка
/// валют нет — вопросов нет.
#[test]
fn return_currencies_are_warmed_before_deals() {
    big(async {
        for (list, want) in [(&["USDT", "USDC", "FDUSD"][..], vec!["USDC"]), (&[], vec![])] {
            let t = Desk::new(&format!("sale-warm-{}", list.len()), BSC, "USDT", list).await;
            t.wallet(&["USDC"]).await;
            if list.is_empty() {
                t.nets(&[]);
            }
            t.price("bsc_dex", "USDC", "USDT", "0.9988");
            t.asked();
            t.sized();
            arb::core::cash_route_warm::run(&t.core).await;
            let all = t.asked();
            assert_eq!(all.iter().map(|q| q.coin.as_str()).collect::<Vec<_>>(), want);
            assert!(all.iter().all(|q| q.at == "bsc_dex" && q.snap && !q.last));
            assert_eq!(t.sized().len(), want.len());
        }
    });
}

/// Предпроверка продажи спрашивает то, что решил план: продажа за USDC, минимум в USDC. Выход симуляции — в USDC, в план он входит по K один раз.
#[test]
fn sale_uses_its_pair_everywhere() {
    big(async {
        let (t, way) = two("sale-check", "1.0170").await;
        let p = planned(&t, &way).await;
        let usdc = Cash::Token(Box::new(("USDC".into(), t.asset("USDC").contract.unwrap())));
        let req = precheck_sell::request(&t.core, &way, &p).unwrap();
        assert_eq!((&req.cash, req.worst_price.get()), (&usdc, d("1.0170") * d("0.995")));
        assert_eq!(precheck_dex_cut::unit(&t.core, &p), "USDT");
        t.presell("1.0120");
        let c = precheck_sell::check(&t.core, &way, p.clone()).await.unwrap();
        assert_eq!(t.presold().iter().map(|x| x.cash.clone()).collect::<Vec<_>>(), [usdc]);
        let out = p.sell_qty * d("1.0120") * d("0.9980");
        assert_eq!((c.proceeds, c.profit_usd), (out, p.profit_usd + out - p.proceeds));
        assert!(c.profit_usd < p.profit_usd);
        // Продажа за валюту сети: перевода нет.
        let (t, way) = two("sale-check-net", "1.0140").await;
        let p = planned(&t, &way).await;
        let req = precheck_sell::request(&t.core, &way, &p).unwrap();
        assert_eq!((&req.cash, req.worst_price.get()), (&Cash::Base, d("1.0130") * d("0.995")));
        t.presell("1.0120");
        let c = precheck_sell::check(&t.core, &way, p.clone()).await.unwrap();
        assert_eq!(c.proceeds, p.sell_qty * d("1.0120"));
    });
}

/// Чаевые от прибыли при продаже за R: до площадки доходит тот же бюджет в валюте сети и курс входа для выхода обмена. Курса в сделке нет — бюджета нет.
#[test]
fn tips_of_a_sale_for_r_know_the_rate_of_entry() {
    big(async {
        let (t, way) = two("sale-tips", "1.0170").await;
        let p = planned(&t, &way).await;
        let mut deal = Deal::new("770-TIPS".into(), way.clone(), json!({}), p.profit_usd);
        deal.dex_account = Some(DexAccountId(t.core.inner.deps.settings.accounts().wallets()[0].id.clone()));
        deal.at = way.sell_on.clone();
        let budget = ProfitBudget {
            profit_usdt: d("10"), min_usdt: d("1"), planned_gross: Some(Gross::Sell { proceeds: d("1000"), rate: Decimal::ONE }), native_usdt: Some(d("500")),
            rate_capacity_usdt: Some(d("100")), expires: std::time::Instant::now() + std::time::Duration::from_secs(600),
        };
        let usdc = Cash::Token(Box::new(("USDC".into(), t.asset("USDC").contract.unwrap())));
        let sold = async |deal: &Deal, cash: &Cash| {
            t.core.inner.deals.lock().unwrap().insert(deal.id.clone(), deal.clone());
            let before = t.orders().len();
            let (at, coin, mut seen) = (&way.sell_on, &way.asset, None);
            let job = trade_ops::trade_as(&t.core, &deal.id, at, coin, cash, Side::Sell, d("900"), None, d("1.0170"), None, None, None, &mut seen, None, None, false);
            tip_budget::scope(Some(budget), Box::pin(job)).await.unwrap_err();
            let mut all = t.orders().split_off(before);
            assert_eq!(all.len(), 1);
            let (req, tips) = all.pop().unwrap();
            assert_eq!(&req.cash, cash);
            tips
        };
        assert!(sold(&deal, &usdc).await.is_none(), "курса в сделке нет");
        deal.cash = deal_cash::entry(&t.core, &way, &p).unwrap();
        // K на бирже после входа стал другим: курс чаевых — всё равно входа, как у выручки сделки (Т1 критика).
        set(&t.core, "venue.quote_k", Scope::Venue("mexc".into()), json!(["USDC 0.5", "FDUSD 0.9970"])).await;
        let now = || t.core.inner.cash_rates.all()[&way.buy_on]["USDC"].k;
        for _ in 0..500 {
            if now() == d("0.5") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(now(), d("0.5"));
        let shown = |b: ProfitBudget| {
            let Some(Gross::Sell { proceeds, rate }) = b.planned_gross else { panic!("{:?}", b.planned_gross) };
            (b.profit_usdt, b.min_usdt, b.native_usdt, b.rate_capacity_usdt, proceeds, rate)
        };
        let base = sold(&deal, &Cash::Base).await.expect("бюджет");
        assert_eq!(shown(base), shown(budget));
        let other = sold(&deal, &usdc).await.expect("бюджет");
        assert_eq!(shown(other), shown(budget.sold_at(d("0.9980"))));
    });
}

/// Между сигналом и ордером ввод валют возврата закрыли: предпроверка собирает маршрут заново по памяти и отказывает с причиной. Ордер ставят только после неё.
#[test]
fn closed_r_stops_before_order() {
    big(async {
        let (t, way) = two("sale-closed", "1.0170").await;
        set(&t.core, "risk.min_bnb_balance", Scope::Global, json!("0")).await;
        set(&t.core, "risk.auto_resume_check_s", Scope::Global, json!(60)).await;
        for id in ["bingx", "mexc", "bsc_dex"] {
            set(&t.core, "risk.max_errors_in_row", Scope::Venue(id.into()), json!(100)).await;
            set(&t.core, "venue.symbols_stale_s", Scope::Venue(id.into()), json!(3600)).await;
            set(&t.core, "venue.networks_poll_ms", Scope::Venue(id.into()), json!(3_600_000)).await;
        }
        t.core.inner.risk.lock().unwrap().mode = arb::core::risk::Mode::Running;
        t.presell("1.0170");
        let acc = DexAccountId(t.core.inner.deps.settings.accounts().wallets()[0].id.clone());
        let run = async || {
            let fast = Opts { networks_memory: true, ..Opts::default() };
            Box::pin(precheck::run(&t.core, &way, false, fast, Some(&acc))).await.map(|(c, ..)| kept(&c))
        };
        assert_eq!(run().await, Ok("— | USDC | USDC→FDUSD на mexc".to_string()));
        for cur in ["USDC", "USDT"] {
            t.edit("mexc", cur, |i| i.deposit_enabled = false);
        }
        let why = run().await.unwrap_err();
        assert!(why.contains("USDC"), "{why}");
    });
}

/// Прибыль плана — в валюте сети, и подпись её — та же: у бота Base основная валюта биржи — USDT, а прибыль — в USDC.
#[test]
fn cut_is_labelled_with_the_net_currency() {
    big(async {
        let t = Desk::new("sale-label", BASE, "USDT", &["USDT", "USDC"]).await;
        t.depth("1000");
        t.price("bingx", X, "USDT", "1");
        t.price("bingx", "USDC", "USDT", "0.9990");
        t.price("base_dex", X, "USDC", "1.0200");
        let way = t.way(("bingx", "USDT"), ("base_dex", ""));
        let p = t.plan(&way, "1000").await;
        assert_eq!(precheck_dex_cut::unit(&t.core, &p), "USDC");
    });
}

/// Бот сети с валютой USDC (Т3 критика): покупка за основную валюту биржи — USDT, она уже не валюта сети. Предел ордера — в USDT, а чаевые продажи за USDT
/// несут курс 1 ÷ K(USDC) — тот же, по которому считается выручка сделки.
#[test]
fn net_of_usdc_has_its_own_rates() {
    big(async {
        let t = Desk::new("sale-net-usdc", BASE, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDT"]).await;
        t.depth("1000");
        t.price("mexc", X, "USDT", "1");
        t.price("base_dex", X, "USDC", "1.0100");
        t.price("base_dex", X, "USDT", "1.0200");
        let way = t.way(("mexc", "USDT"), ("base_dex", ""));
        let p = t.plan(&way, "1000").await;
        let rate = Decimal::ONE / d("0.9980");
        assert_eq!(p.own_rate(), Ok(Some(("USDT", rate))));
        assert_eq!((p.own_order_cap(d("2000"), None), p.own_order_cap(d("2000"), Some(d("1500")))), {
            let cap = |x: Decimal| Ok(arb::core::costs_types::order_cap(x, p.own_spend_max(), p.own_spend_fee()));
            (cap(d("2000") / rate), cap(d("1500")))
        });
        assert_eq!(p.own_buy_worst().get(), d("1"));
        let mut deal = Deal::new("770-NET".into(), way.clone(), json!({}), p.profit_usd);
        deal.dex_account = Some(DexAccountId(t.core.inner.deps.settings.accounts().wallets()[0].id.clone()));
        (deal.at, deal.cash) = (way.sell_on.clone(), deal_cash::entry(&t.core, &way, &p).unwrap());
        t.core.inner.deals.lock().unwrap().insert(deal.id.clone(), deal.clone());
        let budget = ProfitBudget {
            profit_usdt: d("10"), min_usdt: d("1"), planned_gross: Some(Gross::Sell { proceeds: d("1000"), rate: Decimal::ONE }), native_usdt: Some(d("2500")),
            rate_capacity_usdt: None, expires: std::time::Instant::now() + std::time::Duration::from_secs(600),
        };
        let usdt = Cash::Token(Box::new(("USDT".into(), t.asset("USDT").contract.unwrap())));
        let mut seen = None;
        let job = trade_ops::trade_as(&t.core, &deal.id, &way.sell_on, &way.asset, &usdt, Side::Sell, d("900"), None, d("1.0200"), None, None, None, &mut seen, None, None, false);
        tip_budget::scope(Some(budget), Box::pin(job)).await.unwrap_err();
        let (req, tips) = t.orders().pop().unwrap();
        assert_eq!(req.cash, usdt);
        let Some(Gross::Sell { rate: got, .. }) = tips.expect("бюджет").planned_gross else { panic!("продажа") };
        assert_eq!(got, deal.cash.unwrap().to_unit(&way.sell_on, "USDT", Decimal::ONE).unwrap());
        assert_eq!(got.round_dp(12), rate.round_dp(12));
    });
}

/// План продаёт за USDC, а курсов у него нет: выход симуляции не переводится один к одному — отказ до покупки (судья, С3).
#[test]
fn presell_without_rates_is_refused() {
    big(async {
        let (t, way) = two("sale-bare", "1.0170").await;
        let mut p = planned(&t, &way).await;
        p.direction.sell_cash = Cash::Token(Box::new(("USDC".into(), t.asset("USDC").contract.unwrap())));
        p.cash = None;
        t.presell("1.0120");
        let why = precheck_sell::check(&t.core, &way, p).await.unwrap_err();
        assert!(why.contains("продажа за USDC: у плана нет курсов"), "{why}");
        assert_eq!(t.presold().len(), 1);
    });
}

/// Впереди нас ту же монету в тот же пул продаст идущая сделка, а симуляция считает пул до неё: выход USDC выше плана прибыли не поднимает, ниже — понижает, как обычно. Впереди никого — выход как есть.
/// Сравнивают в валюте сети: 1,0200 USDC — это 1,01796 USDT, а план — 1,0170 × 0,9980.
#[test]
fn sale_for_r_is_capped_by_the_coins_ahead() {
    big(async {
        let (t, way) = two("sale-ahead", "1.0170").await;
        set(&t.core, "exec.top_up", Scope::Global, json!(true)).await;
        let p = planned(&t, &way).await;
        let out = async |price: &str| {
            t.presell(price);
            precheck_sell::check(&t.core, &way, p.clone()).await.unwrap().proceeds
        };
        let (more, less) = (p.sell_qty * d("1.0200") * d("0.9980"), p.sell_qty * d("1.0150") * d("0.9980"));
        assert!(more > p.proceeds && less < p.proceeds);
        assert_eq!(out("1.0200").await, more);
        let mut ahead = Deal::new("770-AHEAD".into(), way.clone(), json!({}), p.profit_usd);
        (ahead.at, ahead.qty) = (way.sell_on.clone(), d("10"));
        t.core.inner.deals.lock().unwrap().insert(ahead.id.clone(), ahead.clone());
        let ride = Ride { deal_id: ahead.id.clone(), buy_on: way.buy_on.clone(), sell_on: way.sell_on.clone(), buy_cash: way.buy_cash.clone(), sell_cash: way.sell_cash.clone(), group: Some(ahead.id) };
        t.core.inner.rides.lock().unwrap().insert(CoinKey::of(&way.asset), vec![ride]);
        t.core.inner.group_live.store(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(arb::core::ride_quote::sell_ahead(&t.core, &way), Ok(d("10")));
        assert_eq!((out("1.0200").await, out("1.0150").await), (p.proceeds, less));
    });
}
