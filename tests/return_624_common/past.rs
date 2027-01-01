//! Файл: tests/return_624_common/past.rs
//! Что делает: решение 624 — база прошлого запуска: закрытые сделки, чей возврат площадка приняла, а итог не записан. Что о выводе
//! записано (Trail): ничего (старая сборка), ID вывода, ID и хеш.
//! Кто вызывает: tests/core_return_*_624.rs. От чего зависит: arb::core, tests/{sold_587_common, usdt277_common}.

use std::time::Duration;

use arb::core::Core;
use arb::core::cash_accepted::mark;
use arb::core::cash_transfer::{Stage, clue, stage};
use arb::core::deal::Deal;
use arb::core::ledger::save;
use arb::core::types::{Cost, CostKind, Transfer, TransferStatus};
use rust_decimal::Decimal;

use super::{HASH, going_sum};
use crate::sold_587_common::base::{dir, start_with};
use crate::sold_587_common::d;
use crate::usdt277_common::{usdt, v};

/// Что записано о принятом выводе.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trail {
    Nothing,
    Id,
    Hash,
}

/// Вывод, принятый BingX.
pub fn accepted_by_venue() -> Transfer {
    let fee = Some(Cost::new(CostKind::WithdrawFee, d("0.15"), "USDT", false));
    let (status, network) = (TransferStatus::Pending, "BEP20".into());
    let (venue, venue_ref, updated_at) = (v("bingx"), "w587".into(), chrono::Utc::now());
    Transfer { venue, asset: usdt(), network, amount: d("58.84"), status, venue_ref, tx_hash: None, fee, updated_at }
}

/// Запись «вывод принят» в базе; trail — что о нём записано.
pub async fn withdrawn(core: &Core, id: &str, sum: Decimal, trail: Trail) {
    save(core, &going_sum(id, sum)).await;
    let relay = format!("{id}u");
    mark(core, &relay, &v("bingx"), sum, Default::default()).await;
    if trail != Trail::Nothing {
        clue::sent(core, &relay, &accepted_by_venue(), (&usdt(), &usdt()));
    }
    if trail == Trail::Hash {
        stage(core, &relay, Stage::OnChain { tx: HASH.into() });
    }
    let known = (trail != Trail::Nothing, trail == Trail::Hash);
    let written =
        |x: &Deal| x.usdt_accepted.first().is_some_and(|a| (a.clue.sent.is_some(), a.clue.tx.is_some()) == known);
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
pub async fn before(name: &str, ids: &[&str], trail: Trail) -> std::path::PathBuf {
    before_sums(name, &ids.iter().map(|id| (*id, d("58.84"))).collect::<Vec<_>>(), trail).await
}

/// То же, у каждой сделки своя сумма вывода.
pub async fn before_sums(name: &str, list: &[(&str, Decimal)], trail: Trail) -> std::path::PathBuf {
    let path = dir(name);
    let (core, _) = start_with(&path, None, vec![]).await;
    for (id, sum) in list {
        withdrawn(&core, id, *sum, trail).await;
    }
    path
}
