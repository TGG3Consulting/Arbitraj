//! Файл: tests/multicur_ledger_deal_770.rs
//! Что проверяет: решение 770, П8.1 — учёт в двух валютах на пути сделки: валюты и K входа лежат в той же записи, что и сама сделка, до ордера
//! (перезапуск между записью и покупкой их не теряет, новых записей до ордера нет); частичная покупка сравнивает итоги в валюте сети; сверка
//! запаса и цены затрат плана — в ней же.
//! Проверка механизма, не запись: стенд покупки tests/multicur_guard_common, пары к USDC СОСТАВЛЕНЫ (tests/multicur_two_common).
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_guard,multicur_two}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;
mod multicur_two_common;

use arb::core::costs::Calc;
use arb::core::deal::{Deal, Step};
use arb::core::dry::Mode;
use arb::core::plan_costs::PlanCosts;
use arb::core::profit::{Verdict, decide};
use arb::core::types::*;
use arb::core::uncapped_replay_plan::PlanLine;
use arb::core::view::CoreEvent;
use arb::core::{Core, cash_rate, deal_cash, executor, ledger, partial, persist};
use deod_661_common::{COIN, asset, d, v};
use exec_range_common::alone;
use multicur_guard_common::{Desk, desk, way};
use multicur_two_common::{BASE, Two, until, usdc, ways};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::oneshot;

/// Сделка стенда до ордера: запись в базе и сколько раз её сохраняли. Потом ордер отпускается, сделка доходит до конца.
async fn before_order(desk: &Desk, core: &Core, calc: Calc) -> (Value, usize, Core) {
    let ((came, arrived), (go, gate)) = (oneshot::channel(), oneshot::channel());
    *desk.till.gate.lock().unwrap() = Some((came, gate));
    let mut seen = core.subscribe();
    assert_eq!(executor::accepted(core, calc).await, executor::Start::Started);
    arrived.await.expect("ордер покупки");
    let mut saves = 0;
    while let Ok(e) = seen.try_recv() {
        saves += usize::from(matches!(e, CoreEvent::Deal(_)));
    }
    let row = persist::load::<Value>(&core.inner.deps.db, "deal").await.unwrap().pop().expect("сделка в базе до ордера");
    // «Перезапуск»: другое ядро на той же базе.
    let again = Core::start(core.inner.deps.clone()).await;
    go.send(()).unwrap();
    until("конец сделки", || core.deals().iter().any(|x| matches!(x.step, Step::Closed | Step::WaitingHuman | Step::Halted))).await;
    (row, saves, again)
}

/// Курсы входа — в первой же записи сделки, до ордера; после перезапуска сделка их помнит, и смена K их не меняет. Записей до ордера столько же,
/// сколько у бота без списка, а в его записи нового поля нет.
#[test]
fn restart_between_open_and_buy_keeps_rates() {
    alone(async {
        let one = desk("restart-one").await;
        let core = &one.r.s.core;
        let (row, saves, _) = before_order(&one, core, sized(core).await).await;
        assert!(row.get("cash").is_none(), "{row}");
        assert_eq!(saves, 1, "до ордера — одна запись, сама сделка");

        let t = Two::new("restart").await;
        let (row, with_list, again) = before_order(&t.d1, t.core(), sized(t.core()).await).await;
        assert_eq!(with_list, saves, "новой записи до ордера нет");
        assert_eq!((&row["cash"]["unit"], &row["cash"]["buy"], &row["cash"]["sell"]), (&json!("USDT"), &json!("USDT"), &json!("USDT")));
        let k: Vec<(String, String)> = row["cash"]["k"].as_array().unwrap().iter().map(|r| (r["venue"].to_string(), r["k"].to_string())).collect();
        assert_eq!(k, [("\"bingx\"".into(), "\"0.5\"".into()), ("\"poloniex\"".into(), "\"0.5\"".into())]);
        t.k("0.7", "0.7").await;
        let kept = again.deals().into_iter().find(|x| x.id == row["id"].as_str().unwrap()).unwrap();
        assert_eq!(deal_cash::value(&kept, &v("bingx"), &usdc(), d("10")), Ok(d("5")));
        assert_eq!(cash_rate::unit_of_deal(&again, &kept).unwrap().ratio(&v("poloniex"), &usdc()), Ok(Some(d("0.5"))));
    });
}

/// Решение 771 целиком: куплено 4000 из 9000, пока ордер шёл, исход чужой продажи на poloniex стал неизвестен — сделка ждёт; за это время ввод на poloniex закрылся. Продажа на bingx — убыток
/// 0,82 % (разница цен и две комиссии), порог 0,1 %: сделка остановлена, монеты на месте, причина — в ней самой и в записи о закрытии (с ней уходит уведомление).
#[test]
fn partial_buy_stops_for_a_person_when_the_way_is_shut() {
    alone(async {
        let one = desk("shut-771").await;
        let core = &one.r.s.core;
        one.r.s.set("stuck.relay_max_loss_pct", None, json!("0.1")).await;
        one.r.settled().await;
        let calc = sized(core).await;
        let ((came, arrived), (go, gate)) = (oneshot::channel(), oneshot::channel());
        *one.till.gate.lock().unwrap() = Some((came, gate));
        assert_eq!(executor::accepted(core, calc).await, executor::Start::Started);
        arrived.await.expect("ордер покупки");
        one.till.asks.lock().unwrap().iter_mut().for_each(|l| l.qty = d("2000"));
        let mut z = Deal::new("z1".into(), way(), Value::Null, Decimal::ZERO);
        (z.at, z.step, z.qty, z.sale_unsure) = (v("poloniex"), Step::Halted, d("10"), true);
        ledger::save(core, &z).await;
        go.send(()).unwrap();
        let mine = || core.deals().into_iter().find(|x| x.id != "z1").unwrap();
        until("ждёт разбора", || mine().timeline.iter().any(|(_, l)| l.contains("ждёт разбора сделки z1"))).await;
        if let Some(rows) = core.inner.networks.write().unwrap().get_mut(&v("poloniex")) {
            std::sync::Arc::make_mut(rows).iter_mut().for_each(|i| i.deposit_enabled = false);
        }
        z.sale_unsure = false;
        ledger::save(core, &z).await;
        until("остановлена", || mine().step == Step::Halted).await;
        let x = mine();
        assert!(x.qty > Decimal::ZERO && x.at == v("bingx") && one.r.sent().is_empty() && one.r.s.orders().is_empty(), "{:#?}", x.timeline);
        let why = x.timeline.iter().map(|l| &l.1).find(|l| l.starts_with("Сделка остановлена")).expect("причина остановки");
        assert!(why.contains("довезти: poloniex: ввод DEOD закрыт") && why.contains("выше порога 0.10%"), "{why}");
        let told = core.inner.deps.journal.list(1000, None).await.unwrap();
        assert!(told.iter().any(|r| r.kind == "core.deal_closed" && r.message.contains("ввод DEOD закрыт")), "{:#?}", told.iter().map(|r| &r.message).collect::<Vec<_>>());
    });
}

/// План с подбором объёма: без него исполнитель ордер не ставит.
async fn sized(core: &Core) -> Calc {
    match decide(core, &way(), &Mode::Live).await {
        Verdict::Accept(c) => c,
        Verdict::Reject { reason, .. } => panic!("{reason}"),
    }
}

/// K валюты пары нет — сделка не открывается: ни «1:1», ни ордера.
#[test]
fn no_rate_no_order() {
    alone(async {
        let t = Two::new("norate").await;
        let mut calc = t.calc(&ways(usdc(), usdc()), "9000").await;
        let snap = deal_cash::entry(t.core(), &calc.direction, &calc).unwrap().unwrap();
        assert_eq!((snap.unit.as_str(), snap.buy.as_str(), snap.sell.as_str(), snap.k.len()), ("USDT", "USDC", "USDC", 2));
        let plan = calc.cash.as_mut().unwrap();
        plan.unit.rates = arb::core::cash_unit::Rates::new("USDT", Default::default());
        let e = deal_cash::entry(t.core(), &calc.direction, &calc).unwrap_err();
        assert_eq!(e, "нет K для USDC на BingX");
        let mut x = Deal::new("n1".into(), calc.direction.clone(), Value::Null, Decimal::ZERO);
        assert!(deal_cash::open(t.core(), &mut x, &calc).unwrap_err().contains("ордер не ставился") && x.cash.is_none());
    });
}

/// Частичная покупка: 0,008 USDC при K = 0,5 — это 0,004 в валюте сети; оба пути сравниваются в ней.
#[test]
fn partial_deliver_counts_buy_price_in_net_currency() {
    alone(async {
        let t = Two::new("partial").await;
        let core = t.core();
        let calc = t.calc(&way(), "9000").await;
        let held = async |cash: Cash, price: &str| {
            let mut x = Deal::new(format!("h{price}"), ways(cash.clone(), BASE), serde_json::to_value(&calc).unwrap(), Decimal::ZERO);
            x.cash = deal_cash::entry(core, &x.direction, &t.calc(&x.direction, "9000").await).unwrap();
            let mut r = bought(&cash, price);
            r.request.deal_id = x.id.clone();
            arb::core::fills::trade(core, &mut x, &r).await;
            x.buy = Some(r);
            ledger::save(core, &x).await;
            assert_eq!(x.invested, d("20"));
            match partial::choose(core, &mut x).await {
                partial::Choice::Deliver(v) => v,
                other => panic!("{other:?}"),
            }
        };
        let (main, second) = (held(BASE, "0.004").await, held(usdc(), "0.008").await);
        assert_eq!(main.round_dp(12), second.round_dp(12));
    });
}

/// Исполнение покупки 5000 монет без комиссии.
fn bought(cash: &Cash, price: &str) -> TradeResult {
    TradeResult {
        request: TradeRequest {
            venue: v("bingx"),
            asset: asset(),
            side: Side::Buy,
            qty: d("5000"),
            worst_price: OwnPx::for_test(d(price)),
            deal_id: String::new(),
            route: None,
            exit_position: false,
            remeasure: None,
            cash: cash.clone(),
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: d("5000"),
        avg_price: d(price),
        fees: vec![],
        venue_ref: "стенд".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    }
}

/// Цены затрат плана и сверка запаса — в валюте сети: при K = 0,5 вторая пара даёт те же цены, что и основная, а деньги — вдвое меньше.
#[test]
fn plan_check_in_unit() {
    alone(async {
        let t = Two::new("plan").await;
        let read = |c: &Calc| {
            let lines: Vec<PlanLine> = serde_json::from_value(serde_json::to_value(&c.costs).unwrap()).unwrap();
            PlanCosts::new(COIN, &lines, c.arrive, c.transfer_sent_a)
        };
        let (a, b) = (t.calc(&way(), "9000").await, t.calc(&ways(usdc(), usdc()), "9000").await);
        let (one, two) = (read(&a), read(&b));
        assert_eq!(two.prices.get("USDT"), one.prices.get("USDT"), "цена D в плане — единица");
        assert!(!two.prices.contains_key("USDC"), "{:?}", two.prices);
        let cx = t.cx(&ways(usdc(), usdc()));
        let must = [Cost::new(CostKind::TradeFee, d("3"), "USDT", false)];
        let r = two.rates(&cx, COIN, b.buy_avg, &must).unwrap();
        assert_eq!(arb::core::convert::to_usdt(&must[0], &r), Ok(d("3")));
        assert_eq!((r.coin_price * d("2")).round_dp(20), a.buy_avg.round_dp(20));
        let sigma = |c: &Calc| c.sigma_check.as_ref().map(|p| p.calculate()).and_then(|x| x.reserve_t_usdt);
        if let (Some(x), Some(y)) = (sigma(&a), sigma(&b)) {
            assert_eq!((y * d("2")).round_dp(12), x.round_dp(12));
        }
    });
}
