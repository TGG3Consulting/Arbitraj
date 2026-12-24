//! Файл: tests/return_624_common/mod.rs
//! Что делает: общее для тестов решения 624 (возврат USDT после перезапуска и «дольше срока»): настоящее ядро (SQLite во
//! временной папке) и площадки, повторяющие запись (tests/replay_587_common): перевод 58.69 USDT (0x3263…0835, блок
//! 129702236), сеть USDT BEP20 BingX, комиссия 0.15 — ушло 58.84. Хвост хеша — вид из записанного ответа MEXC 19–23.12.2026
//! (txId «0x8834…9ac9:1»); сам хеш там обрезан, поэтому хвост приставлен к записанному хешу — параметр теста.
//! Кто вызывает: tests/core_return_restart_624.rs, core_return_late_624.rs, core_return_live_624.rs, core_return_term_624.rs.
//! От чего зависит: arb::core, tests/{sold_587_common, usdt277_common, receipts_common, replay_587_common}.
#![allow(dead_code)]

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use arb::core::Core;
use arb::core::cash_accepted::mark;
use arb::core::cash_return_parts::put;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::cash_transfer::clue;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::core::types::{Cost, CostKind, Transfer, TransferStatus};
use arb::settings::value::Scope;
use arb::storage::journal::Journal;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::replay_587_common::{Moved, Replay, Seek, Tape};
use crate::sold_587_common::base::{dir, entries, start_with};
use crate::sold_587_common::{d, jct};
use crate::usdt277_common::{USDT, usdt, v};
use crate::{receipts_common, stand};

pub const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";

/// Записанный перевод USDT; tail — хвост хеша.
pub fn moved(tail: &str) -> Option<Moved> {
    let all = receipts_common::result(&receipts_common::load("responses.json"), "receipts 129702236");
    let r = all.as_array().unwrap().iter().find(|r| r["transactionHash"] == HASH).unwrap().clone();
    let log = &r["logs"][0];
    let token: alloy_primitives::Address = log["address"].as_str().unwrap().parse().unwrap();
    assert_eq!((token, r["status"].as_str()), (USDT, Some("0x1")));
    let units = i128::from_str_radix(log["data"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
    Some(Moved { hash: format!("{HASH}{tail}"), credited: Decimal::from_i128_with_scale(units, 18) })
}

pub fn tape(tail: &str) -> Tape {
    Tape { coin: Some(Decimal::ZERO).into(), moved: moved(tail), cash: d("58.84").into(), ..Default::default() }
}

/// Получатель, которому приход пока не виден.
pub fn hidden_credit() -> Tape {
    Tape { seek: Seek { hold: true.into(), ..Default::default() }, ..tape("") }
}

/// Ядро на базе в папке; срок перевода — max секунд. Извещения включены, Telegram не настроен: каждое — запись журнала.
pub async fn up(path: &Path, max: u64, tapes: (Tape, Tape)) -> (Core, Journal, Replay, Replay) {
    up_with(path, max, tapes, vec![]).await
}

/// То же, круг сверки — раз в секунду: после срока бот ищет дальше.
pub async fn up_checking(path: &Path, max: u64, tapes: (Tape, Tape)) -> (Core, Journal, Replay, Replay) {
    up_with(path, max, tapes, vec![("ledger.reconcile_interval_s", json!(1)), ("ledger.reconcile_confirm_rounds", json!(100))]).await
}

type More = Vec<(&'static str, Value)>;

async fn up_with(path: &Path, max: u64, tapes: (Tape, Tape), more: More) -> (Core, Journal, Replay, Replay) {
    let mut journal = None;
    let start = async |mut set: Vec<(&'static str, Scope, serde_json::Value)>| {
        for code in ["usdt.not_returned", "usdt.relayed", "exec.transfer_slow", "deal.closed"] {
            set.push(("notify.event.enabled", Scope::Event(code.into()), json!(true)));
        }
        set.extend(more.into_iter().map(|(name, val)| (name, Scope::Global, val)));
        let (core, j) = start_with(path, None, set).await;
        journal = Some(j);
        core
    };
    // Круг поиска раз в секунду: площадки теста подключаются между кругами, а не посреди круга.
    let extra = vec![(None, "transfer.max_time_s", json!(max)), (None, "risk.outcome_poll_s", json!(1))];
    let (core, cex, dex) = stand::stand(start, extra, tapes).await;
    (core, journal.unwrap(), cex, dex)
}

/// Закрытая сделка: возврат 58.84 USDT с BingX на DEX «идёт».
pub fn going(id: &str) -> Deal {
    going_sum(id, d("58.84"))
}

/// То же с другой суммой возврата.
fn going_sum(id: &str, amount: Decimal) -> Deal {
    let mut x = jct(id);
    (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bsc_dex"), v("bingx"), v("bingx"));
    x.sells[0].request.venue = v("bingx");
    (x.step, x.qty, x.result_usd) = (Step::Closed, Decimal::ZERO, Some(d("5")));
    x.closed_notice = Some("продана".into());
    put(&mut x, UsdtReturn::Pending { amount, from: v("bingx"), to: v("bsc_dex") });
    x
}

/// Вывод, принятый BingX.
pub fn accepted_by_venue() -> Transfer {
    let fee = Some(Cost::new(CostKind::WithdrawFee, d("0.15"), "USDT", false));
    let (status, network) = (TransferStatus::Pending, "BEP20".into());
    let (venue, venue_ref, updated_at) = (v("bingx"), "w587".into(), chrono::Utc::now());
    Transfer { venue, asset: usdt(), network, amount: d("58.84"), status, venue_ref, tx_hash: None, fee, updated_at }
}

/// Запись «вывод принят» в базе; known — новой сборки, с ID и хешем.
pub async fn withdrawn(core: &Core, id: &str, sum: Decimal, known: bool) {
    save(core, &going_sum(id, sum)).await;
    let relay = format!("{id}u");
    mark(core, &relay, &v("bingx"), sum).await;
    if known {
        clue::sent(core, &relay, &accepted_by_venue(), (&usdt(), &usdt()));
        let tx = HASH.to_string();
        arb::core::cash_transfer::stage(core, &relay, arb::core::cash_transfer::Stage::OnChain { tx });
    }
    let written = |x: &Deal| x.usdt_accepted.first().is_some_and(|a| a.clue.tx.is_some() == known);
    for _ in 0..200 {
        let all: Vec<Deal> = arb::core::persist::load(&core.inner.deps.db, "deal").await.unwrap();
        if all.iter().any(|x| x.id == id && written(x)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{id}: след вывода не записан");
}

/// База прошлого запуска: сделки ids с принятым выводом.
pub async fn before(name: &str, ids: &[&str], known: bool) -> std::path::PathBuf {
    before_sums(name, &ids.iter().map(|id| (*id, d("58.84"))).collect::<Vec<_>>(), known).await
}

/// То же, у каждой сделки своя сумма вывода.
pub async fn before_sums(name: &str, list: &[(&str, Decimal)], known: bool) -> std::path::PathBuf {
    let path = dir(name);
    let (core, _) = start_with(&path, None, vec![]).await;
    for (id, sum) in list {
        withdrawn(&core, id, *sum, known).await;
    }
    path
}

pub fn yesterday() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now() - chrono::Duration::days(1)
}

/// Строка истории выводов MEXC: живая запись MOEW 29.11.2026 (status 7), монета — USDT, комиссия 1, вывод — вчера; номер перевода, сумма, хеш и
/// хвост txId — параметры, сеть — как у площадки теста.
pub fn mexc_row(relay: &str, sum: Decimal, hash: &str, tail: &str) -> Value {
    let text = std::fs::read_to_string("tests/data/base_circle_2026-11-29/mexc_withdraw_history_moew.json").unwrap();
    let all: Value = serde_json::from_str(&text).unwrap();
    let mut row = all.as_array().unwrap().last().unwrap()["m"][0].clone();
    let (id, own) = (format!("id-{relay}"), format!("w079790970{relay}").chars().take(32).collect::<String>());
    row["applyTime"] = json!(yesterday().timestamp_millis());
    let (coin, net, fee, tx) = ("USDT".into(), "BEP20".into(), "1".into(), format!("{hash}{tail}"));
    let known = [("id", id), ("withdrawOrderId", own), ("coin", coin), ("netWork", net), ("transactionFee", fee)];
    for (k, x) in known.into_iter().chain([("amount", sum.to_string()), ("transHash", hash.into()), ("txId", tx)]) {
        row[k] = json!(x);
    }
    row
}

pub fn ended(x: &Deal) -> bool {
    matches!(x.usdt_return, Some(UsdtReturn::Done { .. } | UsdtReturn::NotReturned { .. }))
}

pub fn credited(x: &Deal) -> Decimal {
    match &x.usdt_return {
        Some(UsdtReturn::Done { credited, .. }) => *credited,
        other => panic!("{}: ждали «вернулись»: {other:?}; {:?}", x.id, x.timeline.last()),
    }
}

pub fn not_returned(x: &Deal) -> String {
    match &x.usdt_return {
        Some(UsdtReturn::NotReturned { why, maybe_sent: Some(true), .. }) => why.clone(),
        other => panic!("{}: ждали «не вернулись, мог уйти»: {other:?}", x.id),
    }
}

/// Сколько раз извещали о событии (записей не меньше n ждёт до 10 с, затем смотрит, не пришло ли лишних).
pub async fn notified(j: &Journal, title: &str, n: usize) -> usize {
    let text = format!("«{title}");
    for _ in 0..500 {
        if entries(j, "notify", &text).await.len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    entries(j, "notify", &text).await.len()
}

/// Ни одного запроса вывода: деньги второй раз не ушли.
pub fn nothing_sent(venues: [&Replay; 2]) {
    for x in venues {
        assert_eq!(x.tape.tried.load(Ordering::SeqCst), 0, "{}", x.id.0);
    }
}
