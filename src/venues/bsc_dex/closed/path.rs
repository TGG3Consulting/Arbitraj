//! Файл: venues/bsc_dex/closed/path.rs
//! Что делает: решения 627, 670 — выбор пути обмена. Правило владельца: «ВСЕГДА ПРОДАЕМ ПОКУПАЕМ НА ДЕКСЕ ЗАКРЫТЫМИ». В Ethereum любой обмен
//! уходит только строителям блоков: свой сборщик и исполнитель — отсюда, круги — closed/cycle.rs, подписанные котировки —
//! closed/signed.rs. Готового строителя нет — обмена нет: покупка отклоняется до ордера, продажа сделки ждёт (gateway/closed_sale.rs,
//! core/closed_wait.rs), прочие продажи — отказ с причиной. Разрешения перед обменом — тоже строителям
//! (closed/approval.rs, решение 730). Открытый канал Ethereum остаётся выводам, отзыву разрешений, размещению контрактов и отменам; обмен в
//! нём отвергает exec/txs.rs.
//! Путь выбирается один раз, до расчёта минимумов (enter), и действует до конца попытки; отправка (submit) второй раз его не
//! выбирает. Широкий минимум (closed/price.rs) бывает только у закрытой покупки.
//! Граница 591 (exec.dex_buy_bound_max_pct) в Ethereum действует только с заданной send.private_buy_min_usd; порог не задан —
//! покупка идёт без признака 591 и с прежней границей цены «средняя плана × (1 + exec.dex_slippage_pct)». Другие сети — 591 как есть.
//! Чаевые от прибыли у покупок Base и Arbitrum — тем же правилом (closed/price.rs) в прежнем канале. Продажи других сетей — прежним
//! путём, байт в байт.
//! Кто вызывает: exec/trade.rs (trade), closed/{sale, signed, cycle}.rs, exec/leg_min.rs (lower), exec/{swap_send, executor/trade}.rs
//! (submit). От чего зависит: closed/{builders, price, send, stop}.rs, exec/{txs, restart_row}.rs, gateway/{buy_bound,
//! closed_sale}.rs. Настройки: exec.dex_slippage_pct; через builders.rs и price.rs.

use std::cell::Cell;
use std::future::Future;
use std::sync::Arc;

use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;

use crate::core::types::{Side, TradeRequest};
use crate::gateway::buy_bound;
use crate::gateway::closed_sale::{self, Why};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::ctx::Ctx;
use super::super::exec::chain::Step;
use super::super::exec::swap_ctx::SwapCtx;
use super::super::exec::restart_row;
use super::super::exec::txs::{self, Done, Env};
use super::super::send::gas_mode;
use super::super::wallet::{inflows::SwapGuard, nonce::Slot};
use super::builders::{self, Lane};
use super::price::{self, Rules, Tip};
pub use super::purpose::Purpose;
use super::send::Fees;

/// Закрытый путь: цель и строители, готовые в момент выбора.
#[derive(Debug, Clone)]
pub struct Closed {
    pub purpose: Purpose,
    pub lanes: Arc<[Lane]>,
}

/// Как идёт этот обмен.
struct Way {
    closed: Option<Closed>,
    rules: Rules,
    /// Чаевые последней сборки сверх нижних.
    tip: Cell<Option<Tip>>,
    /// Признак 591 снят: покупка идёт по прежней границе цены.
    unmark: bool,
    /// Продажа сделки: попытки повторяет closed/sale.rs repeat.
    repeated: bool,
}

tokio::task_local! { static WAY: Way; }

/// Выбор закрытого пути. Принимает: окружение, цель. Возвращает: None — не Ethereum или готового строителя нет. Ошибок нет.
pub fn choose(ctx: &Ctx, purpose: Purpose) -> Option<Closed> {
    if !builders::here(ctx) {
        return None;
    }
    let lanes: Vec<Lane> = builders::ALL.iter().filter_map(|b| b.lane_for(ctx, purpose).ok()).collect();
    (!lanes.is_empty()).then(|| Closed { purpose, lanes: lanes.into() })
}

/// Отказ «в Ethereum нет готового строителя»: ничего не подписано и не отправлено. Продажа сделки (exit_position) возвращается ядру
/// ждать (QueueHalted, причина — в gateway/closed_sale.rs), остальное — NotApplicable. Ошибок нет.
pub fn stopped(ctx: &Ctx, req: &TradeRequest) -> GatewayError {
    let purpose = Purpose::of(req.side);
    let mut why: Vec<String> = builders::ALL.iter().filter_map(|b| b.lane_for(ctx, purpose).err()).collect();
    why.sort();
    why.dedup();
    let text = format!(
        "обмен в Ethereum уходит только строителям блоков, а готового {} нет — не отправлено ({}). Экран «Каналы отправки»: включить \
         строителя, задать channel.url",
        purpose.words(),
        why.join("; ")
    );
    if req.side == Side::Buy || !req.exit_position {
        return ctx.err(ErrorCode::NotApplicable, text);
    }
    closed_sale::hand(&req.deal_id, Why::NoBuilder);
    ctx.err(ErrorCode::QueueHalted, format!("продажа ждёт строителя: {text}"))
}

/// Как пойдёт обмен — до верификации и минимумов. Возвращает: запрос (у покупки Ethereum без порога — с прежней границей цены) и
/// путь; None — другая сеть, где для этого обмена ничего не настроено. Ошибки: stopped — готового строителя нет; NotApplicable — покупки
/// этой монеты на паузе (closed/stop.rs); NotConfigured (exec.dex_slippage_pct).
fn enter(ctx: &Ctx, mut req: TradeRequest) -> GatewayResult<(TradeRequest, Option<Way>)> {
    if req.side != Side::Buy {
        return match builders::here(ctx) {
            true => match choose(ctx, Purpose::Sell) {
                None => Err(stopped(ctx, &req)),
                closed => {
                    let repeated = super::sale::exit(&req);
                    Ok((req, Some(Way { closed, rules: Rules::default(), tip: Cell::new(None), unmark: false, repeated })))
                }
            },
            false => Ok((req, None)),
        };
    }
    if gas_mode::endpoint_chain(ctx).is_none() {
        return Ok((req, None));
    }
    let ethereum = builders::here(ctx);
    if ethereum {
        super::stop::paused(ctx, &req.asset)?;
    }
    let closed = choose(ctx, Purpose::Buy);
    if ethereum && closed.is_none() {
        return Err(stopped(ctx, &req));
    }
    let rules = Rules::read(ctx, closed.is_some(), true);
    // Граница 591 в Ethereum — только с порогом прибыли send.private_buy_min_usd; иначе цена прежняя.
    let plan = buy_bound::plan_price(&req).filter(|_| ethereum && rules.wide.is_none());
    if let Some(avg) = plan {
        let slip = ctx.dec("exec.dex_slippage_pct")? / Decimal::ONE_HUNDRED;
        req.worst_price = req.worst_price.min(avg * (Decimal::ONE + slip));
    }
    if closed.is_none() && plan.is_none() && !rules.tips() {
        return Ok((req, None));
    }
    let way = Way { closed, rules, tip: Cell::new(None), unmark: plan.is_some(), repeated: false };
    Ok((req, Some(way)))
}

/// Выбирает путь и выполняет обмен (`run` получает запрос из enter). Ошибки: enter — обмен не начат; обмена.
pub async fn trade<T, F>(ctx: &Ctx, req: TradeRequest, run: impl FnOnce(TradeRequest) -> F) -> GatewayResult<T>
where
    F: Future<Output = GatewayResult<T>>,
{
    let (req, way) = enter(ctx, req)?;
    let run = run(req);
    match way {
        Some(w) if w.unmark => buy_bound::scope(None, WAY.scope(w, run)).await,
        Some(w) => WAY.scope(w, run).await,
        None => run.await,
    }
}

/// Идёт ли эта сделка закрытым путём. Ошибок нет.
pub fn current() -> Option<Closed> {
    WAY.try_with(|w| w.closed.clone()).ok().flatten()
}

/// Идёт ли попытка продажи сделки: не вошла — её повторит closed/sale.rs repeat. Ошибок нет.
pub(super) fn repeated() -> bool {
    WAY.try_with(|w| w.repeated).unwrap_or(false)
}

/// Минимумы долей покупки по правилам решения 627 (closed/price.rs) — после прежних (exec/leg_min.rs). Принимает: запрос,
/// (вход, ожидаемый выход), decimals выхода, ожидаемое долей в единицах, доли шагов. Возвращает: новую сумму минимумов; None — прежние.
pub fn lower(req: &TradeRequest, money: (Decimal, Decimal), dec: u8, parts: &[U256], slip: Decimal, legs: &mut [Vec<Step>]) -> Option<U256> {
    if req.side != Side::Buy {
        return None;
    }
    let done = WAY.try_with(|w| {
        let (tip, sum) = price::apply(&w.rules, req, money, dec, parts, slip, legs);
        w.tip.set(tip);
        sum
    });
    done.ok().flatten()
}

/// Отправка обмена выбранным путём. Принимает: окружение, место в очереди, (адрес, данные, сумма), отметку «идёт обмен»,
/// предел цены газа пары, запрос и контекст разбора. Ошибки: как exec/txs.rs send_tipped и closed/send.rs.
pub async fn submit(
    env: &Env,
    slot: &Slot,
    call: (Address, Bytes, U256),
    keep: Option<SwapGuard>,
    cap: Option<U256>,
    trade: (&TradeRequest, &SwapCtx),
) -> GatewayResult<Done> {
    let tip = WAY.try_with(|w| w.tip.get()).ok().flatten();
    match current() {
        Some(path) => {
            // Запрос и контекст — в строку попыток до отправки, в том числе у исполнителя (правка Р3 решения 627).
            let fees = Fees { extra: tip, ..Fees::default() };
            let out = Box::pin(super::send::send(env, slot, &path, call, (keep, cap), fees, Some(trade.0)));
            restart_row::scope(trade.0.clone(), trade.1.clone(), out).await
        }
        None => {
            let gas = trade.0.route.as_ref().map_or(0, |r| r.gas_units);
            let own = match tip {
                Some(t) => t.open(env, gas, cap).await?,
                None => None,
            };
            txs::send_tipped(env, slot, call, txs::Goal::Swap, keep, cap, (own, None)).await
        }
    }
}
