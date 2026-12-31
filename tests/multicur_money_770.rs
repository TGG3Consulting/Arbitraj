//! Файл: tests/multicur_money_770.rs
//! Что проверяет: решение 770, П5.1 — деньги биржи с двумя валютами: одна валюта не покрывает покупку в другой, резерв возвратов, вывод, бронь
//! и книга переводов — по своей валюте; резерв виден на экране с валютой; выручка сделки, ждущей K, зарезервирована; USDC чужого возврата не
//! продаются как монета. Одновременная работа брони, учёта и памяти денег не встаёт.
//! Проверка механизма, не запись: сделки СОСТАВЛЕНЫ, адреса денег — из записанных ответов бирж (tests/multicur_money_common two).
//! Бронь самой покупки KuCoin — src/core/cash_order_tests.rs. Одна валюта — tests/multicur_money_single_770.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod t533_common;

use arb::core::cash_return_hold::held;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::limits::Cap;
use arb::core::types::*;
use arb::core::{Core, cash_holds, cash_return_hold_view, free_cash, fund_book_core, limits, ledger, remain_others, route_funds};
use arb::gateway::fund_book::{self, Key, Step};
use arb::storage::cex_funds::Bucket;
use arb::settings::scope::Scope;
use multicur_money_common::{accepted, core, d, deal, done, group, keep, lost, pending, retrying, two, usdc, waits_k, way};
use multicur_net_common::{ETHEREUM, big};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

const DEX: &str = "ethereum_dex";

fn to(from: &str, at: &str) -> Direction {
    way(Some(ETHEREUM.chain()), from, at)
}

/// То же направление, покупка за USDC.
fn for_usdc(from: &str, at: &str) -> Direction {
    Direction { buy_cash: Cash::Named("USDC".into()), ..to(from, at) }
}

/// Резерв на площадке: (USDT, USDC).
fn both(core: &Core, at: &str) -> (Decimal, Decimal) {
    let one = |cur| held(core, &v(at), None, cur).amount;
    (one("USDT"), one("USDC"))
}

#[test]
fn usdt_balance_does_not_buy_in_usdc() {
    big(async {
        let (core, purse) = two("770-money-buy").await;
        let (a, b) = (to("bingx", "mexc"), for_usdc("bingx", "mexc"));
        purse.put("bingx", "USDT", "1000");
        let err = limits::buy_cap(&core, &b, d("700"), None).await.unwrap_err();
        assert_eq!(err, "на bingx свободно 0 USDC");
        assert_eq!(limits::buy_cap(&core, &a, d("700"), None).await.unwrap(), Cap { cap: d("700"), free: d("1000"), quote: "USDT".into(), own: d("1000") });
        // 300 USDC по K 0,5 — 150 в валюте сети: расчёт идёт в ней.
        purse.put("bingx", "USDC", "300");
        assert_eq!(limits::buy_cap(&core, &b, d("700"), None).await.unwrap(), Cap { cap: d("150"), free: d("150"), quote: "USDT".into(), own: d("300") });
        // Возврат USDT покупке за USDC не мешает; возврат USDC — мешает, и отказ говорит о USDC.
        keep(&core, &[deal("a1", to("mexc", "bingx"), vec![pending("bingx", "mexc", "900", None)])]).await;
        assert_eq!(limits::buy_free(&core, &b, None).await.unwrap().0, d("150"));
        assert_eq!(limits::buy_free(&core, &a, None).await.unwrap().0, d("100"));
        keep(&core, &[deal("a2", to("mexc", "bingx"), vec![lost("bingx", "300", Some("USDC"))])]).await;
        let err = limits::buy_cap(&core, &b, d("700"), None).await.unwrap_err();
        assert!(err.starts_with("на bingx свободно 0 USDC для покупки, хотели купить на 1400.00 USDC; на BingX сейчас 300.00 USDC"), "{err}");
        assert!(err.contains("ещё 300.00 USDC в резерве") && !err.contains("900"), "{err}");
        assert_eq!(limits::buy_free(&core, &a, None).await.unwrap().0, d("100"));
    });
}

/// Резерв — по (место, валюта): в каждом состоянии возврата, у ожидания группы и у сделки, ждущей K; часть без валюты — основная.
#[test]
fn hold_is_per_currency() {
    big(async {
        let (core, _) = two("770-money-hold").await;
        let part = |f: fn(&str, &str, &str, Option<&str>) -> UsdtReturn, cur| vec![f("mexc", "bingx", "30", cur)];
        for (i, f) in [pending as fn(&str, &str, &str, Option<&str>) -> UsdtReturn, retrying, |at, _, sum, cur| lost(at, sum, cur)].into_iter().enumerate() {
            for (cur, want) in [(None, ("30", "0")), (Some("USDT"), ("30", "0")), (Some("USDC"), ("0", "30"))] {
                keep(&core, &[deal("a1", to("bingx", "mexc"), part(f, cur))]).await;
                assert_eq!(both(&core, "mexc"), (d(want.0), d(want.1)), "состояние {i}, {cur:?}");
            }
        }
        // Вывод принят — списан из своей валюты.
        let mut sent = deal("a1", to("bingx", "mexc"), vec![pending("mexc", "bingx", "30", Some("USDC"))]);
        sent.usdt_accepted = vec![accepted("a1", "mexc", "10", "30")];
        keep(&core, &[sent]).await;
        assert_eq!(both(&core, "mexc"), (d("0"), d("20")));
        // Закончен — резерва нет.
        keep(&core, &[deal("a1", to("bingx", "mexc"), vec![done("mexc", "bingx", "30")])]).await;
        assert_eq!(both(&core, "mexc"), (d("0"), d("0")));
        // Группа и сделка, ждущая K: выручка на чужой бирже зарезервирована в обеих валютах, на бирже покупки она дома.
        let mut g = deal("a2", to("bingx", "mexc"), vec![]);
        g.group = Some(group("a2", "mexc", "5", Some("USDC")));
        let k = waits_k("a3", to("bingx", "mexc"), "mexc", &[("USDC", "70"), ("USDT", "7")]);
        let home = waits_k("a4", to("mexc", "bingx"), "mexc", &[("USDC", "400")]);
        keep(&core, &[g, k, home]).await;
        assert_eq!(both(&core, "mexc"), (d("7"), d("75")));
        // Экран: у основной валюты строка прежняя, у другой — с валютой.
        let rows: Vec<_> = cash_return_hold_view::rows(&core).into_iter().map(|r| (r.deal, r.amount, r.cur)).collect();
        assert_eq!(rows, [("a3".into(), d("7"), None), ("a2".into(), d("5"), Some("USDC".into())), ("a3".into(), d("70"), Some("USDC".to_string()))]);
    });
}

/// Бронь покупки читает из базы те же обязательства — по валюте корзины.
#[test]
fn kucoin_bucket_by_part_currency() {
    big(async {
        let (core, _) = two("770-money-bucket").await;
        keep(&core, &[
            deal("a1", to("bingx", "mexc"), vec![pending("mexc", "bingx", "30", None), lost(DEX, "9", Some("USDC"))]),
            deal("a2", to("bingx", "mexc"), vec![retrying("mexc", "bingx", "200", Some("USDC"))]),
            waits_k("a3", to("bingx", "mexc"), "mexc", &[("USDC", "70")]),
        ])
        .await;
        for (cur, want) in [("USDT", "30"), ("USDC", "270"), ("EUR", "0")] {
            let b = Bucket { venue: "mexc".into(), account: "1".into(), currency: cur.into() };
            let got = core.inner.deps.db.ledger().read(move |c| Ok(cash_holds::read(c, &b, Some("USDT")))).await.unwrap().unwrap();
            assert_eq!(got.other, d(want), "{cur}");
            assert_eq!(got.other, held(&core, &v("mexc"), None, cur).amount, "{cur}: память и база");
        }
    });
}

/// Вывод R не берёт R другой сделки; вывод монеты резервом денег не ограничен.
#[test]
fn withdraw_of_r_keeps_foreign_r() {
    big(async {
        let (core, _) = two("770-money-withdraw").await;
        keep(&core, &[
            deal("a1", to("bingx", "mexc"), vec![pending("mexc", "bingx", "30", Some("USDC"))]),
            deal("a2", to("bingx", "mexc"), vec![lost("mexc", "200", Some("USDC"))]),
            deal("a3", to("bingx", "mexc"), vec![lost("mexc", "11", None)]),
        ])
        .await;
        let kept = |id: &str, t: &str| fund_book_core::withdraw_scope(&core, id, &v("mexc"), None, t).reserved;
        assert_eq!([kept("a1u", "USDC"), kept("a2u", "USDC"), kept("a1u", "USDT"), kept("a1u", "XCOIN")], ["200", "30", "11", "0"].map(d));
    });
}

/// Две записи книги одной сделки на одной бирже: закрытая часть снимает запись только своей валюты.
#[test]
fn fund_book_two_tickers() {
    let book = |t: &str| Key { relay: "770-book".into(), venue: "mexc-770".into(), ticker: t.into() };
    let left = || ["USDT", "USDC"].map(|t| matches!(fund_book::step(&book(t)).unwrap(), Some(Step::OnWithdrawAcc { .. })));
    let put = || {
        for t in ["USDT", "USDC"] {
            fund_book::set(&book(t), |_| Some(Step::OnWithdrawAcc { amount: d("30"), op_id: "составлено".into(), at: 0 })).unwrap();
        }
    };
    let ended = |cur: Option<&str>| UsdtReturn::Manual { amount: d("30"), at: v("mexc-770"), to: v("bingx"), by: "составлено".into(), credited: None, cur: cur.map(Into::into), no: None };
    let run = |parts| {
        put();
        fund_book_core::on_saved(&deal("770-book", to("bingx", "mexc-770"), parts));
        left()
    };
    assert_eq!(run(vec![ended(Some("USDC"))]), [true, false]);
    assert_eq!(run(vec![ended(Some("USDT")), lost("mexc-770", "30", Some("USDC"))]), [false, true]);
    // Валюта в части не названа (прежняя запись): снимается всё, кроме валюты другой незаконченной части.
    assert_eq!(run(vec![ended(None), lost("mexc-770", "30", Some("USDC"))]), [false, true]);
    assert_eq!(run(vec![ended(None)]), [false, false]);
}

/// USDC — монета сделки и валюта чужого возврата на том же кошельке: чужие USDC сделке не достаются.
#[test]
fn r_on_wallet_not_sold_as_coin() {
    big(async {
        let (core, _) = two("770-money-coin").await;
        let coin = |asset: Asset| {
            let mut x = deal("c1", Direction { asset, ..to(DEX, "mexc") }, vec![]);
            (x.step, x.qty, x.at) = (arb::core::deal::Step::Selling, d("500"), v(DEX));
            x
        };
        let mine = coin(usdc(&core));
        keep(&core, &[
            deal("a1", to("bingx", DEX), vec![pending(DEX, "bingx", "300", Some("USDC"))]),
            deal("a2", to("bingx", DEX), vec![pending(DEX, "bingx", "40", None)]),
        ])
        .await;
        let other = |x: &arb::core::deal::Deal| remain_others::on_account(&core, x, &v(DEX));
        let o = other(&mine);
        assert_eq!((o.qty, o.deals.clone()), (d("300"), vec![("a1".to_string(), d("300"))]));
        assert_eq!(remain_others::own_qty(d("500"), d("700"), &o), remain_others::Own::Qty(d("400")));
        // Монета сделки — основная валюта: её чужой возврат — в основной.
        let chain = Some(ETHEREUM.chain());
        let main = core.inner.usdt_other.read().unwrap()[&ETHEREUM.chain()];
        assert_eq!(other(&coin(Asset { chain, ticker: "USDT".into(), contract: Some(main) })).qty, d("40"));
        // Тот же тикер с другим адресом — не деньги.
        let fake = Asset { contract: multicur_money_common::coin(None).contract, ..usdc(&core) };
        assert_eq!(other(&coin(fake)).qty, d("0"));
        // Кошелёк другой сделки — не этот.
        let mut far = mine.clone();
        far.dex_account = Some(DexAccountId("w2".into()));
        assert_eq!(other(&far).qty, d("0"));
    });
}

/// Список валют ядро знает с запуска задачи K, а не с первого расчёта монеты (С3 критика П4.4): ни одной монеты ещё не считали, а USDC чужого возврата —
/// уже деньги, а не монета сделки, и остаток USDC переведён через K.
#[test]
fn list_is_known_before_the_first_pass() {
    big(async {
        let (core, purse) = core(&ETHEREUM, "770-money-early", true).await;
        let chain = Some(ETHEREUM.chain());
        let quote = [(v("bingx"), "USDC".to_string().into()), (v("mexc"), "USDC".to_string().into())].into();
        let addr = arb::core::registry_build::usdt_address_in(&core.inner.networks.read().unwrap(), &quote, chain.as_ref(), "USDC").unwrap();
        core.inner.cash_addr.write().unwrap().insert((chain, "USDC".into()), addr);
        purse.put("bingx", "USDC", "300");
        keep(&core, &[deal("a1", to("bingx", "mexc"), vec![lost("mexc", "300", Some("USDC"))])]).await;
        for id in ["bingx", "mexc"] {
            for (name, x) in [("venue.quote_list", json!(["USDT", "USDC"])), ("venue.quote_k_manual", json!(true)), ("venue.quote_k", json!(["USDC 0.5"]))] {
                set(&core, name, Scope::Venue(id.into()), x).await;
            }
        }
        let mine = deal("b1", Direction { asset: usdc(&core), ..to("bingx", "mexc") }, vec![]);
        let others = || remain_others::on_account(&core, &mine, &v("mexc")).qty;
        assert_eq!(others(), d("0"), "до запуска задачи K списка в памяти нет");
        arb::core::cash_rate_job::start(&core).await;
        // Между запуском и проверкой ожиданий нет: ни задача K, ни расчёт монеты ещё не шли.
        assert_eq!(others(), d("300"));
        let got = limits::buy_cap(&core, &for_usdc("bingx", "mexc"), d("700"), None).await.unwrap();
        assert_eq!((got.cap, got.free, got.own), (d("150"), d("150"), d("300")));
    });
}

/// Бронь, учёт, резерв, память денег и события баланса идут разом: ни один порядок замков не встречает обратного.
#[test]
fn hold_and_ledger_do_not_lock_each_other() {
    let run = || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(6).thread_stack_size(16 << 20).enable_all().build().unwrap();
        rt.block_on(async {
            let (core, purse) = two("770-money-locks").await;
            purse.put("mexc", "USDC", "10");
            let work = async {
                let mut all = tokio::task::JoinSet::new();
                for n in 0..8u32 {
                    let (core, purse) = (core.clone(), purse.clone());
                    all.spawn(async move {
                        for i in 0..150u32 {
                            let (id, sum) = (format!("a{}", i % 5), (i + 1).to_string());
                            match n % 4 {
                                0 => ledger::save(&core, &deal(&id, to("bingx", "mexc"), vec![pending("mexc", "bingx", &sum, Some("USDC"))])).await,
                                1 => {
                                    purse.put("mexc", "USDC", &sum);
                                    limits::buy_free(&core, &for_usdc("mexc", "bingx"), None).await.unwrap();
                                }
                                2 => {
                                    let b = Bucket { venue: "mexc".into(), account: "1".into(), currency: "USDC".into() };
                                    core.inner.deps.db.ledger().read(move |c| Ok(cash_holds::read(c, &b, Some("USDT")))).await.unwrap().unwrap();
                                    free_cash::short(&core, &for_usdc("mexc", "bingx"));
                                }
                                _ => {
                                    cash_return_hold_view::rows(&core);
                                    route_funds::release(&v("mexc"));
                                }
                            }
                        }
                    });
                }
                while let Some(x) = all.join_next().await {
                    x.unwrap();
                }
            };
            tokio::time::timeout(std::time::Duration::from_secs(60), work).await.expect("взаимная блокировка");
        });
    };
    std::thread::Builder::new().stack_size(16 << 20).spawn(run).unwrap().join().unwrap();
}
