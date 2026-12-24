//! Файл: tests/core_stop_wait_621.rs
//! Что проверяет: решение 621 — выход из шага «Перевод» кнопкой «Прекратить ожидание» и позднее зачисление. Площадки —
//! tests/replay_587_common; сеть CAKE BEP20 BingX записанная (config_getall.json, комиссия 0.2), хеш — записанного перевода
//! 0x3263…0835; монета, суммы и срок (1 с) — параметр теста. Шаг сделки после выхода ставится так же, как в executor.rs.
//! - кнопка появляется у перевода дольше нормы; одного подтверждения мало; база не приняла запись — ждём дальше;
//! - после выхода сделка остановлена, продать монеты в пути нельзя, ни одного ордера и нового вывода;
//! - монеты пришли — внесены один раз, сделка остановлена на получателе;
//! - продано вручную раньше прихода — учёт прихода не считает, деньги сами не едут.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{usdt_return_common, usdt277_common, replay_587_common}.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;
mod usdt_return_common;

use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::address;
use arb::core::Core;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::cash_transfer::find::round;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::{finish, save};
use arb::core::manual_own::stop_late::place;
use arb::core::op_error::OpError;
use arb::core::transfers::send_trade;
use arb::core::types::*;
use arb::gateway::contract::VenueKind;
use arb::storage::journal::Journal;
use replay_587_common::{Moved, Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use tokio::task::JoinHandle;
use usdt_return_common::{dir, doge, start_with, wait_entries};
use usdt277_common::v;

const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";
const LONG: Duration = Duration::from_secs(20);

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn cake() -> Asset {
    let contract = Some(address!("0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"));
    Asset { chain: None, ticker: "CAKE".into(), contract }
}

fn tape(moved: bool) -> Tape {
    let moved = moved.then(|| Moved { hash: HASH.into(), credited: d("9.8") });
    Tape { coin: Some(d("10")).into(), cash: d("100").into(), moved, ..Default::default() }
}

struct Case {
    core: Core,
    cex: Replay,
    journal: Journal,
    task: JoinHandle<Result<(), OpError>>,
    id: &'static str,
}

/// Сделка BingX → DEX: 10 CAKE выведены, DEX их не видит; ждёт дольше нормы (1 с) — запись на экране.
async fn stuck(path: &Path, id: &'static str) -> Case {
    let extra = vec![(Some("bsc_dex"), "transfer.max_time_s", json!(1))];
    let mut journal = None;
    let start = async |set| {
        let (core, j) = start_with(path, None, set).await;
        journal = Some(j);
        core
    };
    let (core, cex, _) = stand::stand(start, extra, (tape(true), tape(false))).await;
    let mut x = doge(id);
    x.direction = Direction { asset: cake(), buy_on: v("bingx"), sell_on: v("bsc_dex") };
    (x.at, x.transit_to, x.step) = (v("bingx"), Some(v("bsc_dex")), Step::Transfer);
    (x.qty, x.proceeds, x.dex_account) = (d("10"), Decimal::ZERO, Some(DexAccountId("w1".into())));
    x.sells.clear();
    save(&core, &x).await;
    let c = core.clone();
    let task = tokio::spawn(async move {
        let mut gas = vec![];
        let way = (v("bingx"), v("bsc_dex"));
        send_trade(&c, id, (&way.0, &way.1), &cake(), d("10"), &mut gas).await.map(|_| ())
    });
    let case = Case { core, cex, journal: journal.unwrap(), task, id };
    for _ in 0..400 {
        if case.row().is_some() {
            return case;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("записи «дольше нормы» нет");
}

impl Case {
    fn row(&self) -> Option<ManualRecord> {
        self.core.manual_records().into_iter().find(|r| r.kind == RecordKind::TransferWait)
    }

    fn deal(&self) -> Deal {
        self.core.deals().into_iter().find(|x| x.id == self.id).unwrap()
    }

    async fn press(&self, action: ManualAction) -> Result<String, String> {
        let (source, by) = (CommandSource::Ui, Some("тест".into()));
        self.core.command(ManualCommand { action, source, by, at: chrono::Utc::now() }).await
    }

    /// Дважды подтверждённая остановка; дальше — как executor.rs unknown.
    async fn stop(&mut self) {
        let r = self.row().unwrap();
        let first = r.button("stop_wait").unwrap().action.clone();
        let e = self.press(first.clone()).await.unwrap_err();
        assert!(e.contains("второе подтверждение") && !self.task.is_finished(), "{e}");
        self.press(r.second(&first).unwrap().action).await.unwrap();
        let e = tokio::time::timeout(LONG, &mut self.task).await.unwrap().unwrap().unwrap_err();
        assert!(e.outcome_unknown() && e.message.contains("прекращено человеком"), "{e}");
        assert!(self.row().is_none(), "записи ожидания больше нет");
        let mut x = self.deal();
        finish(&self.core, &mut x, Step::Halted, &e.message).await;
        assert_eq!(place(self.id), Some(v("bsc_dex")));
    }

    /// Монеты дошли: DEX теперь отвечает записанным переводом. Ждёт строку журнала.
    async fn arrive(&self, line: &str) {
        let dex = Replay::new("bsc_dex", VenueKind::Dex, tape(true));
        self.core.inner.deps.gw.register(Arc::new(dex)).await;
        round(&self.core);
        assert_eq!(wait_entries(&self.journal, "core.transfer_stop", line, LONG).await.len(), 1, "{line}");
        round(&self.core);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(wait_entries(&self.journal, "core.transfer_stop", line, LONG).await.len(), 1, "второй раз не вносится");
    }

    /// (ордеров, выводов) — бот сам ничего не отправлял, кроме первого вывода.
    fn asked(&self) -> (usize, usize) {
        (self.cex.asked(), self.cex.tape.tried.load(Ordering::SeqCst))
    }
}

#[tokio::test]
async fn late_coins_are_booked_once_and_nothing_is_sent() {
    let mut c = stuck(&dir("621late"), "s1CAKE").await;
    c.stop().await;
    let r = c.core.manual_records().into_iter().find(|r| r.kind == RecordKind::Halted).unwrap();
    assert!(r.button("sell_now").unwrap().disabled.as_deref().unwrap().contains("в пути"));
    for a in [ManualAction::SellHalted { deal_id: c.id.into() }, ManualAction::SellHaltedReturn { deal_id: c.id.into() }] {
        assert!(c.press(a).await.unwrap_err().contains("в пути"));
    }
    c.arrive("после остановки ожидания").await;
    let x = c.deal();
    assert_eq!((x.step, x.at.clone(), x.transit_to.clone(), x.qty), (Step::Halted, v("bsc_dex"), None, d("9.8")));
    assert_eq!((x.transfers.len(), place(c.id), c.asked()), (2, None, (0, 1)));
}

#[tokio::test]
async fn sold_by_hand_first_then_arrival_changes_nothing() {
    let mut c = stuck(&dir("621sold"), "s2CAKE").await;
    c.stop().await;
    c.press(ManualAction::SoldManually { deal_id: c.id.into(), usdt: "50".into() }).await.unwrap();
    let before = c.deal();
    assert_eq!((before.step, before.proceeds, before.qty), (Step::Closed, d("50"), Decimal::ZERO));
    assert!(matches!(&before.usdt_return, Some(UsdtReturn::NotReturned { at, .. }) if *at == v("bsc_dex")), "{:?}", before.usdt_return);
    c.arrive("сделка уже закрыта").await;
    let after = c.deal();
    assert_eq!((after.proceeds, after.qty, after.result_usd, after.step), (before.proceeds, before.qty, before.result_usd, before.step));
    assert_eq!(c.asked(), (0, 1), "деньги сами не едут");
}

#[tokio::test]
async fn refused_record_keeps_waiting() {
    let path = dir("621base");
    let c = stuck(&path, "s3CAKE").await;
    let db = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("CREATE TRIGGER stop_621 BEFORE INSERT ON core_state WHEN NEW.kind = 'transfer_late' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END").unwrap();
    let e = c.press(ManualAction::StopTransferWait { deal_id: c.id.into(), sure: true }).await.unwrap_err();
    assert!(e.contains("ожидание продолжается"), "{e}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!c.task.is_finished() && c.row().is_some() && place(c.id).is_none());
    c.task.abort();
}
