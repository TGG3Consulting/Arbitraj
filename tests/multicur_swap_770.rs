//! Файл: tests/multicur_swap_770.rs
//! Что проверяет: решение 770, П6.2 — обмен валют возврата на бирже: до вывода, на месте, продажей и покупкой базовой; уходит не больше денег сделки, остаток меньше
//! ордера записан; затраты считаются один раз — и пока часть едет, и после; комиссии по монетам; двое не берут одни деньги; ждущего будит событие.
//! Проверка механизма, не запись: биржа и числа составлены. Отказы — multicur_swap_fail_770.rs, обрывы — multicur_swap_break_770.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_swap,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod t533_common;

use arb::core::cash_return_parts::{Spot, put};
use arb::core::cash_return_state::{self as st, Swap, UsdtReturn};
use arb::core::cash_swap;
use arb::core::deal::Deal;
use arb::core::view::CoreEvent;
use arb::core::{Core, deal_return_cost};
use multicur_money_common::{d, deal, done, keep, lost, way};
use multicur_net_common::{ETHEREUM, big};
use multicur_swap_common::*;
use rust_decimal::Decimal;
use t533_common::v;

async fn run(core: &Core, id: &str, back: UsdtReturn) {
    keep(core, &[sold(id, back)]).await;
    cash_swap::start(core, id, &mexc());
}

fn going(core: &Core, id: &str) -> bool {
    back(core, id).swap().is_some()
}

/// 300 USDC → USDT до вывода: дальше уходит полученное, вывода ещё не просили. Затраты обмена видны в итоге сразу и второй раз не считаются, когда часть вернулась.
#[test]
fn swap_before_withdraw_costs_once() {
    big(async {
        let (core, bank) = stand("770-swap-before").await;
        bank.put("USDC", "300");
        // Справочника сетей получателя нет — вывод полученного ждёт его, и состояние между обменом и выводом видно.
        core.inner.networks.write().unwrap().remove(&v("bingx"));
        run(&core, "a1", change("USDC", "USDT", "300", "bingx", ready())).await;
        until("обмен", &core, || !going(&core, "a1")).await;
        let got = d("299.97");
        assert_eq!(
            back(&core, "a1"),
            UsdtReturn::Pending { amount: got, from: v("mexc"), to: v("bingx"), cur: Some("USDT".into()), no: None, unasked: true }
        );
        let x = of(&core, "a1");
        assert_eq!((bank.sent(), x.return_cost_usd, x.result_usd), (vec![d("300")], Some(d("0.03")), Some(d("9.97"))));
        let steps = &x.cash.as_ref().unwrap().steps;
        assert_eq!((steps.len(), steps[0].cost, steps[0].swap.as_ref().unwrap().got), (1, d("0.03"), got));
        // Часть доехала: 1 USDT — комиссия вывода.
        let mut x = x;
        let there = deal_return_cost::Relayed { sent: got, credited: got - Decimal::ONE, fee_usd: None, fee_note: None };
        put(&mut x, there.done(got, mexc(), v("bingx")));
        deal_return_cost::apply(&mut x);
        assert_eq!((x.return_cost_usd, x.result_usd), (Some(d("1.03")), Some(d("8.97"))));
        assert!(x.cash.as_ref().unwrap().steps.is_empty(), "затраты шага — уже в части");
        let Some(UsdtReturn::Done { cost, swaps, .. }) = &x.usdt_return else { panic!("{:?}", x.usdt_return) };
        assert_eq!((*cost, swaps.len()), (Some(d("1.03")), 1));
        // Ещё раз то же — ничего не прибавляет.
        assert_eq!(deal_return_cost::apply(&mut x), Decimal::ZERO);
    });
}

/// Обмен на месте: часть вернулась, остаток меньше шага записан; больше денег сделки не ушло.
#[test]
fn swap_in_place_records_the_rest() {
    big(async {
        let (core, bank) = stand("770-swap-place").await;
        pairs(&core, "mexc", vec![rules("1", "5")]);
        bank.put("USDC", "5000");
        run(&core, "a1", change("USDC", "USDT", "100.4", "mexc", ready())).await;
        until("обмен", &core, || !going(&core, "a1")).await;
        let UsdtReturn::Done { credited, cost, swaps, rest, cur, .. } = back(&core, "a1") else { panic!() };
        assert_eq!((bank.sent(), credited, cost, cur.as_deref()), (vec![d("100")], d("99.99"), Some(d("0.01")), Some("USDT")));
        assert_eq!((rest, swaps[0].given, swaps[0].rest), (Some(("USDC".to_string(), d("0.4"))), d("100"), Some(d("0.4"))));
        assert_eq!(of(&core, "a1").result_usd, Some(d("9.99")));
    });
}

/// USDT → USDC — покупка базовой: сумма с комиссией не выше денег сделки, чужие 5000 на счёте не тронуты.
#[test]
fn never_more_than_deal() {
    big(async {
        for fee in [None, Some("USDT")] {
            let (core, bank) = stand(&format!("770-swap-buy-{fee:?}")).await;
            bank.put("USDT", "5000");
            {
                let mut s = bank.st();
                s.asks = vec![("1.0001", "60"), ("1.0002", "10000")];
                s.fee = (d("0.001"), fee);
            }
            run(&core, "a1", change("USDT", "USDC", "100", "bingx", ready())).await;
            until("обмен", &core, || !going(&core, "a1")).await;
            let left = bank.st().free["USDT"];
            assert!(left >= d("4900") && left < d("4900.3"), "{fee:?}: ушло {}", d("5000") - left);
            let UsdtReturn::Pending { amount, cur, .. } = back(&core, "a1") else { panic!() };
            assert_eq!((amount, cur.as_deref()), (bank.st().free["USDC"], Some("USDC")), "{fee:?}: дальше — ровно полученное");
        }
    });
}

/// Комиссия продажи — в отдаваемой валюте: вместе с ней уходит не больше денег сделки.
#[test]
fn fee_in_the_given_currency_fits_the_deal() {
    big(async {
        let (core, bank) = stand("770-swap-fee-give").await;
        bank.put("USDC", "5000");
        bank.st().fee = (d("0.001"), Some("USDC"));
        run(&core, "a1", change("USDC", "USDT", "100", "mexc", ready())).await;
        until("обмен", &core, || !going(&core, "a1")).await;
        let left = bank.st().free["USDC"];
        assert!(left >= d("4900") && left < d("4900.2"), "ушло {}", d("5000") - left);
        let UsdtReturn::Done { swaps, rest, .. } = back(&core, "a1") else { panic!() };
        assert_eq!((swaps[0].given, rest), (d("5000") - left, Some(("USDC".to_string(), left - d("4900")))));
    });
}

/// Ордер исполнился частично, следующий — на остаток; прошлая комиссия третьей монетой, которой нет цены, обмен не держит, а итог помечен.
#[test]
fn part_fill_goes_on_and_unknown_fee_is_marked() {
    big(async {
        let (core, bank) = stand("770-swap-part").await;
        bank.put("USDC", "300");
        bank.st().fee = (d("0.0001"), Some("ZZZ"));
        bank.act(&[Act::Part("100"), Act::Part("0")]);
        run(&core, "a1", change("USDC", "USDT", "300", "mexc", ready())).await;
        until("обмен", &core, || !going(&core, "a1")).await;
        assert_eq!(bank.sent(), [d("300"), d("200"), d("200")], "часть, ноль, остаток");
        let UsdtReturn::Done { credited, .. } = back(&core, "a1") else { panic!() };
        assert_eq!(credited, d("299.97"));
        assert!(!of(&core, "a1").uncounted.is_empty());
    });
}

/// Две сделки меняют USDC на mexc, а на счёте — на полторы: первая берёт своё, вторая — только то, что не её; пришли деньги — доменяла.
#[test]
fn two_swaps_do_not_share_money() {
    big(async {
        let (core, bank) = stand("770-swap-two").await;
        bank.put("USDC", "150");
        keep(&core, &[sold("1a", change("USDC", "USDT", "100", "bingx", ready())), sold("2b", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "2b", &mexc());
        cash_swap::start(&core, "1a", &mexc());
        until("первая", &core, || !going(&core, "1a")).await;
        until("вторая ждёт", &core, || matches!(step(&core, "2b"), Swap::Ready { why: Some(w) } if w.contains("свободно"))).await;
        assert_eq!(bank.sent().iter().sum::<Decimal>(), d("150"), "{:?}", bank.sent());
        bank.put("USDC", "50");
        core.inner.swaps.money(&v("mexc"), "USDC");
        until("вторая", &core, || !going(&core, "2b")).await;
        assert_eq!(bank.sent().iter().sum::<Decimal>(), d("200"));
    });
}

/// Три обмена сразу: два — одной валюты, третий встречный. Каждый меняет своё, чужих денег никто не берёт.
#[test]
fn three_swaps_at_once() {
    big(async {
        let (core, bank) = stand("770-swap-three").await;
        bank.put("USDC", "200");
        bank.put("USDT", "50");
        let deals = [("1a", "USDC", "USDT", "100"), ("2b", "USDC", "USDT", "100"), ("3c", "USDT", "USDC", "50")];
        keep(&core, &deals.map(|(id, give, take, sum)| sold(id, change(give, take, sum, "bingx", ready())))).await;
        for (id, ..) in deals {
            cash_swap::start(&core, id, &mexc());
        }
        for (id, ..) in deals {
            until(id, &core, || !going(&core, id)).await;
        }
        assert_eq!(bank.sent().len(), 3, "{:?}", bank.sent());
        let got = |id: &str| back(&core, id).amount();
        assert_eq!((got("1a"), got("2b")), (d("99.99"), d("99.99")));
        assert!(got("3c") > d("49") && got("3c") < d("50"), "{}", got("3c"));
        let free = |cur: &str| bank.st().free[cur];
        let (usdt, usdc) = (free("USDT"), free("USDC"));
        assert!(usdt >= got("1a") + got("2b") && usdc == got("3c"), "{usdt} {usdc}");
    });
}

/// На счёте на копейку меньше, чем у обеих: никто никого не ждёт.
#[test]
fn short_balance_does_not_deadlock() {
    big(async {
        let (core, bank) = stand("770-swap-short").await;
        bank.put("USDC", "199.9");
        keep(&core, &[sold("1a", change("USDC", "USDT", "100", "bingx", ready())), sold("2b", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        for id in ["1a", "2b"] {
            cash_swap::start(&core, id, &mexc());
        }
        until("обе", &core, || bank.sent().iter().sum::<Decimal>() == d("199.9")).await;
    });
}

/// Деньги на счёте — чужой сделки «не вернулись»: обмен ждёт. Та сделка их отпустила — обмен проснулся сам, без события баланса.
#[test]
fn release_by_commit_wakes_y() {
    big(async {
        let (core, bank) = stand("770-swap-wake").await;
        bank.put("USDC", "100");
        let x = deal("0x", way(Some(ETHEREUM.chain()), "bingx", "mexc"), vec![lost("mexc", "100", Some("USDC"))]);
        keep(&core, &[x]).await;
        run(&core, "a1", change("USDC", "USDT", "100", "bingx", ready())).await;
        until("ждёт", &core, || matches!(step(&core, "a1"), Swap::Ready { why: Some(_) })).await;
        a_while().await;
        assert!(bank.sent().is_empty(), "чужие деньги");
        let asked = bank.st().asked[2];
        a_while().await;
        assert_eq!(bank.st().asked[2], asked, "остаток по таймеру не спрашивают");
        st::set(&core, "0x", done("mexc", "bingx", "100"), "").await;
        until("обмен", &core, || !going(&core, "a1")).await;
        assert_eq!(bank.sent(), [d("100")]);
    });
}

/// Номер ордера — в записи сразу после ответа биржи, пока итога ещё нет; деньги держатся в обеих валютах.
#[test]
fn order_id_saved_at_once() {
    big(async {
        let (core, bank) = stand("770-swap-number").await;
        bank.put("USDC", "100");
        bank.act(&[Act::Hang]);
        let mut seen = core.subscribe();
        run(&core, "a1", change("USDC", "USDT", "100", "bingx", ready())).await;
        until("номер", &core, || matches!(step(&core, "a1"), Swap::Sent { order_id: Some(_), .. })).await;
        let mut stored = None;
        for _ in 0..200 {
            let all: Vec<Deal> = arb::core::persist::load(&core.inner.deps.db, "deal").await.unwrap();
            stored = all.into_iter().find(|x| x.id == "a1");
            if stored.as_ref().is_some_and(|x| serde_json::to_string(x).unwrap().contains("\"order_id\":\"n1\"")) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let x = &stored.unwrap();
        let Some(UsdtReturn::Converting { step: Swap::Sent { order_id, account, .. }, n, .. }) = &x.usdt_return else { panic!("{:?}", x.usdt_return) };
        assert_eq!((order_id.as_deref(), *n), (Some("n1"), 1));
        // На экран, в живой поток и выгрузки отпечаток не уходит.
        assert!(serde_json::to_string(x).unwrap().contains("\"account\":"));
        assert!(!serde_json::to_string(&*st::shown(x)).unwrap().contains("\"account\":"));
        let mut told = 0;
        while let Ok(e) = seen.try_recv() {
            if let CoreEvent::Deal(x) = e {
                told += 1;
                assert!(!x.to_string().contains("\"account\":"), "{x}");
            }
        }
        assert!(told > 1);
        // Отпечаток счёта не печатается и сам в запись не попадает.
        assert_eq!(format!("{:?}", account.as_ref().unwrap()), "Account(…)");
        assert!(!serde_json::to_string(x).unwrap().contains("счёт-1"));
        for (cur, sum) in [("USDC", "100"), ("USDT", "99.99")] {
            assert_eq!(arb::core::cash_return_hold::held(&core, &v("mexc"), None, cur).amount, d(sum), "{cur}");
        }
        bank.open();
        until("обмен", &core, || !going(&core, "a1")).await;
        assert_eq!(bank.sent().len(), 1);
    });
}

/// Один обмен — одна задача: сколько раз ни начинай, ордер и ID одни, а пока ордер идёт, его никто не ищет. Части нет или она не меняется — ничего. Обмен закончен —
/// место свободно: следующий обмен той же части начинается.
#[test]
fn one_part_has_one_task() {
    big(async {
        let (core, bank) = stand("770-swap-once").await;
        bank.put("USDC", "1000");
        bank.act(&[Act::Hang]);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready())), sold("a2", lost("mexc", "5", None))]).await;
        for _ in 0..5 {
            cash_swap::start(&core, "a1", &mexc());
        }
        cash_swap::start(&core, "a2", &mexc());
        cash_swap::start(&core, "нет", &mexc());
        cash_swap::start(&core, "a1", &Spot { at: v("mexc"), no: Some(2) });
        until("ордер", &core, || bank.sent().len() == 1).await;
        a_while().await;
        assert_eq!(bank.count(), (1, 1, 0), "вторая задача спросила бы биржу об ордере");
        bank.open();
        until("обмен", &core, || !going(&core, "a1")).await;
        a_while().await;
        assert_eq!((bank.sent(), bank.st().ids), (vec![d("100")], 1));
        run(&core, "a1", change("USDC", "USDT", "30", "bingx", ready())).await;
        until("следующий обмен", &core, || !going(&core, "a1")).await;
        assert_eq!((bank.sent(), bank.st().ids), (vec![d("100"), d("30")], 2));
    });
}
