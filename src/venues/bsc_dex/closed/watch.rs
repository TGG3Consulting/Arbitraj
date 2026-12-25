//! Файл: venues/bsc_dex/closed/watch.rs
//! Что делает: решение 627 — каждый невход закрытой транзакции проверяется фоном, пока его целевой блок не окончателен
//! (finalized): при перестройке цепи блок с тем же номером строят заново, и старый бандл мог войти, когда сделка уже закрыта
//! «без монет». На каждой голове — квитанция; блок окончателен, а квитанции нет — проверка кончена.
//! Вошла продажа (решение 670): выручка на кошельке — то же событие; сделка, которая ещё продаёт, найдёт её сама (closed/sale.rs).
//! Вошла покупка: монеты куплены и ничьи — событие владельцу send.private_late_buy, новые покупки этой монеты этим
//! кошельком стоят до его ответа (closed/stop.rs), запомненный nonce поднят. Сделку бот сам не открывает. Вошла с откатом —
//! closed/guard.rs. Невходы переживают перезапуск (wallet/closed_row.rs), проверка продолжается.
//! Кто вызывает: closed/{late, send}.rs, wallet/queue_watch.rs (после запуска). От чего зависит: send/receipt.rs,
//! node/{heads, rpc, call}.rs, exec/fill.rs, wallet/{closed_row, queue_ref, signer}.rs, closed/{guard, stop}.rs. Настройки: нет.
//!
//! finalized — https://github.com/ethereum/execution-apis src/schemas/block.yaml (BlockTag).

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use alloy_primitives::{Address, B256, U64};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;

use crate::core::coin_key::parse_rid;
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::fill;
use super::super::node::{abi::IERC20, call, heads::Heads, rpc};
use super::super::num;
use super::super::parts::Parts;
use super::super::send::receipt::{self, Receipt};
use super::super::send::stats::Stats;
use super::super::wallet::closed_row::{self, Miss};
use super::super::wallet::{queue_ref::QueueRef, signer};
use super::path::Purpose;
use super::{builders, guard, stop};

/// Невходы, которые проверяются сейчас: одна задача на транзакцию.
static RUNNING: LazyLock<Mutex<HashSet<B256>>> = LazyLock::new(Default::default);

#[derive(Deserialize)]
struct Final {
    number: U64,
}

/// Запускает проверку невхода (идёт — ничего). Ошибок нет.
pub fn spawn(ctx: Ctx, heads: Heads, stats: Stats, queue: QueueRef, key: String, miss: Miss) {
    if !RUNNING.lock().unwrap_or_else(|p| p.into_inner()).insert(miss.hash) {
        return;
    }
    tokio::spawn(async move {
        run(&ctx, &heads, &stats, &queue, &miss).await;
        closed_row::forget(&ctx, &key, miss.hash);
        RUNNING.lock().unwrap_or_else(|p| p.into_inner()).remove(&miss.hash);
    });
}

/// После запуска: невходы кошелька из SQLite — снова под проверку. Другие сети — ничего. Ошибок нет.
pub async fn resume(p: &Parts) {
    if !builders::here(&p.ctx) {
        return;
    }
    let (Some(row), Ok(w)) = (closed_row::load(&p.ctx).await, p.ctx.wallet()) else {
        return;
    };
    for m in row.missed {
        spawn(p.ctx.clone(), p.heads.clone(), p.stats.clone(), p.nonces.queue_ref(), w.queue_key.clone(), m);
    }
}

/// Последний окончательный блок. None — узел не ответил. Ошибок нет.
async fn finalized(ctx: &Ctx) -> Option<u64> {
    let b: Option<Final> = rpc::call(ctx, "eth_getBlockByNumber", json!(["finalized", false])).await.ok()?;
    b.map(|b| b.number.to())
}

/// Проверка до окончательности (см. шапку). Ошибок нет: узел молчит — следующая голова.
async fn run(ctx: &Ctx, heads: &Heads, stats: &Stats, queue: &QueueRef, miss: &Miss) {
    let mut rx = heads.watch();
    loop {
        // Окончательный блок читается ДО квитанции: иначе блок мог стать окончательным после пустого ответа.
        let last = finalized(ctx).await;
        match receipt::read(ctx, miss.hash).await {
            Ok(Some(r)) => return landed(ctx, stats, queue, miss, r).await,
            Ok(None) if last.is_some_and(|n| n >= miss.last) => return,
            _ => {}
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Сколько монет пришло на кошелёк по квитанции. None — не монета с адресом, событий нет или узел не ответил. Ошибок нет.
pub async fn got(ctx: &Ctx, miss: &Miss, r: &Receipt) -> Option<Decimal> {
    let token: Address = parse_rid(&miss.coin).0.parse().ok()?;
    let units = fill::moved(r, token, None, Some(signer::address(ctx).ok()?));
    let dec = call::view(ctx, token, &IERC20::decimalsCall {}, "latest").await.ok()?;
    num::to_decimal(units, dec).filter(|n| !n.is_zero()).map(|n| n.normalize())
}

/// Транзакция закрытой сделки оказалась в блоке. Ошибок нет.
async fn landed(ctx: &Ctx, stats: &Stats, queue: &QueueRef, miss: &Miss, r: Receipt) {
    let block = r.block_number.to::<u64>();
    // Отставший узел отдал бы занятый nonce ещё раз.
    queue.consumed(miss.nonce + 1);
    if r.status != U64::from(1u8) {
        let purpose = match (miss.sell, miss.coin.is_empty()) {
            (true, _) => Purpose::Sell,
            (_, true) => Purpose::Cycle,
            _ => Purpose::Buy,
        };
        return guard::reverted(ctx.clone(), stats.clone(), miss.hash, block, purpose).await;
    }
    let held = stop::put(ctx, miss).await;
    let what = match (miss.sell, miss.coin.is_empty()) {
        (true, _) => format!("продажа {}", miss.ticker),
        (_, true) => "транзакция круга".to_string(),
        _ => format!("покупка {}", miss.ticker),
    };
    let coins = match got(ctx, miss, &r).await {
        _ if miss.sell => " Монеты проданы, выручка на кошельке. Сделка, которая ещё продаёт, засчитает её сама; закрытая — нет.".to_string(),
        _ if miss.coin.is_empty() => " Газ и прибыль круга в учёт не попали.".to_string(),
        Some(n) => format!(" Куплено {n} {} ({}).", miss.ticker, miss.coin),
        None => format!(" Сколько куплено {} ({}) — не прочитано, смотрите транзакцию.", miss.ticker, miss.coin),
    };
    let text = format!(
        "Закрытая {what} сделки {} вошла в блок {block} после того, как сделка закрылась как невошедшая (перестройка цепи): \
         tx {:#x}.{coins} Полученное — на кошельке {}, ни за какой сделкой не числится.{held}",
        if miss.deal.is_empty() { "—" } else { &miss.deal },
        miss.hash,
        ctx.account.as_deref().unwrap_or("—"),
    );
    ctx.log(Level::Error, "send.private_late_buy", text.clone(), None).await;
    stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "send.private_late_buy".into(), text });
}
