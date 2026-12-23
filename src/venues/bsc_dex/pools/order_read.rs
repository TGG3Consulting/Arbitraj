//! Файл: venues/bsc_dex/pools/order_read.rs
//! Что делает: решение 581 (Б1, правило владельца «перед ордером ни одного нового запроса») — чем читается состояние
//! формулы вида с лесенкой (YieldBasis, Fluid DEX Lite, LLAMMA, Ambient), пометкой задачи tokio:
//! - Full (по умолчанию) — фоновое чтение: формула своими запросами после лесенки (pools/*_formula.rs, *_proof.rs);
//! - Order — чтение перед сделкой (цикл, верификация графа, перечитывание): чтения формулы едут попутчиками (Rider) в
//!   eth_call лесенки, список — из фонового состояния записи реестра (background). Попутчиков берётся столько, сколько
//!   влезает в части dex.load_batch, которые лесенка и так отправляет: число запросов и шагов то же, что без формулы.
//!   Фонового состояния нет, неизменное сменилось или чтение не влезло — лесенка без формулы;
//! - Off — формулы нет совсем (твёрдая котировка YieldBasis: итог — из симуляции кошелька).
//!
//! Потеря формулы, которая в фоне была доказана, — строка в журнал KIND (lost) отдельной задачей: чтение её не ждёт.
//! Кто вызывает: quote/cycle_legs.rs, quote/verify.rs (order); exec/quoter_refetch.rs (refresh); pools/yield_basis_quotes.rs (off);
//! загрузчики видов — mode, background, Rider, lost.
//! От чего зависит: pools/balancer_v1.rs (individual), pools/load_batch.rs (batch), pools/registry.rs, pools/load.rs,
//! pools/books/before_order.rs, pools/pool_note.rs, ctx.rs.
//! Настройки: dex.load_batch (размер части), dex.multicall3.

use std::cell::RefCell;
use std::future::Future;
use std::sync::Arc;

use alloy_primitives::{Address, Bytes};
use serde_json::Value;

use crate::core::types::{LadderPoint, PoolRef};
use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::tokens::Tokens;
use super::balancer_v1::individual;
use super::books::before_order;
use super::registry::{Entry, Registry};
use super::{load, pool_note};

/// Вид записи журнала: перед сделкой пул посчитан по лесенке, хотя в фоне была формула.
pub const KIND: &str = "dex.order_ladder";

/// Чем читается состояние формулы (см. шапку).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Full,
    Order,
    Off,
}

/// Вызов multicall: контракт и данные.
pub(super) type Ask = (Address, Bytes);

tokio::task_local! {
    static MODE: (Reading, RefCell<Vec<String>>);
}

/// Режим чтения текущей задачи; вне order / off — Full. Ошибок нет.
pub fn mode() -> Reading {
    MODE.try_with(|m| m.0).unwrap_or(Reading::Full)
}

/// Чтение `f` перед сделкой (Order). Принимает: окружение, future чтения. Возвращает: его итог. Потери формулы —
/// в журнал после чтения, отдельной задачей. Ошибок нет.
pub async fn order<F: Future>(ctx: &Ctx, f: F) -> F::Output {
    let f = Box::pin(f); // без роста стека пути сделки
    let (out, lost) = MODE
        .scope((Reading::Order, RefCell::default()), async {
            let out = f.await;
            (out, MODE.with(|m| m.1.take()))
        })
        .await;
    if !lost.is_empty() {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let msg = format!(
                "перед сделкой пулы посчитаны по лесенке (целиком или с дальних сумм), а не формулой (решение 581): {}; хорда обычно ниже формулы — \
                 сделка может не пройти свою границу (minOut)",
                lost.join(" | ")
            );
            ctx.log(Level::Info, KIND, msg, None).await;
        });
    }
    out
}

/// Перечитывание записи перед сделкой (exec/quoter_refetch.rs): load::refresh в режиме Order; решение 463 (повторное
/// ревью t236): оракул THENA Fusion этого чтения — не в книгу; 585 ч. 4: книга Clober — одним шагом. Возвращает и ошибки: как load::refresh.
pub async fn refresh(ctx: &Ctx, tokens: &Tokens, reg: &Registry, e: &Entry, block: u64) -> GatewayResult<Entry> {
    order(ctx, before_order::scope(load::refresh(ctx, tokens, reg, e, block))).await
}

/// Чтение `f` без формулы (Off). Возвращает: его итог. Ошибок нет.
pub async fn off<F: Future>(f: F) -> F::Output {
    MODE.scope((Reading::Off, RefCell::default()), Box::pin(f)).await
}

/// Фоновое состояние пула для чтения перед сделкой; None — режим не Order или записи нет. Ошибок нет.
pub(super) fn background(reg: &Registry, r: &PoolRef) -> Option<Arc<Entry>> {
    (mode() == Reading::Order).then(|| reg.entry(r)).flatten()
}

/// Сколько последних точек каждой стороны формула не покрывает; None — сторона не доказана. Ошибок нет.
pub(super) fn tail(exact: [bool; 2], proven: [usize; 2], levels: &[Vec<LadderPoint>; 2]) -> Tail {
    [0, 1].map(|i| exact[i].then(|| levels[i].len().saturating_sub(proven[i])))
}

/// Хвосты сторон (tail).
pub(super) type Tail = [Option<usize>; 2];

/// Запоминает потерю формулы: перед сделкой сторона не доказана или урезана больше, чем в фоне (tail). Потеря от нехватки
/// места (short) у пула с причиной «не помещается в пачку» (pools/order_fit.rs) в журнале уже есть — повтора нет; любая
/// другая пишется. Принимает: окружение, запись фона, хвосты фона и чтения, причину, short. Ошибок нет.
pub(super) fn lost(ctx: &Ctx, bg: &Entry, (was, now): (Tail, Tail), why: &str, short: bool) {
    let r = &bg.pool.reference;
    let less = (0..2).any(|i| was[i].is_some_and(|w| now[i].is_none_or(|n| n > w)));
    if less && !(short && pool_note::get(ctx, r, pool_note::FIT).is_some()) {
        let _ = MODE.try_with(|m| m.1.borrow_mut().push(format!("{} {r:?}: {why}", bg.family.id)));
    }
}

/// Попутные чтения формулы в eth_call лесенки: очередь вызовов и ответы на первые из них, по порядку.
#[derive(Default)]
pub(super) struct Rider {
    asks: Vec<Ask>,
    rows: Vec<Result<Bytes, String>>,
}

impl Rider {
    pub fn push(&mut self, asks: impl IntoIterator<Item = Ask>) {
        self.asks.extend(asks);
    }
    /// Сколько вызовов в очереди. Ошибок нет.
    pub fn asked(&self) -> usize {
        self.asks.len()
    }
    /// Остались ли вызовы, которым не хватило места. Ошибок нет.
    pub fn cut(&self) -> bool {
        self.rows.len() < self.asks.len()
    }
    /// Ответы на первые вызовы очереди (хвост мог не влезть). Ошибок нет.
    pub fn rows(&self) -> &[Result<Bytes, String>] {
        &self.rows
    }
    /// Лесенка `calls` и столько попутчиков, сколько влезает в её последнюю часть dex.load_batch; лесенка пуста —
    /// запроса нет, как раньше. Возвращает: ответы лесенки. Ошибки: как balancer_v1::individual.
    pub async fn ride(&mut self, ctx: &Ctx, calls: &[Ask], at: &Value) -> GatewayResult<Vec<Result<Bytes, String>>> {
        let left = &self.asks[self.rows.len()..];
        let n = match left.is_empty() || calls.is_empty() {
            true => 0,
            false => left.len().min(room(calls.len(), super::load_batch::batch(ctx)?)),
        };
        if n == 0 {
            return individual(ctx, calls, at).await;
        }
        let all = [calls, &left[..n]].concat();
        let mut got = individual(ctx, &all, at).await?;
        self.rows.extend(got.split_off(calls.len()));
        Ok(got)
    }
}

/// Свободные места последней части из `width` вызовов при `n` вызовах лесенки. Ошибок нет.
pub fn room(n: usize, width: usize) -> usize {
    n.next_multiple_of(width.max(1)) - n
}
