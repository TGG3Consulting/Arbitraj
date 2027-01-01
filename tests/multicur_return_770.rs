//! Файл: tests/multicur_return_770.rs
//! Что делает: решение 770, П0.4 (С7) — какой сетью бот просит вывод выручки на каждом пути возврата биржа ↔ биржа: сразу после закрытия,
//! «Перегнать», общий возврат группы кусками и «Перегнать» его остаток, продажа после «Вернуть боту». Новая сделка — сеть монеты,
//! открытая прежней сборкой — прежняя сеть (BSC). Вывод биржа-подмена отклоняет: проверяется, что просили, а не исход.
//! Кто вызывает: cargo test. От чего зависит: arb::core (ledger, coin_ride, manual_cash, manual_return), multicur_net_common,
//! t533_common (записанные справочники сетей BingX и MEXC 2026-11-21). Настройки: ставит тест.

mod multicur_net_common;
mod t533_common;

use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::types::*;
use arb::core::{Core, coin_ride, ledger, manual_cash, manual_return};
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use multicur_net_common::{Asked, BASE_USDT, Bot, ETHEREUM, SUM, big};
use t533_common::{dir, set, v};

type Net = (String, Option<String>);

/// Сеть вывода с bingx: старая сделка — BEP20 без сети монеты, новая — сеть бота.
fn net(bot: Bot, old: bool) -> Net {
    if old { ("BEP20".into(), None) } else { (bot.names[0].into(), Some(bot.net.into())) }
}

/// Ждёт просьбу о выводе после `asked.clear()`; возвращает сеть.
async fn withdrawn(asked: &Asked) -> Net {
    for _ in 0..200 {
        let row = asked.lock().unwrap().iter().find(|r| r.0 == "вывод").cloned();
        if let Some((_, at, name, chain)) = row {
            assert_eq!(at, "bingx");
            return (name, chain);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("вывода не просили");
}

/// Ждёт «не вернулись» — вывод отклонён.
async fn refused(core: &Core, id: &str) {
    for _ in 0..200 {
        let deals = core.deals();
        let x = deals.iter().find(|x| x.id == id).unwrap();
        if matches!(x.usdt_return, Some(UsdtReturn::NotReturned { .. })) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{id}: «не вернулись» не наступило");
}

/// Куплено на mexc, бот продал на bingx за `sum`; `old` — запись прежней сборки (сети денег в ней нет).
fn sold(core: &Core, bot: Bot, id: &str, sum: Decimal, old: bool) -> Deal {
    let way = dir(Some(bot.chain()));
    let mut x = ledger::open(core, &way, Value::Null, Decimal::ONE, None);
    core.inner.deals.lock().unwrap().remove(&x.id);
    assert_eq!(x.cash_net, Some(bot.chain()));
    if old {
        x.cash_net = None;
    }
    (x.id, x.at, x.step, x.group) = (id.into(), v("bingx"), Step::Selling, None);
    (x.qty, x.invested, x.proceeds) = (Decimal::TEN, sum - Decimal::ONE, sum);
    x.sells.push(TradeResult {
        request: TradeRequest {
            venue: v("bingx"),
            asset: way.asset,
            side: Side::Sell,
            qty: Decimal::TEN,
            worst_price: OwnPx::for_test(Decimal::ONE),
            deal_id: id.into(),
            route: None,
            exit_position: false,
            remeasure: None,
            cash: Cash::Base,
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: Decimal::TEN,
        avg_price: sum / Decimal::TEN,
        fees: vec![],
        venue_ref: id.into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    });
    x
}

async fn finish(core: &Core, id: &str) {
    let mut x = core.deals().into_iter().find(|x| x.id == id).unwrap();
    ledger::finish(core, &mut x, Step::Closed, "продано (выгодно)").await;
}

/// Кнопка «Перегнать» записи «не вернулись».
async fn press(core: &Core, id: &str) {
    let a = ManualAction::UsdtRetry { deal_id: id.into(), not_sent: None, small: false };
    manual_cash::command(core, &a, "тест").await.expect("своё действие").expect("нажатие принято");
}

/// Первый возврат после закрытия и «Перегнать».
#[test]
fn close_and_retry_use_deal_net() {
    big(async {
        // Биржи Base только в USDT: новой такой сделки не бывает, а старая обязана доехать по BSC.
        for (bot, old) in [(ETHEREUM, false), (ETHEREUM, true), (BASE_USDT, true)] {
            let (core, asked) = bot.core(&format!("770-ret-close-{}-{old}", bot.net), false).await;
            set(&core, "usdt_return.mode", Scope::Global, json!("per_trade")).await;
            ledger::save(&core, &sold(&core, bot, "a1", Decimal::from(SUM), old)).await;
            finish(&core, "a1").await;
            assert_eq!(withdrawn(&asked).await, net(bot, old), "{} {old}: после закрытия", bot.net);
            refused(&core, "a1").await;
            asked.lock().unwrap().clear();
            press(&core, "a1").await;
            assert_eq!(withdrawn(&asked).await, net(bot, old), "{} {old}: «Перегнать»", bot.net);
        }
    });
}

/// Общий возврат группы выше максимума вывода — кусками; «Перегнать» остаток — тоже кусками.
#[test]
fn group_pieces_use_deal_net() {
    big(async {
        for old in [false, true] {
            let (core, asked) = ETHEREUM.core(&format!("770-ret-group-{old}"), false).await;
            set(&core, "usdt_return.mode", Scope::Global, json!("per_trade")).await;
            // Максимум вывода USDT BingX — и ERC20, и BEP20 — 4 999 600: две по 3 750 000 не помещаются.
            let each = Decimal::from(3_750_000);
            let way = dir(Some(ETHEREUM.chain()));
            let all = [sold(&core, ETHEREUM, "G", each, old), sold(&core, ETHEREUM, "D2", each, old)];
            set(&core, coin_ride::TOP_UP, Scope::Global, json!(true)).await;
            for mut x in all {
                x.group = Some(Box::new(DealGroup::new("G")));
                ledger::save(&core, &x).await;
                coin_ride::board(&core, &way, &x.id, Some("G".into()));
            }
            finish(&core, "D2").await;
            assert!(asked.lock().unwrap().iter().all(|r| r.0 != "вывод"), "первая закрытая ждёт группу");
            finish(&core, "G").await;
            assert_eq!(withdrawn(&asked).await, net(ETHEREUM, old), "{old}: группа");
            refused(&core, "G").await;
            let split = |n: usize| {
                let deals = core.deals();
                let g = deals.iter().find(|x| x.id == "G").unwrap();
                assert!(g.timeline.iter().filter(|(_, t)| t.contains("кусок 1 из 2")).count() >= n, "{:?}", g.timeline);
            };
            split(1);
            asked.lock().unwrap().clear();
            press(&core, "G").await;
            assert_eq!(withdrawn(&asked).await, net(ETHEREUM, old), "{old}: остаток группы");
            refused(&core, "G").await;
            split(2);
        }
    });
}

/// «Вернуть боту»: сделка-продолжение помнит правило прежней — открытая прежней сборкой возвращает деньги прежней сетью.
#[test]
fn returned_to_bot_keeps_old_net() {
    big(async {
        for (bot, old) in [(ETHEREUM, false), (ETHEREUM, true), (BASE_USDT, true)] {
            let (core, asked) = bot.core(&format!("770-ret-bot-{}-{old}", bot.net), false).await;
            let mut x = sold(&core, bot, "a1", Decimal::from(SUM), old);
            (x.step, x.proceeds) = (Step::TakenOver, Decimal::ZERO);
            x.sells.clear();
            ledger::save(&core, &x).await;
            let h = ManualHolding {
                id: "h1".into(),
                deal_id: x.id.clone(),
                venue: v("bingx"),
                asset: x.direction.asset.clone(),
                qty: x.qty,
                reason: "тест".into(),
                taken_at: chrono::Utc::now(),
            };
            core.inner.holdings.lock().unwrap().insert("h1".into(), (h, x.clone()));
            manual_return::return_to_bot(&core, "h1").await.unwrap();
            let mut next = core.deals().into_iter().find(|d| d.id == "a1r").expect("сделка-продолжение");
            assert_eq!(next.cash_net, x.cash_net);
            // Продана — возврат идёт прежней сетью.
            next.usdt_return = None;
            (next.at, next.step) = (v("bingx"), Step::Closed);
            core.inner.deals.lock().unwrap().insert(next.id.clone(), next.clone());
            asked.lock().unwrap().clear();
            let (from, to) = (v("bingx"), v("mexc"));
            Box::pin(arb::core::cash_return_attempt::attempt(&core, "a1r", Decimal::from(SUM), (&from, &to), "u", arb::core::cash_return::Who::Bot)).await.unwrap_err();
            assert_eq!(withdrawn(&asked).await, net(bot, old), "{} {old}", bot.net);
        }
    });
}
