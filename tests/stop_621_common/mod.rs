//! Файл: tests/stop_621_common/mod.rs
//! Что делает: общее для тестов решения 621 — сделка BingX → DEX, чьи монеты выведены, а DEX их не видит. Площадки —
//! tests/replay_587_common; сеть CAKE BEP20 BingX записанная (config_getall.json, комиссия 0.2), хеш — записанного перевода
//! 0x3263…0835; монета, суммы и срок (1 с) — параметр теста.
//! Кто вызывает: tests/core_stop_{wait,race,notice,end}_621.rs. От чего зависит: arb::core, tests/{replay_587_common,
//! usdt_return_common, usdt277_common}.

#![allow(dead_code)]

use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::address;
use arb::core::Core;
use arb::core::cash_transfer::find::round;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::{finish, save};
use arb::core::manual_own::stop_book::{KIND, Late, place};
use arb::core::op_error::OpError;
use arb::core::transfers::send_trade;
use arb::core::types::*;
use arb::gateway::contract::VenueKind;
use arb::storage::journal::Journal;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::task::JoinHandle;

use crate::replay_587_common::shop::Status;
use crate::replay_587_common::{Moved, Replay, Tape};
use crate::stand;
use crate::usdt_return_common::{doge, start_with, wait_entries};
use crate::usdt277_common::v;

pub const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";
pub const LONG: Duration = Duration::from_secs(20);

pub fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

pub fn cake() -> Asset {
    let contract = Some(address!("0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"));
    Asset { chain: None, ticker: "CAKE".into(), contract }
}

/// Площадка с записанным переводом; без него — «депозита ещё нет».
pub fn tape(moved: bool) -> Tape {
    let status = if moved { Status::Sent } else { Status::Absent };
    let moved = moved.then(|| Moved { hash: HASH.into(), credited: d("9.8") });
    Tape { coin: Some(d("10")).into(), cash: d("100").into(), moved, status: status.into(), ..Default::default() }
}

pub struct Case {
    pub core: Core,
    pub cex: Replay,
    pub journal: Journal,
    pub task: JoinHandle<Result<(), OpError>>,
    pub id: &'static str,
}

/// Ядро: норма перевода на DEX — 1 с. Возвращает: ядро, BingX, журнал.
pub async fn begin(path: &Path, tapes: (Tape, Tape)) -> (Core, Replay, Journal) {
    let extra = vec![(Some("bsc_dex"), "transfer.max_time_s", json!(1))];
    let mut journal = None;
    let start = async |set| {
        let (core, j) = start_with(path, None, set).await;
        journal = Some(j);
        core
    };
    let (core, cex, _) = stand::stand(start, extra, tapes).await;
    (core, cex, journal.unwrap())
}

/// Сделка BingX → DEX: 10 CAKE выводятся (шаг и получатель — как ставит executor.rs).
pub async fn send(path: &Path, id: &'static str, tapes: (Tape, Tape)) -> Case {
    let (core, cex, journal) = begin(path, tapes).await;
    let mut x = doge(id);
    x.direction = Direction { asset: cake(), buy_on: v("bingx"), sell_on: v("bsc_dex"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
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
    Case { core, cex, journal, task, id }
}

/// То же, и DEX монет не видит: ждёт дольше нормы — запись на экране.
pub async fn stuck(path: &Path, id: &'static str, cex: Tape) -> Case {
    let case = send(path, id, (cex, tape(false))).await;
    for _ in 0..400 {
        if case.row().is_some() {
            return case;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("записи «дольше нормы» нет");
}

impl Case {
    pub fn row(&self) -> Option<ManualRecord> {
        self.core.manual_records().into_iter().find(|r| r.kind == RecordKind::TransferWait && r.deal_id == self.id)
    }

    pub fn deal(&self) -> Deal {
        self.core.deals().into_iter().find(|x| x.id == self.id).unwrap()
    }

    pub async fn press(&self, action: ManualAction) -> Result<String, String> {
        let (source, by) = (CommandSource::Ui, Some("тест".into()));
        self.core.command(ManualCommand { action, source, by, at: chrono::Utc::now() }).await
    }

    /// Дважды подтверждённая остановка: круг ожидания вышел, шаг сделки ещё «Перевод».
    pub async fn stop(&mut self) {
        let r = self.row().unwrap();
        let first = r.button("stop_wait").unwrap().action.clone();
        let e = self.press(first.clone()).await.unwrap_err();
        assert!(e.contains("второе подтверждение") && !self.task.is_finished(), "{e}");
        self.press(r.second(&first).unwrap().action).await.unwrap();
        let e = tokio::time::timeout(LONG, &mut self.task).await.unwrap().unwrap().unwrap_err();
        assert!(e.outcome_unknown() && e.message.contains("прекращено человеком"), "{e}");
        assert!(self.row().is_none(), "записи ожидания больше нет");
        assert_eq!(place(self.id), Some(v("bsc_dex")));
    }

    /// Дальше — как executor.rs unknown: сделка остановлена.
    pub async fn halt(&self) {
        finish(&self.core, &mut self.deal(), Step::Halted, "исход неизвестен").await;
    }

    /// Строки этой сделки в базе.
    pub async fn rows(&self) -> Vec<Late> {
        let all: Vec<Late> = arb::core::persist::load(&self.core.inner.deps.db, KIND).await.unwrap();
        all.into_iter().filter(|x| x.deal == self.id).collect()
    }

    /// Причина карантина монеты.
    pub fn quarantine(&self) -> Option<String> {
        arb::core::quarantine::reason(&self.core, &cake())
    }

    /// DEX теперь видит записанный перевод.
    pub async fn land(&self) {
        let dex = Replay::new("bsc_dex", VenueKind::Dex, tape(true));
        self.core.inner.deps.gw.register(Arc::new(dex)).await;
    }

    /// Прихода по-прежнему нет, а получатель отвечает так.
    pub async fn recipient(&self, status: Status) {
        let dex = Replay::new("bsc_dex", VenueKind::Dex, Tape { status: status.into(), ..tape(false) });
        self.core.inner.deps.gw.register(Arc::new(dex)).await;
    }

    /// Несколько кругов поиска подряд.
    pub async fn rounds(&self) {
        for _ in 0..5 {
            round(&self.core);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Кнопка остановленной сделки: причина, почему недоступна.
    pub fn closed(&self, code: &str) -> Option<String> {
        let r = self.core.manual_records().into_iter().find(|r| r.kind == RecordKind::Halted && r.deal_id == self.id).unwrap();
        r.button(code).unwrap().disabled.clone()
    }

    /// Круги поиска, пока в журнале нет строки (записи поиска общие на процесс: соседний тест мог занять свой круг).
    pub async fn search(&self, line: &str) {
        for _ in 0..100 {
            round(&self.core);
            if !wait_entries(&self.journal, "core.transfer_stop", line, Duration::from_millis(200)).await.is_empty() {
                return;
            }
        }
        panic!("не дождались «{line}»");
    }

    /// Монеты дошли, круг поиска их нашёл — один раз.
    pub async fn arrive(&self, line: &str) {
        self.land().await;
        self.search(line).await;
        round(&self.core);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(wait_entries(&self.journal, "core.transfer_stop", line, LONG).await.len(), 1, "второй раз не вносится");
    }

    /// (ордеров, выводов) — бот сам ничего не отправлял, кроме первого вывода.
    pub fn asked(&self) -> (usize, usize) {
        (self.cex.asked(), self.cex.tape.tried.load(Ordering::SeqCst))
    }
}
