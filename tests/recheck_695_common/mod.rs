//! Файл: tests/recheck_695_common/mod.rs
//! Что делает: проверка механизма, не запись — стенд решения 695: сделка куплена на bingx, вывод отклонён, монеты — там, куда их положил тест
//! (vault.rs: Spot и Funding, свободно и заморожено). Живое ядро и SQLite — tests/withdraw_closed_common. Суммы и цены условные; числа AVAX —
//! по хронологии владельца, сырых ответов биржи у них нет.
//! Кто вызывает: tests/withdraw_recheck_*_695.rs. От чего зависит: arb::core, tests/withdraw_closed_common, tests/exec_range_common.
#![allow(dead_code)]

pub mod vault;

use std::sync::Arc;
use std::time::Duration;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::types::*;
use chrono::Utc;
use rust_decimal::Decimal;

use crate::deod_661_common::*;
use crate::exec_range_common::lane::Lane;
use crate::withdraw_closed_common::door::Door;
use crate::withdraw_closed_common::*;
use vault::{Shelf, Vault};

pub struct Desk {
    pub c: Case,
    pub shelf: Arc<Shelf>,
}

/// Стенд: здесь сделка в минусе, на poloniex цена `there`; счета пустые.
pub async fn desk(name: &str, there: &str) -> Desk {
    let c = case(&format!("695-{name}"), there, 1).await;
    let shelf = Arc::new(Shelf::default());
    attach(&c.r.s, &c, &shelf).await;
    let d = Desk { c, shelf };
    d.spot("0");
    d
}

/// Ставит площадку со счетами `shelf` в ядро стенда `s`.
pub async fn attach(s: &Stand, c: &Case, shelf: &Arc<Shelf>) {
    let door = Door { lane: Lane { shop: s.bingx.clone(), way: c.r.way.clone() }, lock: c.lock.clone() };
    s.core.inner.deps.gw.register(Arc::new(Vault { door, shelf: shelf.clone() })).await;
}

/// Сделка bingx → poloniex после отказа первого вывода, как её отдаёт исполнитель: метка отказа стоит.
pub fn refused(id: &str) -> Deal {
    let mut x = first_leg();
    x.id = id.into();
    x.step = Step::Stuck;
    x.withdraw_refused = vec![v("bingx")];
    x
}

/// Другая сделка той же монеты: `qty` монет на bingx, шаг — какой задан.
pub fn other(id: &str, qty: &str, step: Step) -> Deal {
    let mut x = first_leg();
    x.id = id.into();
    x.qty = d(qty);
    x.step = step;
    x
}

impl Desk {
    pub fn core(&self) -> &Core {
        &self.c.r.s.core
    }

    /// Свободно на Spot.
    pub fn spot(&self, qty: &str) {
        *self.c.r.s.bingx.0.coin.lock().unwrap() = d(qty);
    }

    pub fn funding(&self, free: &str, locked: &str) {
        *self.shelf.funding.lock().unwrap() = d(free);
        *self.shelf.funding_locked.lock().unwrap() = d(locked);
    }

    /// Отказ первого вывода — вход исполнителя.
    pub async fn refuse(&self, x: Deal) {
        arb::core::ledger::save(self.core(), &x).await;
        arb::core::withdraw_recovery::start(self.core(), x, "составлено: отказ вывода").await;
    }

    pub async fn put(&self, x: Deal) {
        arb::core::ledger::save(self.core(), &x).await;
    }

    pub fn deal(&self, id: &str) -> Deal {
        self.core().inner.deals.lock().unwrap()[id].clone()
    }

    pub fn step(&self, id: &str) -> Step {
        self.deal(id).step
    }

    pub fn alert(&self, id: &str) -> Option<StuckAlert> {
        let all = self.core().inner.alerts.lock().unwrap();
        all.values().map(|(a, _)| a).find(|a| a.deal_id == id).cloned()
    }

    /// Текст карточки, когда она уже у человека.
    pub async fn card(&self, id: &str) -> String {
        until("карточка", || self.alert(id).is_some_and(|a| a.visible())).await;
        self.alert(id).unwrap().reason.unwrap()
    }

    /// Кнопка «Сверить ещё раз и продолжить автоматически».
    pub async fn press(&self, id: &str) -> Result<String, String> {
        let alert_id = self.alert(id).unwrap().id;
        command(self.core(), ManualAction::CheckWithdrawalBalance { alert_id }).await
    }

    /// Кнопка «Продано вручную» с суммой.
    pub async fn sold(&self, id: &str, usdt: &str) -> Result<String, String> {
        sold(self.core(), id, usdt).await
    }

    /// Событие баланса bingx: причина (вид, своё ли) и изменение.
    pub async fn event(&self, (kind, own): (BalanceKind, bool), delta: &str) {
        let asset = Asset { chain: None, ticker: COIN.into(), contract: None };
        let b = BalanceChange {
            venue: v("bingx"),
            asset,
            delta: d(delta),
            kind,
            own,
            tx_hash: None,
            at: Utc::now(),
            source: "стенд".into(),
            account: None,
            log_index: None,
        };
        arb::core::credit_event::on_change(self.core(), b).await;
    }

    pub fn reads(&self) -> usize {
        *self.shelf.reads.lock().unwrap()
    }

    pub fn moves(&self) -> Vec<Decimal> {
        self.shelf.moves.lock().unwrap().clone()
    }

    /// Запросов вывода и ордеров на bingx.
    pub fn sent(&self) -> (usize, usize) {
        (self.c.lock.asked.lock().unwrap().len(), self.c.r.s.orders().len())
    }

    pub async fn closed(&self, id: &str) {
        until("сделка закрыта", || self.step(id) == Step::Closed).await;
    }

    pub fn lines(&self, id: &str) -> Vec<String> {
        self.deal(id).timeline.into_iter().map(|x| x.1).collect()
    }
}

/// Перевод между своими счетами биржи: такое событие будит сверку.
pub const SHIFT: (BalanceKind, bool) = (BalanceKind::Other, false);
/// Ордер: своё для бота, даже если его поставил человек.
pub const ORDER: (BalanceKind, bool) = (BalanceKind::Other, true);

pub async fn command(core: &Core, action: ManualAction) -> Result<String, String> {
    core.command(ManualCommand { action, source: CommandSource::Ui, by: None, at: Utc::now() }).await
}

pub async fn sold(core: &Core, id: &str, usdt: &str) -> Result<String, String> {
    let action = ManualAction::SoldManually { deal_id: id.into(), usdt: usdt.into(), at: Some(v("bingx")), cur: None };
    command(core, action).await
}

/// Ждёт условие не дольше 15 с.
pub async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..600 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("не дождались: {what}");
}

/// Время, за которое сверка точно успела бы прочитать счета и продолжить: место в очереди — раз в секунду.
pub async fn quiet() {
    tokio::time::sleep(Duration::from_millis(2500)).await;
}
