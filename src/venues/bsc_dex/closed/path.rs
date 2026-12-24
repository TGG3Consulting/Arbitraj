//! Файл: venues/bsc_dex/closed/path.rs
//! Что делает: решение 627 — выбор пути обмена. Путь выбирается один раз, до расчёта минимумов, по цели, которую место вызова
//! называет явно, и действует до конца сделки; отправка (submit) второй раз его не выбирает. Закрытый путь — только сеть
//! Ethereum и только если включён и готов хотя бы один строитель; иначе, а также у всего, для чего цель не названа (продажи,
//! разрешения, выводы, отмены), — прежний путь exec/txs.rs, байт в байт.
//! Всегда прежний путь: поручения со своей бронью (settlement_intent — Hashflow, Hanji) и прямые модули с бронью на диске
//! (exec/solidly_direct.rs SENDING) — этой брони в closed/send.rs нет.
//! Кто вызывает: exec/trade.rs (trade), exec/{swap_send, executor/trade}.rs (submit).
//! От чего зависит: closed/{builders, send, stop}.rs, exec/{txs, restart_row, solidly_direct}.rs, gateway/settlement_intent.rs.
//! Настройки: через builders.rs.

use std::future::Future;
use std::sync::Arc;

use alloy_primitives::{Address, Bytes, U256};

use crate::core::types::{Asset, Side, TradeRequest};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::exec::swap_ctx::SwapCtx;
use super::super::exec::txs::{self, Done, Env};
use super::super::exec::{restart_row, solidly_direct};
use super::super::wallet::{inflows::SwapGuard, nonce::Slot};
use super::builders::{self, Lane};

/// Цель закрытой отправки. Других целей у закрытого пути нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Покупка монеты на DEX (CEX ↔ DEX).
    Buy,
}

/// Закрытый путь: цель и строители, готовые в момент выбора.
#[derive(Debug, Clone)]
pub struct Closed {
    pub purpose: Purpose,
    pub lanes: Arc<[Lane]>,
}

tokio::task_local! { static PATH: Closed; }

/// Выбор пути. Принимает: окружение, цель. Возвращает: None — прежний путь. Ошибок нет.
pub fn choose(ctx: &Ctx, purpose: Purpose) -> Option<Closed> {
    if !builders::here(ctx) || crate::gateway::settlement_intent::active() {
        return None;
    }
    let lanes: Vec<Lane> = builders::ALL.iter().filter_map(|b| b.lane(ctx).ok()).collect();
    (!lanes.is_empty()).then(|| Closed { purpose, lanes: lanes.into() })
}

/// Путь, выбранный для идущей сделки. None — прежний. Ошибок нет.
pub fn current() -> Option<Closed> {
    PATH.try_with(Clone::clone).ok()
}

/// Выполняет обмен с выбранным путём: покупка — закрытый, если он готов; продажа — всегда прежний. Принимает: окружение,
/// (сторону, монету), сам обмен. Ошибки: обмена; NotApplicable — покупки этой монеты стоят (closed/stop.rs), обмен не начат.
pub async fn trade<T>(
    ctx: &Ctx,
    (side, asset): (Side, &Asset),
    run: impl Future<Output = GatewayResult<T>>,
) -> GatewayResult<T> {
    if side == Side::Buy && builders::here(ctx) {
        super::stop::check(ctx, asset)?;
    }
    match (side == Side::Buy).then(|| choose(ctx, Purpose::Buy)).flatten() {
        Some(path) => PATH.scope(path, run).await,
        None => run.await,
    }
}

/// Отправка обмена выбранным путём. Принимает: окружение, место в очереди, (адрес, данные, сумма), отметку «идёт обмен»,
/// предел цены газа пары, запрос и контекст разбора. Ошибки: как exec/txs.rs send_capped и closed/send.rs.
pub async fn submit(
    env: &Env,
    slot: &Slot,
    call: (Address, Bytes, U256),
    keep: Option<SwapGuard>,
    cap: Option<U256>,
    trade: (&TradeRequest, &SwapCtx),
) -> GatewayResult<Done> {
    let reserved = solidly_direct::SENDING.try_with(|_| ()).is_ok() || crate::gateway::settlement_intent::active();
    match current().filter(|_| !reserved) {
        Some(path) => {
            // Запрос и контекст — в строку попыток до отправки, в том числе у исполнителя (правка Р3 решения 627).
            let out = Box::pin(super::send::send(env, slot, &path, call, keep, cap, trade.0));
            restart_row::scope(trade.0.clone(), trade.1.clone(), out).await
        }
        None => txs::send_capped(env, slot, call, true, keep, cap).await,
    }
}
