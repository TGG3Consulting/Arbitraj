//! Файл: tests/multicur_group_770.rs
//! Что проверяет: решение 770, П7.1, часть 1 — общий возврат группы докупки: разные валюты и разные маршруты уходят своими выводами, у каждого свой носитель; куски каждой
//! части считаются отдельно и стоят в валюте сети; выручка остальных сделок записана по их K, и разница с K носителя вносится один раз; меньше минимума вывода — человеку.
//! Проверка механизма, не запись: суммы и ответы бирж составлены.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_way,multicur_swap,multicur_ledger,multicur_money,multicur_net,t533}_common, arb::core.

#[path = "multicur_way_common/both.rs"]
mod both;
mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod multicur_way_common;
mod t533_common;

use std::sync::Arc;

use arb::core::cash_return_hold::held;
use arb::core::cash_return_parts as parts;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::{Back, Goes, SwapPlan};
use arb::core::deal_group::DealGroup;
use arb::core::types::*;
use arb::core::{Core, coin_group, ledger, manual_cash};
use arb::settings::scope::Scope;
use both::{both, restart};
use multicur_ledger_common::fill;
use multicur_money_common::{d, deal, way};
use multicur_net_common::{ETHEREUM, big};
use multicur_way_common::{Say, Tills, of, until};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

const G: &str = "a1";

/// Сделка группы BingX → MEXC, продаётся за `cur`.
fn selling(id: &str) -> Deal {
    let mut x = deal(id, way(Some(ETHEREUM.chain()), "bingx", "mexc"), vec![]);
    (x.step, x.at, x.invested) = (Step::Selling, v("mexc"), d("1"));
    x.group = Some(Box::new(DealGroup::new(G)));
    x
}

/// Продано за `sum` `cur`; `change` — до продажи: K входа. Закрыта, ждёт общего возврата.
async fn close(core: &Core, id: &str, (cur, sum): (&str, &str), change: impl FnOnce(&mut Deal)) {
    let mut x = selling(id);
    // Снимок валют сделка получает при входе.
    arb::core::deal_cash::learn(core, &mut x, &v("bingx"));
    arb::core::deal_cash::learn(core, &mut x, &v("mexc"));
    change(&mut x);
    let cash = if cur == "USDT" { Cash::Base } else { Cash::Named(cur.into()) };
    arb::core::proceeds_ledger::add(core, &mut x, &v("mexc"), &cash, d(sum)).await;
    x.sells.push(fill("mexc", &x.direction.asset, cash, Side::Sell, "1", sum, &[]));
    ledger::save(core, &x).await;
    ledger::finish(core, &mut x, Step::Closed, "продано").await;
    let g = of(core, id).group.unwrap();
    assert_eq!((g.wait, g.cur.as_deref()), (Some((v("mexc"), d(sum))), Some(cur).filter(|c| *c != "USDT")), "{id}: ждёт общего возврата");
}

/// Последней сделки группы нет — общий возврат уходит.
fn go(core: &Core) {
    coin_group::dropped(core, &CoinKey::of(&selling(G).direction.asset), G);
}

fn part(core: &Core, id: &str) -> Option<UsdtReturn> {
    of(core, id).usdt_return
}

fn back(core: &Core, id: &str) -> bool {
    matches!(part(core, id), Some(UsdtReturn::Done { .. }))
}

/// Выводы: (сделка перевода, валюта, сумма), по порядку ID.
fn sent(tills: &Tills) -> Vec<(String, String, Decimal)> {
    let mut all: Vec<_> = tills.ids().into_iter().zip(tills.sent()).map(|(id, x)| (id, x.1, x.3)).collect();
    all.sort();
    all
}

fn row(id: &str, cur: &str, sum: &str) -> (String, String, Decimal) {
    (id.into(), cur.into(), d(sum))
}

/// Предел вывода валюты с MEXC.
fn limit(core: &Core, cur: &str, set: impl Fn(&mut CoinNetworkInfo)) {
    let mut all = core.inner.networks.write().unwrap();
    all.get_mut(&v("mexc")).map(Arc::make_mut).unwrap().iter_mut().filter(|i| i.asset.ticker == cur).for_each(set);
}

/// K валюты USDC на MEXC у этой сделки.
fn rate(x: &mut Deal, k: &str) {
    x.cash.as_mut().unwrap().k.iter_mut().filter(|r| r.venue == v("mexc") && r.cur == "USDC").for_each(|r| r.k = d(k));
}

/// Продано за USDT и за USDC: складывать нельзя — два вывода, у каждого свой носитель и свои сделки. Отложенные сообщения о закрытии ушли у всех, «Итог группы» — у носителей.
#[test]
fn flush_refuses_mixed() {
    big(async {
        let (core, mexc, _, tills) = both("770-g-mixed").await;
        mexc.put("USDT", "60");
        mexc.put("USDC", "50");
        coin_group::join(&core, G);
        for (id, cur, sum) in [("a1", "USDT", "60"), ("b1", "USDC", "40"), ("c1", "USDC", "10")] {
            close(&core, id, (cur, sum), |_| {}).await;
        }
        for (cur, sum) in [("USDT", "60"), ("USDC", "50")] {
            assert_eq!(held(&core, &v("mexc"), None, cur).amount, d(sum), "{cur}");
        }
        go(&core);
        until("вернулись", &core, || back(&core, "a1") && back(&core, "b1")).await;
        assert_eq!(sent(&tills), [row("a1u", "USDT", "60"), row("b1u", "USDC", "50")]);
        let (a, b, c) = (of(&core, "a1"), of(&core, "b1"), of(&core, "c1"));
        let sum = b.group.as_ref().unwrap().sum.clone().unwrap();
        assert_eq!((a.group.as_ref().unwrap().sum.is_none(), sum.deals, sum.usdt, sum.cur.as_deref()), (true, vec!["c1".to_string()], d("10"), Some("USDC")));
        assert_eq!((c.usdt_return.is_none(), c.group.as_ref().unwrap().shared_in.as_deref()), (true, Some("b1")));
        assert!(c.timeline.iter().any(|(_, t)| t.starts_with("Возврат USDC: 0 — общий возврат группы в сделке b1")), "{:?}", c.timeline);
        until("сообщения", &core, || ["a1", "b1", "c1"].iter().all(|id| of(&core, id).closed_notice.is_none())).await;
    });
}

/// Обе проданы за USDC, но по плану одна меняет её на MEXC, а другая везёт как есть: одним выводом их не вернуть.
#[test]
fn other_route_returns_by_itself() {
    big(async {
        let (core, mexc, _, tills) = both("770-g-route").await;
        mexc.put("USDC", "140");
        coin_group::join(&core, G);
        let main = arb::core::registry_chains::usdt_of(&core, Some(&ETHEREUM.chain())).unwrap();
        close(&core, "a1", ("USDC", "100"), |x| {
            let asset = Asset { ticker: "USDT".into(), chain: Some(ETHEREUM.chain()), contract: Some(main) };
            let before = SwapPlan { at: v("mexc"), give: "USDC".into(), take: "USDT".into(), base: "USDC".into(), buy: false };
            let cash = x.cash.as_mut().unwrap();
            (cash.goes, cash.back) = (Some(Goes::Route), Some(Back { cur: "USDT".into(), asset, net: "ETH".into(), before: Some(before), after: None }));
        })
        .await;
        close(&core, "b1", ("USDC", "40"), |_| {}).await;
        go(&core);
        until("вернулись", &core, || back(&core, "a1") && back(&core, "b1")).await;
        assert_eq!((sent(&tills), mexc.sent()), (vec![row("a1u", "USDT", "99.99"), row("b1u", "USDC", "40")], vec![d("100")]));
    });
}

/// K вошедших в разное время сделок разный: у носителя USDC — 0,5, у второй — 0,6. Выручка второй записана как 60, а доехало на 50: разница 10 — в затратах, один раз,
/// каким бы путём возврат ни кончился. Вместе две сделки получили ровно то, что доехало: 200 USDC по 0,5 − вложено 2.
#[test]
fn group_result_with_moved_rate() {
    big(async {
        for how in ["сразу", "кусками", "повтором", "человеком", "после перезапуска"] {
            let (mut core, mexc, bingx, tills) = both(&format!("770-g-rate-{}", how.len())).await;
            set(&core, "risk.outcome_poll_s", Scope::Global, json!(1)).await;
            set(&core, "transfer.max_time_s", Scope::Venue("bingx".into()), json!(60)).await;
            mexc.put("USDC", "200");
            match how {
                "кусками" => limit(&core, "USDC", |i| i.withdraw_max = Some(d("120"))),
                "повтором" => {
                    set(&core, "usdt.return_retry_s", Scope::Global, json!(1)).await;
                    set(&core, "usdt.return_retries_max", Scope::Global, json!(3)).await;
                    tills.say(&[Say::Poor]);
                }
                "человеком" => tills.say(&[Say::Poor]),
                "после перезапуска" => tills.st().hidden = true,
                _ => {}
            }
            coin_group::join(&core, G);
            close(&core, "a1", ("USDC", "100"), |_| {}).await;
            close(&core, "b1", ("USDC", "100"), |x| rate(x, "0.6")).await;
            go(&core);
            if how == "человеком" {
                until("отказ", &core, || matches!(part(&core, "a1"), Some(UsdtReturn::NotReturned { .. }))).await;
                assert_eq!(of(&core, "a1").return_cost_usd.unwrap_or_default(), d("0"), "возврат не кончен");
                let done = ManualAction::UsdtReturnedManually { deal_id: "a1".into(), usdt: Some("200".into()) };
                manual_cash::command(&core, &done, "тест").await.expect("своё действие").unwrap();
            }
            if how == "после перезапуска" {
                until("вывод принят", &core, || of(&core, "a1").usdt_accepted.iter().any(|a| a.clue.known())).await;
                core = restart(core, [&mexc, &bingx], &tills).await;
                tills.st().hidden = false;
            }
            until("кончился", &core, || part(&core, "a1").is_some_and(|p| p.finished())).await;
            let (a, b) = (of(&core, "a1"), of(&core, "b1"));
            assert_eq!(a.group.as_ref().unwrap().booked, Some(d("60")), "{how}");
            assert_eq!((a.return_cost_usd, a.result_usd, b.result_usd), (Some(d("10")), Some(d("39")), Some(d("59"))), "{how}");
        }
    });
}

/// K у сделок одинаковы — поправки в записи нет.
#[test]
fn equal_rates_write_nothing() {
    big(async {
        let (core, mexc, _, _) = both("770-g-equal").await;
        mexc.put("USDC", "200");
        coin_group::join(&core, G);
        close(&core, "a1", ("USDC", "100"), |_| {}).await;
        close(&core, "b1", ("USDC", "100"), |_| {}).await;
        go(&core);
        until("вернулись", &core, || back(&core, "a1")).await;
        let a = of(&core, "a1");
        assert_eq!((a.group.unwrap().booked, a.return_cost_usd), (None, Some(d("0"))));
    });
}

/// Первый кусок дошёл с комиссией 1 USDC, второй биржа отклонила: в затратах — 0,5, по K, а не 1.
#[test]
fn pieces_cost_in_net() {
    big(async {
        let (core, mexc, _, tills) = both("770-g-pieces").await;
        mexc.put("USDC", "100");
        limit(&core, "USDC", |i| i.withdraw_max = Some(d("60")));
        tills.st().fee = d("1");
        tills.say(&[Say::Take, Say::Poor]);
        coin_group::join(&core, G);
        close(&core, "a1", ("USDC", "100"), |_| {}).await;
        go(&core);
        until("отказ", &core, || matches!(part(&core, "a1"), Some(UsdtReturn::NotReturned { .. }))).await;
        let a = of(&core, "a1");
        assert_eq!((part(&core, "a1").unwrap().amount(), a.return_cost_usd), (d("50"), Some(d("0.5"))));
    });
}

/// У сделки две части в разных валютах, каждая выше максимума вывода: куски каждой считаются отдельно, обе вернулись целиком.
#[test]
fn two_parts_count_their_own_pieces() {
    big(async {
        let (core, mexc, _, tills) = both("770-g-two").await;
        for cur in ["USDT", "USDC"] {
            mexc.put(cur, "100");
            limit(&core, cur, |i| i.withdraw_max = Some(d("60")));
        }
        let mut x = selling("a1");
        for (cash, cur) in [(Cash::Base, "USDT"), (Cash::Named("USDC".into()), "USDC")] {
            arb::core::proceeds_ledger::add(&core, &mut x, &v("mexc"), &cash, d("100")).await;
            let lost = UsdtReturn::NotReturned {
                result_at_failure: None, amount: d("100"), at: v("mexc"), why: "составлено".into(), maybe_sent: Some(false), cur: Some(cur.into()), no: (cur == "USDC").then_some(2),
            };
            if cur == "USDT" { x.usdt_return = Some(lost) } else { x.usdt_return_parts.push(lost) }
        }
        x.step = Step::Closed;
        x.group.as_mut().unwrap().left = true;
        ledger::save(&core, &x).await;
        for p in parts::all(&x) {
            let deal_id = parts::key(&x, p.spot());
            manual_cash::command(&core, &ManualAction::UsdtRetry { deal_id, not_sent: None }, "тест").await.expect("своё действие").unwrap();
        }
        let all = || parts::all(&of(&core, "a1")).into_iter().cloned().collect::<Vec<_>>();
        until("вернулись", &core, || all().iter().all(|p| matches!(p, UsdtReturn::Done { .. }))).await;
        assert_eq!(all().iter().map(|p| (p.cur().unwrap().to_string(), p.amount())).collect::<Vec<_>>(), [("USDT".to_string(), d("100")), ("USDC".to_string(), d("100"))]);
        let mut went: Vec<_> = tills.sent().into_iter().map(|x| (x.1, x.3)).collect();
        went.sort();
        let row = |cur: &str| (cur.to_string(), d("50"));
        assert_eq!(went, [row("USDC"), row("USDC"), row("USDT"), row("USDT")]);
        let g = of(&core, "a1").group.unwrap();
        assert!(g.pieces.is_none() && g.other_pieces.is_empty(), "{g:?}");
    });
}

/// Кучка меньше минимума вывода: биржа отказала, человеку — её ответ, обе суммы и кнопка. Другая валюта группы едет. Справочник отстал, а биржа принимает — вывод уходит.
#[test]
fn small_rest_goes_to_the_person() {
    big(async {
        let (core, mexc, _, tills) = both("770-g-small").await;
        mexc.put("USDT", "60");
        mexc.put("USDC", "40");
        limit(&core, "USDC", |i| i.withdraw_min = Some(d("50")));
        tills.st().least.insert("USDC".into(), d("50"));
        coin_group::join(&core, G);
        close(&core, "a1", ("USDT", "60"), |_| {}).await;
        close(&core, "b1", ("USDC", "40"), |_| {}).await;
        go(&core);
        until("отказ", &core, || matches!(part(&core, "b1"), Some(UsdtReturn::NotReturned { .. })) && back(&core, "a1")).await;
        let Some(UsdtReturn::NotReturned { why, maybe_sent, .. }) = part(&core, "b1") else { unreachable!() };
        assert!(why.contains("сумма мала; 40 USDC меньше минимума вывода 50 USDC") && maybe_sent == Some(false), "{why}");
        assert_eq!((sent(&tills), held(&core, &v("mexc"), None, "USDC").amount), (vec![row("a1u", "USDT", "60")], d("40")));
        tills.st().least.clear();
        manual_cash::command(&core, &ManualAction::UsdtRetry { deal_id: "b1".into(), not_sent: None }, "тест").await.expect("своё действие").unwrap();
        until("вернулась", &core, || back(&core, "b1")).await;
        assert_eq!(tills.sent().len(), 2);
    });
}

/// Возврат в USDT ушёл, а запись носителя USDC база не приняла, и бот перезапущен: у сделок в USDC вывода не было — «мог уйти» о них не сказано, текст называет их валюту.
#[test]
fn restart_keeps_two_returns() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-g-restart").await;
        mexc.put("USDT", "60");
        mexc.put("USDC", "50");
        coin_group::join(&core, G);
        for (id, cur, sum) in [("a1", "USDT", "60"), ("b1", "USDC", "40"), ("c1", "USDC", "10")] {
            close(&core, id, (cur, sum), |_| {}).await;
        }
        let sql = "CREATE TRIGGER stop_770 BEFORE INSERT ON core_state WHEN NEW.id = 'b1' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END;";
        core.inner.deps.db.ledger().write(move |c| c.execute_batch(sql)).await.unwrap();
        go(&core);
        until("первый дома, второй стоит", &core, || back(&core, "a1") && matches!(part(&core, "b1"), Some(UsdtReturn::NotReturned { .. }))).await;
        core.inner.deals.lock().unwrap().clear();
        core.inner.deps.db.ledger().write(|c| c.execute_batch("DROP TRIGGER stop_770;")).await.unwrap();
        let core = restart(core, [&mexc, &bingx], &tills).await;
        for (id, sum) in [("b1", "40"), ("c1", "10")] {
            let Some(UsdtReturn::NotReturned { amount, why, maybe_sent, cur, .. }) = part(&core, id) else { panic!("{id}: {:?}", part(&core, id)) };
            assert_eq!((amount, maybe_sent, cur.as_deref()), (d(sum), Some(false), Some("USDC")), "{id}: {why}");
            assert!(why.contains("общий возврат USDC группы докупки не состоялся"), "{why}");
        }
        assert_eq!(sent(&tills), [row("a1u", "USDT", "60")]);
    });
}
