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
use arb::core::deal_group::{DealGroup, GroupSum};
use arb::core::deal_text::return_line;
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

/// План: выручка в USDC меняется на MEXC, домой едет USDT.
fn swapped(x: &mut Deal, main: alloy_primitives::Address) {
    let asset = Asset { ticker: "USDT".into(), chain: Some(ETHEREUM.chain()), contract: Some(main) };
    let before = SwapPlan { at: v("mexc"), give: "USDC".into(), take: "USDT".into(), base: "USDC".into(), buy: false };
    let cash = x.cash.as_mut().unwrap();
    (cash.goes, cash.back) = (Some(Goes::Route), Some(Back { cur: "USDT".into(), asset, net: "ETH".into(), before: Some(before), after: None }));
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

/// K валюты USDC на этой бирже у этой сделки.
fn rate(x: &mut Deal, at: &str, k: &str) {
    x.cash.as_mut().unwrap().k.iter_mut().filter(|r| r.venue == v(at) && r.cur == "USDC").for_each(|r| r.k = d(k));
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
        // c1 возврата не ждёт: он не её. Носители — a1 и, у USDC, b1 — скажут о закрытии вместе с затратами своего возврата, не раньше.
        let silent = |id: &str| of(&core, id).closed_notice.is_none();
        until("сообщение c1", &core, || silent("c1")).await;
        assert_eq!((silent("a1"), silent("b1")), (false, false));
        go(&core);
        until("вернулись", &core, || back(&core, "a1") && back(&core, "b1")).await;
        assert_eq!(sent(&tills), [row("a1u", "USDT", "60"), row("b1u", "USDC", "50")]);
        let (a, b, c) = (of(&core, "a1"), of(&core, "b1"), of(&core, "c1"));
        let sum = b.group.as_ref().unwrap().sum.clone().unwrap();
        assert_eq!((a.group.as_ref().unwrap().sum.is_none(), sum.deals, sum.usdt, sum.cur.as_deref()), (true, vec!["c1".to_string()], d("10"), Some("USDC")));
        assert_eq!((c.usdt_return.is_none(), c.group.as_ref().unwrap().shared_in.as_deref()), (true, Some("b1")));
        assert!(c.timeline.iter().any(|(_, t)| t.starts_with("Возврат USDC: 0 — общий возврат группы в сделке b1")), "{:?}", c.timeline);
        until("сообщения", &core, || ["a1", "b1", "c1"].iter().all(|id| of(&core, id).closed_notice.is_none())).await;
        // Выводов два — итог у носителя только своих сделок, и так и назван.
        let lines = |x: &Deal| x.group.as_ref().unwrap().lines(&x.id, x.result_usd).into_iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>();
        assert_eq!(lines(&a), ["Группа: докупка, группа a1"]);
        // K(USDC) = 0,5: выручка 20 и 5, вложено по 1.
        assert_eq!(lines(&b), ["Группа: докупка, группа a1", "Итог этих сделок: 2 сделок, 23.0 USDT (один общий возврат USDC — в этой сделке)"]);
        for (split, head) in [(true, "Итог части группы докупки a1"), (false, "Итог группы докупки a1")] {
            let mut x = b.clone();
            x.closed_notice = None;
            x.group.as_mut().unwrap().split = split;
            arb::core::group_notice::mark(&mut x);
            assert!(arb::core::group_notice::take(&mut x).unwrap().contains(head), "{split}");
        }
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
        close(&core, "a1", ("USDC", "100"), |x| swapped(x, main)).await;
        close(&core, "b1", ("USDC", "40"), |_| {}).await;
        go(&core);
        until("вернулись", &core, || back(&core, "a1") && back(&core, "b1")).await;
        assert_eq!((sent(&tills), mexc.sent()), (vec![row("a1u", "USDT", "99.99"), row("b1u", "USDC", "40")], vec![d("100")]));
    });
}

/// План обеих — продать за R (USDC), а b1 продали за валюту сети (USDT): её выручка едет своим выводом и дома меняется на USDC, у a1 всё по плану. План ни у одной не стёрт.
#[test]
fn sale_for_net_money_does_not_break_the_group() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-g-instead").await;
        mexc.put("USDC", "60");
        mexc.put("USDT", "40");
        bingx.put("USDT", "1000");
        both::book(&core, "bingx");
        coin_group::join(&core, G);
        let asset = multicur_money_common::usdc(&core);
        let plan = |x: &mut Deal| {
            let cash = x.cash.as_mut().unwrap();
            (cash.buy, cash.dex_out, cash.goes) = ("USDC".into(), Some(asset.clone()), Some(Goes::Route));
            cash.back = Some(Back { cur: "USDC".into(), asset: asset.clone(), net: "ETH".into(), before: None, after: None });
        };
        close(&core, "a1", ("USDC", "60"), plan).await;
        close(&core, "b1", ("USDT", "40"), plan).await;
        go(&core);
        until("вернулись", &core, || back(&core, "a1") && back(&core, "b1")).await;
        assert_eq!(sent(&tills), [row("a1u", "USDC", "60"), row("b1u", "USDT", "40")]);
        assert_eq!((bingx.sent().len(), mexc.sent().len()), (1, 0), "обмен — один, дома, у b1");
        assert_eq!(part(&core, "b1").unwrap().cur(), Some("USDC"));
        for id in ["a1", "b1"] {
            let cash = of(&core, id).cash.unwrap();
            assert!(cash.dex_out.is_some() && cash.back.is_some() && cash.goes == Some(Goes::Route), "{id}");
        }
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
            close(&core, "b1", ("USDC", "100"), |x| rate(x, "mexc", "0.6")).await;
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
            assert_eq!(return_line(&a).unwrap(), "−10.00 USDT (курсы других сделок группы −10.00 USDT) — в факте", "{how}");
            let told: Vec<_> = a.timeline.iter().filter(|(_, t)| t.starts_with("Общий возврат группы: ")).map(|x| x.1.as_str()).collect();
            assert_eq!(told, ["Общий возврат группы: выручка сделок b1 записана по их курсам на 60.00 USDT, по курсу этой сделки она — 50.00 USDT: разница 10.00 USDT — в затраты этой сделки"], "{how}");
            // Бот перезапущен после возврата: затраты считаются снова, но поправка вошла один раз, и сказано о ней один раз.
            let line = told[0].to_string();
            until("записано", &core, || of(&core, "a1").closed_notice.is_none()).await;
            let again = of(&restart(core, [&mexc, &bingx], &tills).await, "a1");
            assert_eq!((again.return_cost_usd, again.result_usd), (Some(d("10")), Some(d("39"))), "{how}");
            assert_eq!(again.timeline.iter().filter(|(_, t)| *t == line).count(), 1, "{how}");
        }
    });
}

/// Наоборот: у носителя K выше. Вторая записана как 50, по его K она — 60: итог вырос на 10, и человек видит плюс.
#[test]
fn lower_rate_of_others_is_a_plus() {
    big(async {
        let (core, mexc, _, _) = both("770-g-plus").await;
        mexc.put("USDC", "200");
        coin_group::join(&core, G);
        close(&core, "a1", ("USDC", "100"), |x| ["mexc", "bingx"].iter().for_each(|at| rate(x, at, "0.6"))).await;
        close(&core, "b1", ("USDC", "100"), |_| {}).await;
        go(&core);
        until("вернулись", &core, || back(&core, "a1")).await;
        let a = of(&core, "a1");
        assert_eq!((a.return_cost_usd, a.result_usd), (Some(d("-10")), Some(d("69"))));
        assert_eq!(return_line(&a).unwrap(), "+10.00 USDT (курсы других сделок группы +10.00 USDT) — в факте");
        assert!(a.timeline.iter().any(|(_, t)| t.ends_with("разница 10.00 USDT — в плюс этой сделке")), "{:?}", a.timeline);
    });
}

/// K у бирж разные, а первой у носителя стоит часть на бирже покупки: поправка берёт K биржи, где группа продаёт (0,5), а не первой части (0,52).
#[test]
fn moved_rate_is_of_the_exchange_of_the_sale() {
    big(async {
        let (core, _, _, _) = both("770-g-where").await;
        let mut x = selling("a1");
        arb::core::deal_cash::learn(&core, &mut x, &v("bingx"));
        arb::core::deal_cash::learn(&core, &mut x, &v("mexc"));
        rate(&mut x, "bingx", "0.52");
        let done = |from: &str, cost: &str| UsdtReturn::Done {
            amount: d("1"), credited: d("1"), from: v(from), to: v("bingx"), sent: None, fee_usd: None, cur: Some("USDC".into()), no: None, cost: Some(d(cost)), swaps: vec![], rest: None,
        };
        (x.usdt_return, x.usdt_return_parts) = (Some(done("bingx", "1")), vec![done("mexc", "2")]);
        let g = x.group.as_mut().unwrap();
        g.sum = Some(GroupSum { deals: vec!["b1".into()], usdt: d("100"), cur: Some("USDC".into()), ..GroupSum::default() });
        g.booked = Some(d("60"));
        assert_eq!(arb::core::deal_return_cost::known(&x), d("13"), "1 + 2 + (60 − 50)");
    });
}

/// Обмен дороже нуля, вывод — комиссия: в строке возврата они названы отдельно.
#[test]
fn swap_has_its_own_word() {
    big(async {
        let (core, mexc, _, tills) = both("770-g-words").await;
        mexc.put("USDC", "100");
        tills.st().fee = d("1");
        coin_group::join(&core, G);
        let main = arb::core::registry_chains::usdt_of(&core, Some(&ETHEREUM.chain())).unwrap();
        close(&core, "a1", ("USDC", "100"), |x| swapped(x, main)).await;
        go(&core);
        until("вернулись", &core, || back(&core, "a1")).await;
        // K(USDC) = 0,5: отдано 50, получено 99,99; вывод стоил 1.
        assert_eq!(return_line(&of(&core, "a1")).unwrap(), "+48.99 USDT (вывод: комиссия, газ и разница курсов бирж −1.00 USDT, обмен валют +49.99 USDT) — в факте");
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
            manual_cash::command(&core, &ManualAction::UsdtRetry { deal_id, not_sent: None, small: false }, "тест").await.expect("своё действие").unwrap();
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
        manual_cash::command(&core, &ManualAction::UsdtRetry { deal_id: "b1".into(), not_sent: None, small: false }, "тест").await.expect("своё действие").unwrap();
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
        // Сообщение о закрытии c1 никого не ждёт, а после него сделка пишется ещё раз: пусть это будет до отказа базы.
        until("сообщение c1", &core, || of(&core, "c1").closed_notice.is_none()).await;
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

/// База, где общий возврат в USDT начинался, а носитель о нём не записан: «мог уйти» — у сделок в USDT, у сделки в USDC — нет. Основная валюта MEXC у неё в снимке — USDC, подписи
/// нет, и причина называет USDC.
#[test]
fn started_return_is_known_by_its_currency() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-g-started").await;
        for (id, cur, shared) in [("a1", "USDT", false), ("b1", "USDT", true), ("c1", "USDC", false)] {
            let mut x = selling(id);
            arb::core::deal_cash::learn(&core, &mut x, &v("bingx"));
            arb::core::deal_cash::learn(&core, &mut x, &v("mexc"));
            let cash = x.cash.as_mut().unwrap();
            cash.main.iter_mut().filter(|(at, _)| *at == v("mexc")).for_each(|(_, main)| *main = cur.into());
            arb::core::proceeds_ledger::add(&core, &mut x, &v("mexc"), &Cash::Base, d("40")).await;
            x.sells.push(fill("mexc", &x.direction.asset, Cash::Base, Side::Sell, "1", "40", &[]));
            x.step = Step::Closed;
            let g = x.group.as_mut().unwrap();
            if shared { g.shared_in = Some("a1".into()) } else { g.wait = Some((v("mexc"), d("40"))) }
            ledger::save(&core, &x).await;
        }
        let core = restart(core, [&mexc, &bingx], &tills).await;
        for (id, maybe, text) in [("a1", true, "ушёл ли перевод"), ("b1", true, "ушёл ли перевод"), ("c1", false, "общий возврат USDC группы докупки не состоялся")] {
            let Some(UsdtReturn::NotReturned { why, maybe_sent, .. }) = part(&core, id) else { panic!("{id}: {:?}", part(&core, id)) };
            assert!(maybe_sent == Some(maybe) && why.contains(text), "{id}: {maybe_sent:?} {why}");
        }
        assert_eq!(tills.sent(), []);
    });
}

/// Запись сделки группы, как её писала прежняя сборка (c1886ed19, вид — из tests/data/multicur_770/single/group_ethereum.txt): ни валюты, ни маршрута, ни снимка валют.
fn of_previous_build(id: &str, step: &str, sum: &str, wait: &str) -> Deal {
    let coin = r#"{"bsc_contract":"0x00000000000000000000000000000000000077a0","chain":"ethereum","ticker":"XCOIN"}"#;
    let now = chrono::Utc::now().to_rfc3339();
    let text = format!(
        r#"{{"at":"mexc","buy":null,"dex_account":"w","direction":{{"asset":{coin},"buy_on":"bingx","sell_on":"mexc"}},"dust":"0","exit_misses":0,"group":{{"id":"a1"{wait}}},"id":"{id}","invested":"1","plan":{{}},"plan_profit_usd":"0","proceeds":"{sum}","provisional_usd":null,"qty":"0","relays":0,"result_usd":null,"return_usdt":false,"sells":[{{"avg_price":"{sum}","chain":null,"executor":null,"fees":[],"filled_qty":"1","finished_at":"{now}","request":{{"asset":{coin},"deal_id":"770","exit_position":true,"qty":"1","remeasure":null,"route":null,"side":"Sell","venue":"mexc","worst_price":"{sum}"}},"status":"Filled","venue_ref":"mexc-Sell-1"}}],"spent":"0","started_at":"{now}","step":"{step}","timeline":[],"transfers":[],"unsent_here":false,"unsent_retries":0,"updated_at":"{now}","usdt_return":null,"usdt_return_skip":null}}"#
    );
    serde_json::from_str(&text).unwrap()
}

/// Группу начала прежняя сборка, у новой задан список валют: одна сделка ждала общего возврата и после перезапуска вернулась по кнопке, две другие — одним общим возвратом. Едет
/// основная валюта, новых полей в записях нет, поправки K нет.
#[test]
fn group_of_previous_build_returns_as_before() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-g-previous").await;
        mexc.put("USDT", "110");
        ledger::save(&core, &of_previous_build("a1", "Closed", "60", r#","wait":["mexc","60"]"#)).await;
        let core = restart(core, [&mexc, &bingx], &tills).await;
        let Some(UsdtReturn::NotReturned { why, amount, maybe_sent, .. }) = part(&core, "a1") else { panic!("{:?}", part(&core, "a1")) };
        assert!(why.contains("общий возврат USDT группы докупки не состоялся"), "{why}");
        assert_eq!((amount, maybe_sent), (d("60"), Some(false)));
        manual_cash::command(&core, &ManualAction::UsdtRetry { deal_id: "a1".into(), not_sent: None, small: false }, "тест").await.expect("своё действие").unwrap();
        until("вернулась", &core, || back(&core, "a1")).await;
        coin_group::join(&core, G);
        for (id, sum) in [("b1", "40"), ("c1", "10")] {
            let mut x = of_previous_build(id, "Selling", sum, "");
            ledger::save(&core, &x).await;
            ledger::finish(&core, &mut x, Step::Closed, "продано").await;
            assert_eq!(json!(of(&core, id).group), json!({"id": "a1", "wait": ["mexc", sum]}), "{id}");
        }
        go(&core);
        until("вернулись", &core, || back(&core, "b1")).await;
        assert_eq!(tills.sent().into_iter().map(|x| (x.1, x.3)).collect::<Vec<_>>(), [("USDT".to_string(), d("60")), ("USDT".to_string(), d("50"))]);
        let (b, c) = (of(&core, "b1"), of(&core, "c1"));
        assert_eq!((b.cash.is_none(), c.cash.is_none()), (true, true));
        let group = json!(b.group);
        assert_eq!((&group["sum"]["deals"], &group["sum"]["usdt"], group.get("booked"), group.get("split")), (&json!(["c1"]), &json!("10"), None, None));
        assert_eq!(json!(c.group), json!({"id": "a1", "shared_in": "b1"}));
        assert_eq!(return_line(&b), None, "возврат ничего не стоил");
    });
}

/// Две группы одного направления — по одной на пару. Последняя сделка одной уводит только свою выручку: другая ждёт своих.
#[test]
fn two_groups_return_apart() {
    big(async {
        let (core, mexc, _, tills) = both("770-g-pairs").await;
        mexc.put("USDT", "60");
        mexc.put("USDC", "40");
        coin_group::join(&core, G);
        coin_group::join(&core, "b1");
        close(&core, "a1", ("USDT", "60"), |_| {}).await;
        close(&core, "b1", ("USDC", "40"), |x| x.group = Some(Box::new(DealGroup::new("b1")))).await;
        go(&core);
        until("вернулась", &core, || back(&core, "a1")).await;
        assert_eq!((sent(&tills), part(&core, "b1").is_none(), held(&core, &v("mexc"), None, "USDC").amount), (vec![row("a1u", "USDT", "60")], true, d("40")));
        coin_group::dropped(&core, &CoinKey::of(&selling(G).direction.asset), "b1");
        until("вернулась", &core, || back(&core, "b1")).await;
        assert_eq!(sent(&tills), [row("a1u", "USDT", "60"), row("b1u", "USDC", "40")]);
        for id in ["a1", "b1"] {
            assert!(of(&core, id).group.unwrap().sum.is_none(), "{id}: в возврате одна сделка");
        }
    });
}

/// Группа распалась после покупки, и сумма осталась меньше минимума ордера обмена: деньги целы, лежат на бирже и держатся за сделкой, причина — в записи части.
/// Ждёт она новых правил пары или смены ключа; уведомления и кнопки пока нет: П7.3.
#[test]
fn rest_of_a_broken_group_waits_with_a_reason() {
    big(async {
        let (core, mexc, _, tills) = both("770-g-broken").await;
        mexc.put("USDC", "2");
        coin_group::join(&core, G);
        let main = arb::core::registry_chains::usdt_of(&core, Some(&ETHEREUM.chain())).unwrap();
        close(&core, "a1", ("USDC", "2"), |x| swapped(x, main)).await;
        go(&core);
        let state = || format!("{:?}", part(&core, "a1"));
        until("причина", &core, || state().contains("2 USDC меньше минимума ордера")).await;
        let x = of(&core, "a1");
        assert!(matches!(x.usdt_return, Some(UsdtReturn::Converting { .. })), "{}", state());
        assert_eq!((tills.sent(), held(&core, &v("mexc"), None, "USDC").amount), (vec![], d("2")));
    });
}
