//! Файл: tests/multicur_state_770.rs
//! Что проверяет: решение 770, П6.1 — состояние возврата с обменом валют и части одной биржи: каждое состояние и шаг обмена переживают запись и
//! перезапуск, деньги держатся в обеих валютах, сделка не «закрыта» до конца обмена; две части одной биржи в разных валютах не трогают
//! друг друга (вывод принят, хеш вывода, ввод человека, «перевод мог уйти», ключ кнопки, занятость); прежние ID перегона узнаются как раньше,
//! новые — принадлежат сделке; метка вывода в процессе не повторяется.
//! Проверка механизма, не запись: суммы и сделки составлены. Прежнее поведение одной валюты — tests/multicur_old_db_770.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod t533_common;

use arb::core::cash_accepted::{Accepted, mark, new_attempt, sent_of, unmark};
use arb::core::cash_return_hold::held;
use arb::core::cash_return_parts::{self as parts, Spot, all, by_key, key, parse, part, put};
use arb::core::cash_return_state::converting::{Money, WaitFor};
use arb::core::cash_return_state::{Button, Swap, UsdtReturn, Why, doubt, mark_not_returned, set};
use arb::core::credit_watch::register;
use arb::core::deal::{Deal, Step};
use arb::core::cash_return_retry::fail as retry_fail;
use arb::core::ledger::finish;
use arb::core::manual_own::human_hold as hold;
use arb::core::manual_own::human_sale::HumanSale;
use arb::core::relay_owner::{is_relay, owner, relay_id, spot};
use arb::core::types::*;
use arb::core::withdraw_after::deal_key;
use arb::core::{Core, cash_return_hold_view, fund_book_cmd, deal_card, deal_closed, deal_return_cost, deposit_warm_busy, drawdown_pending, feed_hold, manual_cash, net_hold, unsettled};
use arb::gateway::fund_book::{self, Dest, Key, Sent, Step as BookStep};
use arb::gateway::pending::PendingRef;
use chrono::{DateTime, Utc};
use multicur_ledger_common::fill;
use multicur_money_common::{d, deal, done, keep, lost, pending, retrying, two, usdc, way};
use multicur_net_common::{ETHEREUM, big};
use rust_decimal::Decimal;
use t533_common::v;

fn to(from: &str, at: &str) -> Direction {
    way(Some(ETHEREUM.chain()), from, at)
}

/// Обмен 300 USDC → USDT на mexc, отдано 100, получено 99.
fn swap(step: Swap, no: Option<u32>) -> UsdtReturn {
    UsdtReturn::Converting {
        amount: d("300"), give: "USDC".into(), take: "USDT".into(), at: v("mexc"), from: v("mexc"), to: v("bingx"), cur: Some("USDT".into()), no,
        after: false, given: d("100"), got: d("99"), fee: d("0.02"), n: 2, burnt: 0, block: None, step,
    }
}

fn steps() -> Vec<Swap> {
    let at: DateTime<Utc> = "2026-12-30T10:00:00Z".parse().unwrap();
    let req = TradeRequest {
        venue: v("mexc"), asset: Asset { chain: None, ticker: "USDC".into(), contract: None }, side: Side::Sell, qty: d("200"), worst_price: OwnPx::for_test(d("0.99")),
        deal_id: "a1".into(), route: None, exit_position: false, remeasure: None, cash: Cash::Base, client_id: Some("s1".into()),
    };
    let find = PendingRef { symbol: Some("USDCUSDT".into()), client_id: Some("s1".into()), ..Default::default() };
    vec![
        Swap::Ready { why: None },
        Swap::Ready { why: Some("мало денег".into()) },
        Swap::Sent { req: Box::new(req), pending: Box::new(find), order_id: Some("77".into()), expect: d("198"), at, window_ms: Some(60_000), account: None, ask: None },
        Swap::Refused { why: "меньше минимума".into(), wait: WaitFor::Rules },
        Swap::Human { why: "исход неизвестен".into(), maybe_sent: true },
    ]
}

fn numbered(p: UsdtReturn, n: u32) -> UsdtReturn {
    let mut x = serde_json::to_value(p).unwrap();
    x["no"] = n.into();
    serde_json::from_value(x).unwrap()
}

/// Все состояния, у обмена — все шаги; без валюты и номера, с ними.
fn every() -> Vec<UsdtReturn> {
    let hand = UsdtReturn::by_hand(d("30"), &v("mexc"), v("bingx"), "человек".into(), Some(d("29")));
    let mut out = vec![pending("mexc", "bingx", "30", None), retrying("mexc", "bingx", "30", Some("USDC")), lost("mexc", "30", None), done("mexc", "bingx", "30"), hand];
    out.extend(steps().into_iter().map(|s| swap(s, None)));
    let second: Vec<_> = out.iter().cloned().map(|p| numbered(p, 2)).collect();
    out.extend(second);
    out
}

/// Состояние читается из записи тем же; поля решения 770 у одной валюты в запись не попадают.
#[test]
fn every_state_round_trips() {
    for p in every() {
        let text = serde_json::to_string(&p).unwrap();
        let back: UsdtReturn = serde_json::from_str(&text).unwrap();
        assert_eq!(back, p, "{text}");
        assert_eq!(serde_json::to_string(&back).unwrap(), text);
        assert_eq!(text.contains("\"no\""), p.spot().no.is_some(), "{text}");
    }
    assert_eq!(serde_json::to_string(&pending("mexc", "bingx", "30", None)).unwrap(), r#"{"state":"pending","amount":"30","from":"mexc","to":"bingx"}"#);
    // Разные шаги — разные состояния.
    let all = steps();
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            assert_eq!(a == b, i == j, "{a:?} {b:?}");
        }
    }
}

/// Перезапуск: из базы сделка читается с той же частью, остаётся в наборе незаконченных, и деньги держатся те же. Каждый шаг обмена.
#[test]
fn swap_survives_the_restart() {
    big(async {
        for (i, step) in steps().into_iter().enumerate() {
            let (core, _) = two(&format!("770-state-restart-{i}")).await;
            let x = deal("a1", to("bingx", "mexc"), vec![swap(step.clone(), None), numbered(pending("mexc", "bingx", "7", Some("USDT")), 2)]);
            keep(&core, &[x]).await;
            // Обмен отдаёт USDC, получает USDT: 200 не отдано; 99 получено и столько, сколько ждём от ордера.
            let wait = if matches!(step, Swap::Sent { .. }) { d("198") } else { Decimal::ZERO };
            let sums = |core: &Core| (held(core, &v("mexc"), None, "USDC").amount, held(core, &v("mexc"), None, "USDT").amount);
            assert_eq!(sums(&core), (d("200"), d("106") + wait), "{step:?}");
            let read = core.inner.deps.db.ledger().read(|c| c.query_row("SELECT body FROM core_state WHERE kind='deal' AND id='a1'", [], |r| r.get::<_, String>(0)));
            let back: Deal = serde_json::from_str(&read.await.unwrap()).unwrap();
            assert_eq!(part(&back, &Spot::from(&v("mexc"))), Some(&swap(step.clone(), None)));
            assert!(unsettled::keep(&back));
            // Память — заново из базы, как при запуске.
            core.inner.deals.lock().unwrap().clear();
            core.inner.unsettled.lock().unwrap().clear();
            arb::core::ledger_load::load(&core).await;
            let now = core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
            assert_eq!(all(&now).len(), 2, "часть потеряна");
            assert_eq!(part(&now, &Spot::from(&v("mexc"))), part(&back, &Spot::from(&v("mexc"))));
            // Вторая часть вывода не доказала — «не вернулись», её 7 USDT по-прежнему в резерве.
            assert_eq!(sums(&core), (d("200"), d("106") + wait), "{step:?}: после перезапуска");
            assert!(unsettled::ids(&core).contains(&"a1".to_string()));
        }
    });
}

/// Вывода ещё не просили (впереди был обмен): перезапуск не делает из этого «перевод мог уйти» — часть ждёт повтора в своей валюте.
#[test]
fn unasked_return_goes_on_after_the_restart() {
    big(async {
        let (core, _) = two("770-state-unasked").await;
        let UsdtReturn::Pending { amount, from, to: home, cur, no, .. } = pending("mexc", "bingx", "99", Some("USDC")) else { unreachable!() };
        let x = deal("a1", to("bingx", "mexc"), vec![UsdtReturn::Pending { amount, from, to: home, cur, no, unasked: true }, pending("ethereum_dex", "bingx", "5", None)]);
        keep(&core, &[x]).await;
        core.inner.deals.lock().unwrap().clear();
        arb::core::ledger_load::load(&core).await;
        let now = core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
        let p = part(&now, &Spot::from(&v("mexc"))).unwrap();
        assert!(p.unasked().is_some() && p.cur() == Some("USDC") && p.amount() == d("99"), "{p:?}");
        assert!(now.usdt_doubt.iter().all(|x| x.at != v("mexc")), "перевод уйти не мог");
        // Обычная прерванная часть — как раньше: могла уйти, решает человек.
        let p = part(&now, &Spot::from(&v("ethereum_dex"))).unwrap();
        assert!(p.can_press(Button::Return) && doubt::maybe_sent(p), "{p:?}");
    });
}

/// То же у двух частей одной биржи в разных валютах: после перезапуска каждая на своём месте, со своей суммой и валютой, удержаны обе.
#[test]
fn numbered_unasked_part_survives_the_restart() {
    big(async {
        let (core, _) = two("770-state-unasked-two").await;
        let unasked = |cur: &str, sum: &str, no: Option<u32>| UsdtReturn::Pending { amount: d(sum), from: v("mexc"), to: v("bingx"), cur: Some(cur.into()), no, unasked: true };
        let x = deal("a1", to("bingx", "mexc"), vec![unasked("USDC", "99", None), unasked("USDT", "40", Some(2))]);
        keep(&core, &[x]).await;
        core.inner.deals.lock().unwrap().clear();
        core.inner.unsettled.lock().unwrap().clear();
        arb::core::ledger_load::load(&core).await;
        let memory = core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
        let sums = ["USDC", "USDT"].map(|cur| held(&core, &v("mexc"), None, cur).amount);
        let read = core.inner.deps.db.ledger().read(|c| c.query_row("SELECT body FROM core_state WHERE kind='deal' AND id='a1'", [], |r| r.get::<_, String>(0)));
        let saved: Deal = serde_json::from_str(&read.await.unwrap()).unwrap();
        for now in [memory, saved] {
            assert_eq!(all(&now).len(), 2, "{:?}", all(&now));
            for (no, cur, sum) in [(None, "USDC", "99"), (Some(2), "USDT", "40")] {
                let p = part(&now, &Spot { at: v("mexc"), no }).unwrap_or_else(|| panic!("нет части {no:?}: {:?}", all(&now)));
                assert!(p.cur() == Some(cur) && p.amount() == d(sum), "{p:?}");
            }
        }
        assert_eq!(sums, [d("99"), d("40")]);
    });
}

/// Сделка «закрыта» и известна человеку только после обмена; затраты — один раз.
#[test]
fn not_closed_until_swapped() {
    big(async {
        let (core, _) = two("770-state-closed").await;
        let mut x = deal("a1", to("bingx", "mexc"), vec![swap(Swap::Ready { why: None }, None)]);
        x.result_usd = Some(d("10"));
        assert!(deal_closed::hold(&mut x, Step::Closed, "продано"), "обмен идёт — уведомление ждёт");
        assert!(deal_return_cost::in_progress(&x) && deal_closed::ready(&x).is_none() && deal_closed::take_ready(&mut x).is_none());
        assert_eq!(deal_return_cost::unknown_parts(&x), 0);
        keep(&core, &[x]).await;
        let get = || core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
        for step in steps() {
            set(&core, "a1", swap(step, None), "").await;
            let now = get();
            assert_eq!((now.closed_notice.as_deref(), now.result_usd), (Some("продано"), Some(d("10"))));
            assert!(unsettled::keep(&now) && net_hold::holds_net(&now, &v("bingx")) && deal_card::now(&now).contains("обмен USDC → USDT"), "{}", deal_card::now(&now));
        }
        let UsdtReturn::Done { amount, from, to, no, .. } = done("mexc", "bingx", "300") else { unreachable!() };
        let end = UsdtReturn::Done { amount, credited: d("298.5"), from, to, sent: None, fee_usd: None, cur: Some("USDT".into()), no, cost: None, swaps: vec![], rest: None };
        set(&core, "a1", end, "вернулись").await;
        let now = get();
        assert_eq!((now.closed_notice, now.result_usd, now.return_cost_usd), (None, Some(d("8.5")), Some(d("1.5"))));
    });
}

/// Обмен держит обе валюты там, где деньги; биржа занята; ждущему человека обмену «Перегнать» не предлагают.
#[test]
fn swap_holds_both_currencies() {
    big(async {
        let (core, _) = two("770-state-hold").await;
        let human = swap(steps().pop().unwrap(), None);
        let at = v("mexc");
        let money = |cur, amount, coming| Money { at: &at, cur: Some(cur), amount: d(amount), coming: d(coming) };
        assert_eq!(human.holding(), [money("USDC", "200", "0"), money("USDT", "99", "0")]);
        assert_eq!(swap(steps().swap_remove(2), None).holding(), [money("USDC", "200", "0"), money("USDT", "297", "198")]);
        // Ордер мог исполниться — «мог уйти»; отметки перевода это не ставит: вывода не было.
        for (i, step) in steps().into_iter().enumerate() {
            assert_eq!(doubt::maybe_sent(&swap(step.clone(), None)), i == 4, "{step:?}");
            let mut x = deal("a1", to("bingx", "mexc"), vec![swap(step, None)]);
            put(&mut x, swap(Swap::Ready { why: None }, None));
            put(&mut x, pending("mexc", "bingx", "99", None));
            assert!(x.usdt_doubt.is_empty());
        }
        assert!(human.human().is_some_and(|x| x.amount == d("200") && x.cur == Some("USDC")) && !human.can_press(Button::Return));
        assert!([lost("mexc", "1", None)].iter().all(|p| p.human().is_some()) && [pending("mexc", "bingx", "1", None), swap(Swap::Ready { why: None }, None)].iter().all(|p| p.human().is_none()));
        let x = deal("a1", to("bingx", "mexc"), vec![human]);
        assert!(manual_cash::usdt_records(&core, &x).is_empty(), "кнопок перевода у обмена нет");
        // Не вернулось: 200 USDC по K 0,5 и 99 USDT; у сделки без снимка валют — как есть.
        assert_eq!(drawdown_pending::unreturned(&x), d("299"));
        keep(&core, &[x]).await;
        assert_eq!(feed_hold::currencies(&core, &v("mexc")), ["USDC"]);
        let busy = deposit_warm_busy::snapshot(&core);
        assert!(busy.has(&v("mexc")) && !busy.has(&v("bingx")));
        let rows: Vec<_> = cash_return_hold_view::rows(&core).into_iter().map(|r| (r.amount, r.cur, r.key)).collect();
        assert_eq!(rows, [(d("99"), None, None), (d("200"), Some("USDC".into()), None)]);
    });
}

/// Сделка с двумя частями mexc по 100: USDT и USDC (вторая).
fn twins(f: fn(&str, Option<&str>) -> UsdtReturn) -> Deal {
    deal("a1", to("bingx", "mexc"), vec![f("100", Some("USDT")), numbered(f("100", Some("USDC")), 2)])
}

/// Две части одной биржи с равной суммой: вывод одной принят — резерв другой прежний; записи обеих на месте и после перезапуска.
#[test]
fn two_parts_two_relays() {
    big(async {
        let (core, _) = two("770-state-twins").await;
        let sums = || ["USDT", "USDC"].map(|cur| held(&core, &v("mexc"), None, cur).amount);
        keep(&core, &[twins(|sum, cur| pending("mexc", "bingx", sum, cur))]).await;
        assert_eq!(sums(), [d("100"), d("100")]);
        mark(&core, "a1v2u", &v("mexc"), d("99"), Default::default()).await;
        assert_eq!(sums(), [d("100"), d("1")], "принят вывод USDC");
        mark(&core, "a1u", &v("mexc"), d("60"), Default::default()).await;
        assert_eq!(sums(), [d("40"), d("1")], "вывод USDT не стёр запись о USDC");
        let read = || core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
        let rows: Vec<_> = read().usdt_accepted.iter().map(|a| (a.relay.clone(), a.cur.clone(), a.no)).collect();
        assert_eq!(rows, [("a1v2u".into(), Some("USDC".into()), Some(2)), ("a1u".into(), Some("USDT".into()), None)]);
        // Отклонён один — снят он один.
        unmark(&core, "a1u").await;
        assert_eq!(sums(), [d("100"), d("1")]);
        mark(&core, "a1u", &v("mexc"), d("60"), Default::default()).await;
        // Часть 2 вернулась — запись первой цела.
        set(&core, "a1", numbered(done("mexc", "bingx", "100"), 2), "").await;
        assert_eq!(sums(), [d("40"), d("0")]);
        assert_eq!(read().usdt_accepted.len(), 1);
        assert_eq!(all(&read()).len(), 2);
        // Старая запись о выводе без валюты — первой части.
        let mut x = twins(|sum, cur| pending("mexc", "bingx", sum, cur));
        x.usdt_accepted = vec![Accepted { relay: "a1u".into(), from: v("mexc"), qty: d("30"), part: d("100"), clue: Default::default(), checking: false, cur: None, no: None }];
        let took = |x: &Deal, no| sent_of(x, part(x, &Spot { at: v("mexc"), no }).unwrap()).0;
        assert_eq!((took(&x, None), took(&x, Some(2))), (d("30"), d("0")));
        // Запись другой валюты на том же месте — не этой части.
        x.usdt_accepted[0].cur = Some("EUR".into());
        assert_eq!(took(&x, None), d("0"));
    });
}

/// Хеш вывода (запись о принятии ещё не пришла) уменьшает резерв только своей части; ввод человека — только части в основной валюте.
#[test]
fn hash_and_input_belong_to_one_part() {
    big(async {
        let (core, _) = two("770-state-hash").await;
        let sums = || ["USDT", "USDC"].map(|cur| held(&core, &v("mexc"), None, cur).amount);
        keep(&core, &[twins(|sum, cur| pending("mexc", "bingx", sum, cur))]).await;
        // Наблюдение прихода по перегону второй части: хеш у отправителя уже есть.
        let coming = |relay: &str, sum: &str| {
            let t = register(&core, relay, &v("mexc"), &v("bingx"), &usdc(&core), d(sum));
            t.set_tx("0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835");
            t
        };
        let _second = coming("a1v2u", "70");
        assert_eq!(sums(), [d("100"), d("30")]);
        let _first = coming("a1u", "20");
        assert_eq!(sums(), [d("80"), d("30")]);
        // «Продано вручную» на 40 не подтверждено: оно в USDT — в резерве USDT его нет, USDC не тронут.
        let mut x = twins(|sum, cur| lost("mexc", sum, cur));
        x.id = "a2".into();
        x.human_sales = vec![input("40", false)];
        keep(&core, &[deal("a1", to("bingx", "mexc"), vec![done("mexc", "bingx", "1")]), x]).await;
        assert_eq!(sums(), [d("60"), d("100")]);
    });
}

/// Смена состояния одной части не трогает другую: подпись, «мог уйти», метка второго подтверждения.
#[test]
fn doubt_is_per_part() {
    big(async {
        let (core, _) = two("770-state-doubt").await;
        keep(&core, &[twins(|sum, cur| pending("mexc", "bingx", sum, cur))]).await;
        let (one, two) = (Spot::from(&v("mexc")), Spot { at: v("mexc"), no: Some(2) });
        let read = || core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
        mark(&core, "a1v2u", &v("mexc"), d("99"), Default::default()).await;
        mark_not_returned(&core, "a1", d("100"), &two, Why::maybe("ответа нет")).await;
        let now = read();
        assert!(part(&now, &one).unwrap().moving().is_some(), "первая часть идёт дальше");
        let p = part(&now, &two).unwrap();
        assert!(p.cur() == Some("USDC") && doubt::maybe_sent(p) && p.human().unwrap().why.contains("a1v2u"), "{p:?}");
        assert!(doubt::token(&now, &two) > 0 && doubt::token(&now, &one) == 0);
        assert_eq!(now.usdt_doubt.iter().map(|x| (x.cur.as_deref(), x.no)).collect::<Vec<_>>(), [(Some("USDC"), Some(2))]);
        // Вторая часть вернулась — отметка снята; первая не «вернулась».
        let mut x = now.clone();
        put(&mut x, numbered(done("mexc", "bingx", "100"), 2));
        assert!(x.usdt_doubt.is_empty() && !parts::all_done(&x));
        // Новая попытка второй снимает её вывод, а не вывод первой.
        let mut x = now;
        x.usdt_accepted.push(Accepted { relay: "a1u".into(), from: v("mexc"), qty: d("5"), part: d("100"), clue: Default::default(), checking: false, cur: Some("USDT".into()), no: None });
        new_attempt(&mut x, &two);
        assert_eq!(x.usdt_accepted.iter().map(|a| a.relay.as_str()).collect::<Vec<_>>(), ["a1u"]);
    });
}

/// Ключ кнопки: первая часть — прежний вид, вторая на той же площадке — с номером; кнопка ведёт свою часть.
#[test]
fn button_key_names_the_part() {
    big(async {
        let (core, _) = two("770-state-key").await;
        let mut x = twins(|sum, cur| lost("mexc", sum, cur));
        put(&mut x, lost("ethereum_dex", "3", None));
        let keys: Vec<String> = all(&x).into_iter().map(|p| key(&x, p.spot())).collect();
        assert_eq!(keys, ["a1", "a1@mexc#2", "a1@ethereum_dex"]);
        for (k, p) in keys.iter().zip(all(&x)) {
            let (id, spot) = parse(k);
            assert_eq!((id, by_key(&x, spot.as_ref())), ("a1", Some(p)), "{k}");
        }
        assert_eq!(parse("a1@mexc"), ("a1", Some(Spot::from(&v("mexc")))));
        assert_eq!((parse("a1").1, parse("@mexc").0, parse("a1@").0), (None, "@mexc", "a1@"));
        keep(&core, &[x]).await;
        let rows: Vec<_> = cash_return_hold_view::rows(&core).into_iter().filter(|r| r.venue == "mexc").map(|r| (r.cur, r.key.unwrap())).collect();
        assert_eq!(rows, [(None, "a1".to_string()), (Some("USDC".into()), "a1@mexc#2".into())]);
        let press = ManualAction::UsdtReturnedManually { deal_id: "a1@mexc#2".into(), usdt: Some("99".into()) };
        manual_cash::command(&core, &press, "тест").await.unwrap().unwrap();
        let now = core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
        let done: Vec<bool> = all(&now).into_iter().map(|p| p.finished()).collect();
        assert_eq!(done, [false, true, false]);
    });
}

/// Две части «не вернулись» одной биржи в одной валюте: у каждой строки резерва — свой ключ, и он ведёт к своей части. Порядок частей не важен.
#[test]
fn equal_parts_have_their_own_keys() {
    big(async {
        for turned in [false, true] {
            let (core, _) = two(&format!("770-state-same-{turned}")).await;
            let mut all_parts = vec![lost("mexc", "100", None), numbered(lost("mexc", "40", None), 2)];
            if turned {
                all_parts.reverse();
            }
            keep(&core, &[deal("a1", to("bingx", "mexc"), all_parts)]).await;
            let mut rows: Vec<_> = cash_return_hold_view::rows(&core).into_iter().map(|r| (r.amount, r.key.unwrap())).collect();
            rows.sort();
            let want = if turned { [(d("40"), "a1"), (d("100"), "a1@mexc")] } else { [(d("40"), "a1@mexc#2"), (d("100"), "a1")] };
            assert_eq!(rows, want.map(|(x, k)| (x, k.to_string())), "{turned}");
            let now = core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
            for (sum, k) in rows {
                assert_eq!(by_key(&now, parse(&k).1.as_ref()).unwrap().amount(), sum, "{k}");
            }
        }
    });
}

fn input(sum: &str, hold: bool) -> HumanSale {
    HumanSale { venue: v("mexc"), qty: d("1"), amount: d(sum), share: d(sum), hold, seen: hold, saved: false, by: "человек".into(), at: Utc::now(), cur: None }
}

/// Ввод человека — в основной валюте площадки, у первой части в ней. Попытка части в USDC его отметок не ставит и не снимает, а попытка его части — как прежде.
#[test]
fn attempt_touches_only_its_own_input() {
    big(async {
        let (core, _) = two("770-state-input").await;
        let (usdt, usdc) = (Spot::from(&v("mexc")), Spot { at: v("mexc"), no: Some(2) });
        let read = || core.inner.deals.lock().unwrap().get("a1").map(|d| (d.human_sales[0].seen, d.human_sales[0].hold)).unwrap();
        let sum = || held(&core, &v("mexc"), None, "USDT").amount;
        let refused = || arb::core::op_error::OpError::from("баланса нет".to_string());
        for first in [true, false] {
            let start = async |hold: bool| {
                let mut x = twins(|sum, cur| pending("mexc", "bingx", sum, cur));
                if !first {
                    // Часть с вводом — вторая: первая в USDC.
                    x = deal("a1", to("bingx", "mexc"), vec![pending("mexc", "bingx", "100", Some("USDC")), numbered(pending("mexc", "bingx", "100", None), 2)]);
                }
                x.human_sales = vec![input("40", hold)];
                keep(&core, &[x]).await;
            };
            let (own, other) = if first { (&usdt, &usdc) } else { (&usdc, &usdt) };
            start(true).await;
            assert!(hold::at(&core, Some("a1"), own) && !hold::at(&core, Some("a1"), other));
            // Часть в USDC: денег не видно, попытка сорвалась — ввод подтверждён, как был; резерв USDT цел.
            let was = hold::begin(&core, "a1", other).await.unwrap();
            assert_eq!(read(), (true, true), "начало попытки");
            hold::seen(&core, Some("a1"), other, d("100"), Err(refused())).await.unwrap_err();
            hold::end(&core, "a1", other, was, &refused());
            assert_eq!((read(), sum()), ((true, true), d("100")));
            // Видны USDC — неподтверждённый ввод в USDT этим не подтверждён.
            start(false).await;
            assert_eq!(sum(), d("60"));
            hold::seen(&core, Some("a1"), other, d("100"), Ok(d("100"))).await.unwrap();
            assert_eq!((read(), sum()), ((false, false), d("60")));
            assert_eq!(hold::slack(&core, Some("a1"), other, d("100")), Decimal::ZERO);
            // Своя часть — как прежде: видна — в резерве, сорвалась — нет.
            hold::seen(&core, Some("a1"), own, d("100"), Ok(d("100"))).await.unwrap();
            assert_eq!((read(), sum()), ((true, true), d("100")));
            hold::seen(&core, Some("a1"), own, d("100"), Err(refused())).await.unwrap_err();
            assert_eq!((read(), sum()), ((false, false), d("60")));
            // Повтор: чужая часть повторяется сама, своя ждёт человека.
            set(&core, "a1", UsdtReturn::start(d("100"), other, v("bingx"), None), "").await;
            for (name, n) in [("usdt.return_retry_s", 3600), ("usdt.return_retries_max", 5)] {
                t533_common::set(&core, name, arb::settings::scope::Scope::Global, serde_json::json!(n)).await;
            }
            assert!(retry_fail(&core, "a1", d("100"), (other, &v("bingx")), 0, &refused()).await, "часть в USDC ждёт повтора");
            assert!(!retry_fail(&core, "a1", d("100"), (own, &v("bingx")), 0, &refused()).await, "часть с вводом — человеку");
        }
    });
}

/// Ввод подтверждён, но на счёте его ещё не видели. Сбой попытки части в USDC — и неясный, и «вывод точно не ушёл» — удержания с него не снимает: отметки и
/// резерв прежние. Тот же сбой у части с вводом снимает, как задумано.
#[test]
fn failed_attempt_of_other_part_keeps_the_input() {
    big(async {
        let (core, _) = two("770-state-input-end").await;
        let (own, other) = (Spot::from(&v("mexc")), Spot { at: v("mexc"), no: Some(2) });
        let read = || core.inner.deals.lock().unwrap().get("a1").map(|d| (d.human_sales[0].seen, d.human_sales[0].hold)).unwrap();
        let sum = || held(&core, &v("mexc"), None, "USDT").amount;
        let sent = arb::core::op_error::OpError::from(&arb::gateway::errors::GatewayError::new(arb::gateway::errors::ErrorCode::OutcomeUnknown, None, "ответа нет"));
        let unsent = arb::core::op_error::OpError::from("баланса нет".to_string());
        assert!(!sent.withdraw_unsent() && unsent.withdraw_unsent());
        for e in [&sent, &unsent] {
            for held_before in [true, false] {
                let start = async || {
                    let mut x = twins(|sum, cur| pending("mexc", "bingx", sum, cur));
                    x.human_sales = vec![HumanSale { seen: false, ..input("40", true) }];
                    keep(&core, &[x]).await;
                };
                start().await;
                assert_eq!((read(), sum()), ((false, true), d("100")));
                hold::end(&core, "a1", &other, held_before, e);
                assert_eq!((read(), sum()), ((false, true), d("100")), "чужая часть, {e}");
                hold::end(&core, "a1", &own, held_before, e);
                assert_eq!((read(), sum()), ((false, false), d("60")), "своя часть, {e}");
                // То же через общий путь попытки.
                start().await;
                let failed = || Box::pin(std::future::ready(Err::<(), _>(e.clone())));
                hold::watched(&core, "a1", &other, failed()).await.unwrap_err();
                assert_eq!((read(), sum()), ((false, true), d("100")), "чужая часть, {e}");
                hold::watched(&core, "a1", &own, failed()).await.unwrap_err();
                assert_eq!((read(), sum()), ((false, false), d("60")), "своя часть, {e}");
            }
        }
    });
}

/// Кнопки двух частей разом: каждая берёт свою; второе нажатие той же части деньги второй раз не решает.
#[test]
fn two_parts_are_claimed_apart() {
    big(async {
        let (core, _) = two("770-state-claim").await;
        let press = |k: &str| ManualAction::UsdtReturnedManually { deal_id: k.into(), usdt: Some("90".into()) };
        keep(&core, &[twins(|sum, cur| lost("mexc", sum, cur))]).await;
        let (a, b) = (press("a1"), press("a1@mexc#2"));
        let (one, two) = tokio::join!(manual_cash::command(&core, &a, "тест"), manual_cash::command(&core, &b, "тест"));
        for r in [one, two] {
            let text = r.unwrap().unwrap();
            assert!(text.contains("перегнано вручную"), "{text}");
        }
        let now = core.inner.deals.lock().unwrap().get("a1").cloned().unwrap();
        assert!(parts::all_done(&now));
        let mut x = twins(|sum, cur| lost("mexc", sum, cur));
        x.id = "a2".into();
        keep(&core, &[x]).await;
        let (a, b) = (press("a2@mexc#2"), press("a2@mexc#2"));
        let (one, two) = tokio::join!(manual_cash::command(&core, &a, "тест"), manual_cash::command(&core, &b, "тест"));
        let took = [one, two].into_iter().filter(|r| matches!(r, Some(Ok(t)) if t.contains("перегнано вручную"))).count();
        assert_eq!(took, 1);
        let now = core.inner.deals.lock().unwrap().get("a2").cloned().unwrap();
        assert!(part(&now, &Spot::from(&v("mexc"))).unwrap().human().is_some(), "первая часть не тронута");
    });
}

/// Перевод на счёт вывода нашёлся в истории биржи — продолжается часть в валюте записи, хотя она на площадке вторая.
#[test]
fn fund_book_resumes_the_part_of_its_currency() {
    big(async {
        let (core, _) = two("770-state-book").await;
        let mut x = twins(|sum, cur| lost("mexc", sum, cur));
        x.id = "770-book-part".into();
        keep(&core, &[x]).await;
        let key = Key { relay: "770-book-part".into(), venue: "mexc".into(), ticker: "USDC".into() };
        let sent = Sent { asked: d("100"), client_id: "c1".into(), at: 0, from: "SPOT".into(), to: "FUND".into(), dest: Dest::WithdrawAcc };
        fund_book::set(&key, |_| Some(BookStep::Unknown { last: Box::new(BookStep::Moving { sent, prev: None }), why: "нет ответа".into() })).unwrap();
        let got = fund_book_cmd::command(&core, &ManualAction::FundCheck { key: key.id() }, "тест").await.unwrap().unwrap();
        // Чем и сколько ушло в самом выводе — tests/multicur_return_way_770.rs money_on_the_withdraw_account_leaves_as_itself.
        assert!(got.contains("перегон USDC mexc → bingx запущен (сумма части 100)"), "{got}");
        let now = core.inner.deals.lock().unwrap().get("770-book-part").cloned().unwrap();
        assert!(part(&now, &Spot::from(&v("mexc"))).unwrap().can_press(Button::Return), "первую часть, в USDT, не нажимали");
        fund_book::set(&key, |_| Some(BookStep::Done)).unwrap();
    });
}

/// Прежние ID перегона: оба разбора отвечают как до решения 770 (ответы — из прежнего кода; «{сделка}up2» они и раньше понимали по-разному).
#[test]
fn old_ids_answer_same() {
    let deals = ["20261230D1".to_string(), "20261230D1u".to_string(), "X".to_string()];
    let has = |k: &str| deals.iter().any(|x| x == k);
    for (id, relay, after) in [
        ("20261230D1", Some("20261230D1"), Some("20261230D1")),
        ("20261230D1u", Some("20261230D1u"), Some("20261230D1u")),
        ("20261230D1u3", Some("20261230D1"), Some("20261230D1")),
        ("20261230D1uu3", Some("20261230D1u"), Some("20261230D1u")),
        ("Xu", Some("X"), Some("X")),
        ("Xup2", Some("X"), None),
        ("Xm170000", Some("X"), Some("X")),
        ("Xm170000u", Some("X"), None),
        ("Xm170000up2", Some("X"), None),
        ("Xm", None, None),
        ("Xup", None, None),
        ("Xy1", None, None),
        ("tu20261230", None, None),
        ("Yu", None, None),
        ("u", None, None),
        ("u3", None, None),
        ("", None, None),
    ] {
        assert_eq!((owner(deals.iter(), id).as_deref(), deal_key(has, id).as_deref()), (relay, after), "{id}");
    }
    assert!(is_relay("X", "Xu") && is_relay("X", "Xup2") && !is_relay("X", "X") && !is_relay("X", "Xy1"));
    assert_eq!(["u", "u3", "m17", "up2"].map(|t| relay_id("X", None, t)), ["Xu", "Xu3", "Xm17", "Xup2"]);
    assert!(["Xu", "Xu3", "Xm17", "Xup2"].iter().all(|id| spot("X", id, &v("mexc")) == Spot::from(&v("mexc"))));
}

/// ID второй части и обмена на кошельке принадлежат своей сделке и называют свою часть.
#[test]
fn new_ids_belong_to_deal() {
    let deals = ["X".to_string(), "Xv2".to_string(), "20261230D1".to_string()];
    let has = |k: &str| deals.iter().any(|x| x == k);
    for tag in ["u", "u3", "m170000", "up2", "m17up2"] {
        let id = relay_id("20261230D1", Some(2), tag);
        assert_eq!(id, format!("20261230D1v2{tag}"));
        assert_eq!((owner(deals.iter(), &id).as_deref(), deal_key(has, &id).as_deref()), (Some("20261230D1"), Some("20261230D1")), "{id}");
        assert!(is_relay("20261230D1", &id) && spot("20261230D1", &id, &v("mexc")).no == Some(2), "{id}");
    }
    assert_eq!(spot("X", "Xv12u", &v("mexc")).no, Some(12));
    // Обмен — не вывод: газ его найдёт, ожидание вывода — нет.
    for id in ["20261230D1x1", "20261230D1v2x1"] {
        assert_eq!((owner(deals.iter(), id).as_deref(), deal_key(has, id)), (Some("20261230D1"), None), "{id}");
        assert!(!is_relay("20261230D1", id));
    }
    // Прежний вид сильнее нового; номера 0, 1 и с нулём впереди не бывает.
    assert_eq!(owner(deals.iter(), "Xv2u").as_deref(), Some("Xv2"));
    for id in ["20261230D1v1u", "20261230D1v0u", "20261230D1v02u", "20261230D1vu", "20261230D1v2", "20261230D1x", "20261230D1v2y1"] {
        assert_eq!((owner(deals.iter(), id), deal_key(has, id)), (None, None), "{id}");
    }
}

/// Закрытие сделки одной валюты с выручкой: часть есть, номера у неё нет, ключ — ID сделки, вывод ушёл с прежним ID.
#[test]
fn ordinary_close_has_no_number() {
    big(async {
        let (core, _) = ETHEREUM.core("770-state-close", false).await;
        t533_common::set(&core, "usdt_return.mode", arb::settings::scope::Scope::Global, serde_json::json!("per_trade")).await;
        let mut x = deal("770close", to("mexc", "bingx"), vec![]);
        (x.step, x.at, x.dex_account) = (Step::Selling, v("bingx"), None);
        let coin = x.direction.asset.clone();
        x.buy = Some(fill("mexc", &coin, Cash::Base, Side::Buy, "100", "9", &[]));
        x.sells = vec![fill("bingx", &coin, Cash::Base, Side::Sell, "100", "10", &[])];
        (x.invested, x.proceeds) = (d("900"), d("1000"));
        x.cash_parts = vec![arb::core::proceeds_ledger::CashPart { venue: v("bingx"), quote: "USDT".into(), raw: d("1000"), ledger: d("1000"), unpriced: Decimal::ZERO, gone: Decimal::ZERO }];
        keep(&core, &[x.clone()]).await;
        finish(&core, &mut x, Step::Closed, "продано").await;
        let relays = || multicur_net_common::RELAYS.lock().unwrap().iter().filter(|id| id.starts_with("770close")).cloned().collect::<Vec<_>>();
        for _ in 0..500 {
            if !relays().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(relays(), ["770closeu"]);
        let now = core.inner.deals.lock().unwrap().get("770close").cloned().unwrap();
        let [p] = all(&now)[..] else { panic!("часть одна: {:?}", all(&now)) };
        assert_eq!((p.spot(), key(&now, p.spot())), (Spot::from(&v("bingx")), "770close".to_string()));
        assert!(!serde_json::to_string(p).unwrap().contains("\"no\""));
    });
}
