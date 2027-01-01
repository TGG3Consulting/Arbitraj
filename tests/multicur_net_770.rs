//! Файл: tests/multicur_net_770.rs
//! Что делает: решение 770, П0.4 (С7) — деньги сделки биржа ↔ биржа едут по сети её монеты и на старой базе; у монеты BSC сеть не
//! указана — всё прежнее. Сделка помнит своё правило (Deal.cash_net): открытая прежней сборкой доводится по сети по умолчанию,
//! и её вывод ищется там же. Сети и адреса — записанные справочники BingX и MEXC 2026-11-21; ответы бирж на вывод составлены.
//! Кто вызывает: cargo test. От чего зависит: arb::core (cex_net, cash_chain, net_cash, ledger, cash_return*), multicur_net_common,
//! t533_common. Настройки: ставит тест.

mod multicur_ledger_common;
mod multicur_net_common;
mod t533_common;

use std::time::Duration;

use arb::core::cash_accepted::Accepted;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::cash_return_state::restart::{Batch, part};
use arb::core::cex_net::{self, Own};
use arb::core::deal::{Deal, Step};
use arb::core::types::*;
use arb::core::{Core, cash_chain, cash_return, cash_return_attempt, cash_return_parts, ledger, net_cash, transfers};
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::Value;

use multicur_net_common::{Asked, BASE, Bot, ETHEREUM, SUM};
use t533_common::{USDT_BSC, dir, v};

/// Новая сделка: куплено на mexc, продаём на `to`.
fn opened(core: &Core, chain: Option<ChainId>, to: &str) -> Deal {
    let way = Direction { sell_on: v(to), ..dir(chain) };
    let mut d = ledger::open(core, &way, Value::Null, Decimal::ZERO, None);
    // Монета продана на bingx: у продажи на DEX — это третья биржа.
    (d.at, d.step) = (v("bingx"), Step::Closed);
    d
}

fn put(core: &Core, d: &Deal) {
    core.inner.deals.lock().unwrap().insert(d.id.clone(), d.clone());
}

/// Попытка возврата bingx → mexc: в какую сеть бот просил вывод (имя у биржи, сеть монеты). Вывод биржа отклоняет.
async fn returns(core: &Core, asked: &Asked, d: &Deal) -> (String, Option<String>) {
    put(core, d);
    asked.lock().unwrap().clear();
    let sum = Decimal::from(SUM);
    let (from, to) = (v("bingx"), v("mexc"));
    let sent = Box::pin(cash_return_attempt::attempt(core, &d.id, sum, (&from, &to), "u", arb::core::cash_return::Who::Bot));
    let why = tokio::time::timeout(Duration::from_secs(30), sent).await.expect("попытка кончилась").unwrap_err();
    let rows = asked.lock().unwrap().clone();
    let [("вывод", at, net, chain)] = &rows[..] else { panic!("{rows:?}: {why}") };
    assert_eq!(at, "bingx");
    (net.clone(), chain.clone())
}

fn own_net(bot: Bot) -> (String, Option<String>) {
    (bot.names[0].into(), Some(bot.net.into()))
}

/// Запись прежней сборки: поля cash_net в ней нет.
fn previous_build(d: &Deal) -> Deal {
    let mut x = serde_json::to_value(d).unwrap();
    assert!(x.as_object_mut().unwrap().remove("cash_net").is_some(), "у новой сделки поле есть");
    serde_json::from_value(x).unwrap()
}

#[tokio::test]
async fn legacy_base_uses_coin_net() {
    for bot in [ETHEREUM, BASE] {
        let (core, _) = bot.core(&format!("770-net-coin-{}", bot.net), false).await;
        let way = dir(Some(bot.chain()));
        assert_eq!(cash_chain::of_dir(&core, &way).unwrap(), Some(bot.chain()));
        assert_eq!(net_cash::of_dir(&core, &way).unwrap(), bot.cash);
        let own = Own::Coin(way.asset.chain.as_ref());
        let cash = cash_return::route_asset(&core, &way.sell_on, &way.buy_on, own).unwrap();
        assert_eq!((cash.chain.as_ref(), cash.ticker.as_str()), (Some(&bot.chain()), bot.cash));
        for (id, name) in ["bingx", "mexc"].into_iter().zip(bot.names) {
            assert_eq!(transfers::network(&core, &cash, &v(id)).unwrap(), name);
        }
    }
}

/// В группе сделка прежней сборки (её деньги едут по сети по умолчанию) и новая (по сети монеты): одним выводом их не вернуть — у каждой своя сеть.
#[tokio::test]
async fn old_and_new_deal_return_by_own_nets() {
    use arb::core::coin_group;
    let (core, asked) = ETHEREUM.core("770-net-group", false).await;
    t533_common::set(&core, "usdt_return.mode", Scope::Global, serde_json::json!("per_trade")).await;
    let new = opened(&core, Some(ETHEREUM.chain()), "bingx");
    coin_group::join(&core, &new.id);
    for (i, mut x) in [new.clone(), previous_build(&new)].into_iter().enumerate() {
        x.id = format!("{}{}", new.id, if i == 0 { "" } else { "B" });
        (x.step, x.group) = (Step::Selling, Some(Box::new(arb::core::deal_group::DealGroup::new(&new.id))));
        x.sells = vec![multicur_ledger_common::fill("bingx", &x.direction.asset, Cash::Base, Side::Sell, "1", &SUM.to_string(), &[])];
        x.proceeds = Decimal::from(SUM);
        ledger::save(&core, &x).await;
        ledger::finish(&core, &mut x, Step::Closed, "продано").await;
        assert!(x.group.as_ref().unwrap().wait.is_some(), "{:?}", x.timeline);
    }
    asked.lock().unwrap().clear();
    coin_group::dropped(&core, &arb::core::coin_key::CoinKey::of(&new.direction.asset), &new.id);
    for _ in 0..500 {
        if asked.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut nets: Vec<Option<String>> = asked.lock().unwrap().iter().filter(|x| x.0 == "вывод").map(|x| x.3.clone()).collect();
    nets.sort();
    assert_eq!(nets, [None, Some("ethereum".to_string())]);
}

/// Имени сети нет: отказ советует ту настройку, которую площадка и читает, — биржа свою по сети, кошелёк DEX — venue.bsc_network при любой сети.
#[tokio::test]
async fn missing_name_of_the_net_names_the_right_setting() {
    let (core, _) = ETHEREUM.core("770-net-advice", false).await;
    let asset = Asset { ticker: "NOPE".into(), chain: Some(ETHEREUM.chain()), contract: Some(alloy_primitives::Address::repeat_byte(0x7e)) };
    for (id, key) in [("bingx", "venue.ethereum_network"), ("ethereum_dex", "venue.bsc_network")] {
        core.inner.deps.settings.set(key, Scope::Venue(id.into()), None, "тест").await.unwrap();
        let e = transfers::network(&core, &asset, &v(id)).unwrap_err();
        assert!(e.starts_with(&format!("{id}: нет имени сети ethereum")) && e.contains(&format!("задайте {key} площадки")), "{e}");
    }
}

#[tokio::test]
async fn legacy_bsc_net_unchanged() {
    let (core, asked) = ETHEREUM.core("770-net-bsc", false).await;
    let way = dir(None);
    assert_eq!(cash_chain::of_dir(&core, &way).unwrap(), None);
    let cash = cash_return::route_asset(&core, &way.sell_on, &way.buy_on, Own::Coin(None)).unwrap();
    assert_eq!((cash.chain, cash.contract), (None, Some(USDT_BSC)));
    let d = opened(&core, None, "bingx");
    assert!(!serde_json::to_string(&d).unwrap().contains("cash_net"), "запись бота BSC прежняя");
    assert_eq!(returns(&core, &asked, &d).await, ("BEP20".into(), None));
}

/// Бот Ethereum: 1000 USDT прежней сборки приняты к выводу по BSC, следа нет. После обновления бот ищет и повторяет по BSC.
#[tokio::test]
async fn old_deal_keeps_old_net() {
    let (core, asked) = ETHEREUM.core("770-net-old", false).await;
    let new = opened(&core, Some(ETHEREUM.chain()), "bingx");
    for (mut d, id, want) in [(previous_build(&new), "old", ("BEP20".into(), None)), (new, "new", own_net(ETHEREUM))] {
        d.id = format!("{id}SKATE");
        assert_eq!(returns(&core, &asked, &d).await, want, "{id}: повтор");
        let sum = Decimal::from(SUM);
        let relay = format!("{}u", d.id);
        let going = UsdtReturn::Pending { amount: sum, from: v("bingx"), to: v("mexc"), cur: None, no: None, unasked: false };
        cash_return_parts::put(&mut d, going);
        let clue = Default::default();
        d.usdt_accepted = vec![Accepted { relay, from: v("bingx"), qty: sum, part: sum, clue, checking: false, cur: None, no: None }];
        asked.lock().unwrap().clear();
        let mut batch = Batch::default();
        assert!(part(&core, &mut d, &mut batch));
        put(&core, &d);
        batch.start(&core);
        let done = || matches!(core.inner.deals.lock().unwrap()[&d.id].usdt_return, Some(UsdtReturn::Done { .. }));
        for _ in 0..300 {
            if done() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let rows = asked.lock().unwrap().clone();
        assert!(done(), "{id}: вывод не найден: {rows:?}");
        assert!(rows.iter().all(|r| (r.0, r.2.clone(), r.3.clone()) == ("поиск", want.0.clone(), want.1.clone())), "{id}: {rows:?}");
        assert!(!rows.is_empty(), "{id}: биржу спросили");
    }
}

/// Куплено на mexc, план — продажа на DEX, а продано на третьей бирже bingx: выручка идёт биржа → биржа по сети монеты.
#[tokio::test]
async fn third_exchange_return_uses_coin_net() {
    for bot in [ETHEREUM, BASE] {
        let (core, asked) = bot.core(&format!("770-net-third-{}", bot.net), false).await;
        let mut d = opened(&core, Some(bot.chain()), &format!("{}_dex", bot.net));
        d.dex_account = Some(DexAccountId("w1".into()));
        assert_eq!(d.cash_net, Some(bot.chain()));
        assert_eq!(returns(&core, &asked, &d).await, own_net(bot), "{}", bot.net);
    }
}

#[tokio::test]
async fn new_base_deal_uses_coin_net() {
    let (core, asked) = BASE.core("770-net-new-base", true).await;
    let d = opened(&core, Some(BASE.chain()), "bingx");
    assert_eq!(d.cash_net, None, "новая база: поле не пишется — сеть монеты есть всегда");
    assert_eq!(cex_net::of_deal(&core.inner.deps.settings, &d), Some(&BASE.chain()));
    assert_eq!(returns(&core, &asked, &d).await, own_net(BASE));
}

/// Круг DEX ↔ DEX денег между площадками не возит — запись прежняя.
#[tokio::test]
async fn circle_record_unchanged() {
    let (core, _) = BASE.core("770-net-circle", false).await;
    let way = Direction { buy_on: v("base_dex"), sell_on: v("base_dex"), ..dir(Some(BASE.chain())) };
    assert_eq!(ledger::open(&core, &way, Value::Null, Decimal::ZERO, None).cash_net, None);
}

/// Где сделки нет (перегон «отдельно», ручной перевод, сверка), старая база — по-прежнему сеть и валюта по умолчанию.
#[tokio::test]
async fn single_currency_sources_unchanged() {
    let nets = [("venue.bsc_network", ["BEP20", "BSC"]), ("venue.base_network", ["BASE", "BASE"])];
    let dexes = [("bsc_dex", "bsc", "USDT"), ("base_dex", "base", "USDC")];
    let core = t533_common::core("770-net-sources", false, "USDT", &nets, &dexes).await;
    t533_common::set(&core, "dex.default_chain", Scope::Global, "bsc".into()).await;
    t533_common::feed(&core, "USDT", None);
    assert_eq!(cex_net::by_cash(&core, &[&v("bingx"), &v("mexc")]).unwrap(), None);
    let cash = cash_return::route_asset(&core, &v("bingx"), &v("mexc"), Own::Free).unwrap();
    assert_eq!((cash.chain, cash.contract), (None, Some(USDT_BSC)));
    assert_eq!(net_cash::of_venue(&core, &v("bingx")).unwrap(), "USDT");
    // Там, где сделка есть, валюта — её сети: на бирже — сети денег, на DEX — самой DEX.
    let d = opened(&core, Some(BASE.chain()), "bingx");
    let of = |at: &str| net_cash::of_deal(&core, &d, &v(at)).unwrap();
    assert_eq!((of("bingx"), of("base_dex"), of("bsc_dex")), ("USDC".into(), "USDC".into(), "USDT".into()));
}

/// Пересчёт без ядра («без потолка», прогон) берёт ту же сеть, что бот.
#[tokio::test]
async fn recompute_uses_same_net() {
    let (core, _) = BASE.core("770-net-recompute", false).await;
    for chain in [None, Some(BASE.chain())] {
        for sell_on in ["bingx", "base_dex"] {
            let way = Direction { sell_on: v(sell_on), ..dir(chain.clone()) };
            assert_eq!(cash_chain::by_coin(way.asset.chain.as_ref()), cash_chain::of_dir(&core, &way).unwrap(), "{way:?}");
        }
    }
}
