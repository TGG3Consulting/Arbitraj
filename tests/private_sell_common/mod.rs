//! Файл: tests/private_sell_common/mod.rs
//! Что делает: общее тестов закрытой продажи решения 670 — поручение продажи сделки, одна её попытка рабочим путём (выбор пути,
//! отправка, разбор исхода exec/result.rs) и события владельцу. Сцена — tests/private_buy_common (свой узел и строители на локальных
//! адресах). Кто вызывает: tests/private_sell_*_670.rs. От чего зависит: arb::venues::bsc_dex::{closed, exec}. Настройки: нет.
#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use tokio::sync::mpsc::Receiver;

use arb::core::types::{Side, TradeRequest, TradeResult, TradeStatus, TxOutcome};
use arb::gateway::core_out_must::MustOut;
use arb::gateway::errors::GatewayResult;
use arb::gateway::events::MarketEvent;
use arb::venues::bsc_dex::closed::path;
use arb::venues::bsc_dex::exec::{result, txs::Env};
use arb::venues::bsc_dex::wallet::nonce::Nonces;

use crate::private_buy_common::{Fate, Wire, coin, posts_until};

/// Продажа выхода сделки `deal`.
pub fn exit(env: &Env, deal: &str) -> TradeRequest {
    TradeRequest {
        venue: env.ctx.venue(), asset: coin(0x70), side: Side::Sell, qty: Decimal::ONE, worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: deal.into(), route: None, exit_position: true, remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Одна попытка со своими данными обмена (`tag`): место в очереди кошелька берётся и отдаётся внутри, как в exec/executor/trade.rs.
/// Вошла — результат по записи запроса (квитанция сцены без событий), иначе — ошибка exec/result.rs.
pub async fn attempt(env: &Env, nonces: &Nonces, req: TradeRequest, tag: u8) -> GatewayResult<TradeResult> {
    let (slot, parse) = (nonces.acquire(&env.ctx).await?, Default::default());
    let call = (Address::repeat_byte(0x42), vec![0xde, 0xad, 0x70, tag].into(), U256::ZERO);
    let run = |req: TradeRequest| async move { path::submit(env, &slot, call, None, None, (&req, &parse)).await };
    let done = path::trade(&env.ctx, req.clone(), run).await?;
    if done.chain.outcome != TxOutcome::Included {
        return result::result(&env.ctx, req, done, Address::ZERO, (Address::ZERO, Address::ZERO), (18, 18), &[]);
    }
    Ok(TradeResult {
        filled_qty: req.qty, avg_price: req.worst_price.get(), request: req, status: TradeStatus::Filled, fees: Vec::new(),
        venue_ref: done.chain.hash.to_string(), chain: Some(done.chain), finished_at: chrono::Utc::now(), executor: None,
    })
}

/// Судьба транзакций меняется, когда ушло `n` отправок; до этого строители думают — слежение увидит уже новую.
pub fn turn(w: &Arc<Wire>, n: usize, fate: Fate) {
    w.delay_ms.store(300, Ordering::SeqCst);
    let w = w.clone();
    tokio::spawn(async move {
        posts_until(&w, n).await;
        *w.fate.lock().unwrap() = fate;
    });
}

/// События владельцу этой сцены.
pub fn events(env: &Env) -> Receiver<MarketEvent> {
    let (tx, out) = tokio::sync::mpsc::channel(256);
    env.stats.set_out(MustOut::new(tx, &env.ctx.settings, &env.ctx.journal));
    out
}

/// Тексты событий `code`, пришедших за `wait`.
pub async fn said(out: &mut Receiver<MarketEvent>, code: &str, wait: Duration) -> Vec<String> {
    let (end, mut all) = (tokio::time::Instant::now() + wait, Vec::new());
    while let Ok(Some(ev)) = tokio::time::timeout_at(end, out.recv()).await {
        if let MarketEvent::Notice { code: c, text, .. } = ev
            && c == code
        {
            all.push(text);
        }
    }
    all
}
