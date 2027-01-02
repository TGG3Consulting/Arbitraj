//! Файл: core/sale_depth_tests.rs
//! Что проверяет: решение 671 — сколько стека занимает любой путь продажи ядра, включая повторы закрытой продажи (решение 670), откаты в
//! блоке (671) и кнопки человека. Переполнение роняет весь процесс вместе со всеми сделками. Каждый случай начинается без цикла
//! sell_loop.rs над ним — как его начинают executor.rs, stuck.rs и кнопки. Замер — stack_depth.rs, на площадке closed_test_venue.rs:
//! настоящий адаптер добавляет свои кадры поверх глубины «ордер» (вместе — tests/private_stack_670.rs).
//! Кто вызывает: cargo test; сборка бота — linux.yml. От чего зависит: closed_flow_tests.rs (сцена), stack_depth.rs. Настройки: числа теста.

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::json;

use super::closed_flow_tests::{deal, earlier, selling, stand};
use super::closed_test_venue::{Dex, Script};
use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::op_error::OpError;
use super::remeasure::PROFITABLE_OPEN;
use super::sell::BUTTON;
use super::sell_loop::Job;
use super::stack_depth::LIMIT;
use super::stuck_reason::StuckReason;
use super::{ledger, manual_relay, relay_part, remain_fact, return_again, sell, stack_depth, stuck};
use crate::core::types::{CommandSource, ManualAction, ManualCommand, VenueId};
use crate::settings::scope::Scope;

/// Чем начинается продажа.
#[derive(Debug, Clone, Copy)]
enum How {
    Entry,
    AfterRelay,
    Market,
    Button,
    Relay,
    Part,
    Mode,
    Reselect,
    Reconcile,
    PressSell,
    PressRelay,
}

/// Сцена случая: ядро с режимом застрявшей монеты `mode`, площадка, сделка в учёте.
async fn scene(name: &'static str, mode: &'static str, mut d: Deal) -> (Core, Dex, Deal) {
    let (core, dex) = stand(&format!("depth671-{name}")).await;
    let venue = || Scope::Venue("eth_dex".into());
    for (key, at, v) in [
        ("send.queue_max_wait_s", venue(), json!(5)),
        ("stuck.mode", Scope::Global, json!(mode)),
        ("stuck.wait_ms", Scope::Global, json!(200)),
        ("stuck.max_loss_pct", Scope::Global, json!("100")),
        ("stuck.max_relays", Scope::Global, json!(2)),
        ("stuck.relay_max_loss_pct", Scope::Global, json!("100")),
        ("stuck.unsent_retries_max", Scope::Global, json!(3)),
        ("usdt_return.mode", Scope::Global, json!("per_trade")),
    ] {
        core.inner.deps.settings.set(key, at, Some(v), "тест").await.unwrap();
    }
    (d.usdt_return, d.group) = (None, None);
    ledger::save(&core, &d).await;
    (core, dex, d)
}

/// Продажа в коробке.
fn job(core: &Core, how: How, mut d: Deal) -> Job {
    let c = core.clone();
    match how {
        How::Entry => Box::pin(async move { sell::sell_or_stuck(&c, d).await }),
        How::AfterRelay => Box::pin(async move { sell::sell_after_relay(&c, d).await }),
        How::Market => Box::pin(async move { sell::market_guarded(&c, d, "срок вышел", PROFITABLE_OPEN).await }),
        How::Button => Box::pin(async move { sell::market(&c, d, BUTTON).await }),
        How::Relay => Box::pin(async move { manual_relay::run(&c, d).await }),
        How::Part => Box::pin(async move { relay_part::market(&c, d, Decimal::from(400), false).await }),
        How::Mode => Box::pin(async move { stuck::handle(&c, d, StuckReason::Unprofitable).await }),
        How::Reselect => Box::pin(async move {
            let e = OpError::from("счёт получателя не чист".to_string());
            return_again::run(&c, d, &VenueId("mexc".into()), &e, true).await
        }),
        How::Reconcile => Box::pin(async move {
            remain_fact::reconcile(&c, &mut d).await;
        }),
        How::PressSell | How::PressRelay => Box::pin(press(c, d.id, matches!(how, How::PressRelay))),
    }
}

/// Кнопка остановленной сделки — командой, как из интерфейса; до конца продажи.
async fn press(core: Core, deal_id: String, ret: bool) {
    let id = deal_id.clone();
    let action = if ret { ManualAction::SellHaltedReturn { deal_id, net: None } } else { ManualAction::SellHalted { deal_id, net: None } };
    core.command(ManualCommand { action, source: CommandSource::Ui, by: None, at: chrono::Utc::now() }).await.unwrap();
    while !matches!(deal(&core, &id).step, Step::Closed | Step::Halted | Step::WaitingHuman) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn go(name: &'static str, how: How, mode: &'static str, tweak: fn(&mut Script, &Deal)) {
    run(name, how, mode, tweak, |d| d);
}

/// Решение 770: план сделки — продать за валюту возврата (USDC), а не за валюту сети; K 1, возврат маршрутом.
fn for_return_currency(mut d: Deal) -> Deal {
    use super::deal_cash::{DealCash, Goes, Rate};
    let at = chrono::Utc::now();
    let usdc = crate::core::types::Asset { chain: d.direction.asset.chain.clone(), ticker: "USDC".into(), contract: Some(alloy_primitives::Address::repeat_byte(0xcc)) };
    let k = ["mexc", "eth_dex"].map(|v| Rate { venue: VenueId(v.into()), cur: "USDC".into(), k: Decimal::ONE, manual: true, at }).to_vec();
    let main = ["mexc", "eth_dex"].map(|v| (VenueId(v.into()), "USDT".to_string())).to_vec();
    d.cash = Some(Box::new(DealCash {
        unit: "USDT".into(), buy: "USDC".into(), k, main, sell: "USDC".into(), dex_out: Some(usdc), back: None, goes: Some(Goes::Route), unpriced: Decimal::ZERO, closing: None,
        steps: vec![], ways: vec![], moved: None, priors: vec![], swapped: vec![],
    }));
    d
}

/// Сколько раз отклонить ордер за USDC, прежде чем продажа уйдёт за валюту сети.
fn refused(s: &mut Script, _: &Deal) {
    s.token_refused = 20;
}

fn run(name: &'static str, how: How, mode: &'static str, tweak: fn(&mut Script, &Deal), dress: fn(Deal) -> Deal) -> Vec<bool> {
    let mut d = dress(selling(&format!("д671-{name}")));
    if matches!(how, How::PressSell | How::PressRelay) {
        d.step = Step::Halted;
    }
    // Ядро и его службы — на своих потоках: на измеряемом только продажа.
    let rt =
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(16 << 20).enable_all().build().unwrap();
    let (core, dex, d) = rt.block_on(rt.spawn(scene(name, mode, d))).unwrap();
    {
        let mut s = dex.0.lock().unwrap();
        s.quick = true;
        tweak(&mut s, &d);
        if s.landed {
            earlier(&d);
        }
    }
    let (c, id) = (core.clone(), d.id.clone());
    let (depth, spots) = stack_depth::measure(move || async move {
        tokio::time::timeout(Duration::from_secs(60), job(&c, how, d)).await.expect("продажа кончилась");
    });
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    let sales: Vec<bool> = dex.0.lock().unwrap().sales.iter().map(|s| s.1).collect();
    println!("ГЛУБИНА|{name}|{depth}|{spots:?}|шаг {:?}, продаж {}, ордера {sales:?}, осталось {}", d.step, d.sells.len(), d.qty);
    assert_eq!((d.step, d.qty), (Step::Closed, Decimal::ZERO), "{name}: {:?}", d.timeline);
    assert!(depth <= LIMIT, "{name}: продажа занимает {} КиБ стека, предел {} КиБ; места: {spots:?}", depth / 1024, LIMIT / 1024);
    sales
}

fn plain(_: &mut Script, _: &Deal) {}
fn missed(s: &mut Script, d: &Deal) {
    s.misses.insert(d.id.clone(), 2);
}
fn reverted(s: &mut Script, d: &Deal) {
    s.reverts.insert(d.id.clone(), 2);
}
fn cheap(s: &mut Script, _: &Deal) {
    s.price = Decimal::new(1, 3);
}
fn cheap_missed(s: &mut Script, d: &Deal) {
    cheap(s, d); missed(s, d);
}
fn cheap_reverted(s: &mut Script, d: &Deal) {
    cheap(s, d); reverted(s, d);
}
fn part(s: &mut Script, _: &Deal) {
    s.depth = Some(Decimal::from(400));
}
/// Часть не вошла, а на кошельке меньше учёта.
fn part_missed(s: &mut Script, d: &Deal) {
    part(s, d);
    s.coin = Decimal::from(900);
    missed(s, d);
}
fn late(s: &mut Script, _: &Deal) {
    (s.coin, s.landed) = (Decimal::ZERO, true);
}
/// Прежняя попытка продала часть, остаток не входит.
fn late_part(s: &mut Script, d: &Deal) {
    (s.coin, s.landed, s.part) = (Decimal::from(500), true, Some(Decimal::from(400)));
    missed(s, d);
}

/// Продажа за R — как есть, и с отказом: обе котировки рядом, выбор, путь домой, ордер за валюту сети.
#[test]
fn return_currency_and_then_net_money() {
    assert_eq!(run("за R", How::Entry, "wait", plain, for_return_currency), [true]);
    for (name, how) in [("за R отказана, затем D", How::Entry), ("по рынку: за R отказана, затем D", How::Market), ("кнопка: за R отказана, затем D", How::Button)] {
        assert_eq!(run(name, how, "wait", refused, for_return_currency), [false, true], "{name}");
    }
}

macro_rules! cases {
    ($($f:ident: $name:literal, $how:ident, $mode:literal, $tweak:ident;)*) => {$(
        #[test]
        fn $f() {
            go($name, How::$how, $mode, $tweak);
        }
    )*};
}

cases! {
    entry: "первая", Entry, "wait", plain;
    entry_missed: "первая, не вошла", Entry, "wait", missed;
    entry_reverted: "первая, откат", Entry, "wait", reverted;
    entry_stuck_wait: "первая, невыгодно, ожидание, не вошла", Entry, "wait", cheap_missed;
    entry_stuck_limit: "первая, невыгодно, порог, не вошла", Entry, "loss_limit", cheap_missed;
    entry_stuck_relay: "первая, невыгодно, перегон, не вошла", Entry, "relay", cheap_missed;
    after_relay_missed: "после перегона, не вошла", AfterRelay, "wait", missed;
    market_missed: "по рынку, не вошла", Market, "wait", missed;
    market_reverted: "по рынку, откат", Market, "loss_limit", reverted;
    button: "кнопка", Button, "wait", plain;
    button_missed: "кнопка, не вошла", Button, "wait", missed;
    relay: "продать и перегнать", Relay, "wait", plain;
    relay_missed: "продать и перегнать, не вошла", Relay, "wait", missed;
    relay_part_sold: "продать и перегнать, часть", Relay, "wait", part;
    relay_part_missed: "продать и перегнать, часть, не вошла", Relay, "wait", part_missed;
    part_of_the_button: "часть кнопкой, не вошла", Part, "wait", part_missed;
    mode_wait: "ожидание, не вошла", Mode, "wait", cheap_missed;
    mode_wait_reverted: "ожидание, откат", Mode, "wait", cheap_reverted;
    mode_limit: "порог, не вошла", Mode, "loss_limit", cheap_missed;
    mode_limit_reverted: "порог, откат", Mode, "loss_limit", cheap_reverted;
    mode_relay: "перегон, не вошла", Mode, "relay", missed;
    mode_relay_reverted: "перегон, откат", Mode, "relay", reverted;
    reselect_missed: "повторный выбор выхода, не вошла", Reselect, "relay", missed;
    reselect_late: "повторный выбор выхода, вошла прежняя", Reselect, "relay", late;
    late_sale: "сверка, вошла прежняя", Reconcile, "wait", late;
    late_part_missed: "сверка, вошла часть, остаток не вошёл", Reconcile, "wait", late_part;
    press_sell: "«Продать сейчас»", PressSell, "wait", plain;
    press_sell_missed: "«Продать сейчас», не вошла", PressSell, "wait", missed;
    press_relay: "«Продать и перегнать»", PressRelay, "wait", plain;
    press_relay_part: "«Продать и перегнать», часть, не вошла", PressRelay, "wait", part_missed;
}
