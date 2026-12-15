//! Файл: venues/bsc_dex/exec/swap_send.rs
//! Что делает: общие шаги отправки свопа прямого и умного пути: разрешения по порядку (каждое ждёт блока), отказ при
//! новом разрешении после пересборки (решение 121 B1), уведомление dex.rebuilt_after_approve и сам обмен (база
//! проверки баланса — прямо перед подписью, чаевые — к обмену, резерв BNB у нативной продажи). Решение 236, дополнение
//! (техлид 09.11): газ разрешений — в итог обмена (with_approve_gas), ядро берёт его в затраты сделки.
//! Решение 303 (t134): после разрешений — ожидание, пока голова опроса блоков дойдёт до блока последнего approve
//! (exec/approve_seen.rs): проба и отправка обмена идут по состоянию, где approve уже есть. Дополнение 303 (журнал):
//! строки dex.approve_seen (хеш и блок каждого approve, голова опроса) и блок пробы в dex.rebuilt_after_approve.
//! Решение Тиграна 28.11.2026: в денежном шаге круга каждое разрешение — своя часть шага settlement_intent (nonce и
//! хеш до отправки, повтора нет — exec/settlement_approve.rs); дальше то же: квитанция, голова, пересборка.
//! Кто вызывает: exec/trade_direct.rs, exec/trade_smart.rs (через реэкспорт exec/trade.rs).
//! От чего зависит: exec/txs.rs, exec/approve_seen.rs, exec/swap_ctx.rs (отметка approve в «чем найти», решение 231), exec/plan.rs, exec/native.rs, wallet/approve.rs, wallet/balances.rs,
//! wallet/inflows.rs, wallet/nonce.rs.
//! Настройки: через вызываемые — send.*, channel.*, risk.min_bnb_balance.

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::{ChainTx, TradeRequest, TradeResult, TxOutcome};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::events::MarketEvent;

use super::super::ctx::Ctx;
use super::super::wallet::approve::Approval;
use super::super::wallet::balances;
use super::super::wallet::inflows::SwapGuard;
use super::super::wallet::nonce::Slot;
use super::native;
use super::plan::Plan;
use super::txs::{self, Env};

/// Разрешения по порядку (без чаевых), каждое ждёт своего блока. Принимает: окружение, место в очереди, разрешения
/// плана. Возвращает: Some(газ BNB всех разрешений по квитанциям) — хоть одно отправлено (прошли секунды блоков:
/// маршрут, минимумы и calldata обмена устарели и собираются заново — решение 121 B1, как решение 99 у KyberSwap);
/// None — разрешений не было. Решение 236, дополнение (техлид 09.11): газ разрешений — в затраты сделки (ядро,
/// core/deal_gas.rs): вызывающий кладёт его в итог обмена (with_approve_gas); у ошибки здесь — газ разрешений, уже
/// в блоке до неё (GatewayError::approve_gas_bnb; газ самого не прошедшего разрешения — в его факте tx).
/// Решение 303: перед возвратом — ожидание головы опроса блоков не старше блока последнего approve (approve_seen.rs
/// settle; там же строки журнала dex.approve_seen).
/// Ошибки: каналы, OutcomeUnknown (nonce занят, квитанции нет), SwapReverted (разрешение не прошло — с фактом);
/// StaleData — голова не дошла до блока approve за feed.stale_after_ms (с газом разрешений).
pub async fn send_approvals(
    env: &Env,
    slot: &Slot,
    approvals: &[Approval],
) -> GatewayResult<Option<Decimal>> {
    let mut gas: Option<Decimal> = None;
    let mut seen: Vec<super::approve_seen::Seen> = Vec::new();
    for (to, data) in approvals {
        // Решение 231 (дополнение): исход разрешения неизвестен — отметка approve в «чем найти» (обмен не отправлялся).
        let strict_fee = super::super::send::gas_mode::read(&env.ctx)
            .map_err(|e| e.with_approve_gas(gas))?
            .strict_type2();
        // Решение Тиграна 28.11.2026: в денежном шаге (Base, Ethereum) разрешение — своя часть шага в журнале до
        // отправки (settlement_approve.rs); вне шага — как раньше.
        let d = super::settlement_approve::approval(
            &env.ctx,
            (*to, &data[..]),
            super::op_label::approving(txs::send(
                env,
                slot,
                *to,
                data.clone(),
                U256::ZERO,
                false,
                None,
            )),
        )
        .await
        .map_err(super::swap_ctx::approve)
        .map_err(|e| e.with_approve_gas(gas))?;
        if d.chain.outcome == TxOutcome::Replaced {
            // «Чем найти» с хешами отмен — позднее выяснение (resolve_single.rs).
            let seed =
                super::swap_ctx::with_cancels(super::swap_ctx::seed(&d.chain, None), &d.cancels);
            return Err(super::swap_ctx::approve(
                env.ctx
                    .err(
                        ErrorCode::OutcomeUnknown,
                        "Исход разрешения (approve) неизвестен — nonce занят, квитанции нет",
                    )
                    .with_tx(d.chain)
                    .pending(seed),
            )
            .with_approve_gas(gas));
        }
        if d.chain.outcome != TxOutcome::Included {
            return Err(env
                .ctx
                .err(
                    approve_fail_code(d.chain.outcome),
                    format!("Разрешение (approve) не прошло: {:?}", d.chain.outcome),
                )
                .with_tx(d.chain)
                .with_approve_gas(gas));
        }
        // Квитанция в блоке — газ по ней (gasUsed × effectiveGasPrice, exec/chain_tx.rs).
        if strict_fee && d.chain.gas_bnb.is_none() {
            return Err(env
                .ctx
                .err(
                    ErrorCode::BadResponse,
                    "approve подтверждён, но полная комиссия в валюте газа неизвестна",
                )
                .with_tx(d.chain)
                .with_approve_gas(gas));
        }
        gas = Some(gas.unwrap_or_default() + d.chain.gas_bnb.unwrap_or_default());
        // Дополнение 303 (журнал): хеш, блок квитанции и голова опроса блоков в этот момент — для разбора.
        seen.push(super::approve_seen::Seen {
            hash: d.chain.hash,
            block: d.chain.block,
            head: env.heads.latest().map(|h| h.number),
        });
    }
    // Решение 303 (кейс FOREST 15.11): квитанция approve — со своего узла, а проба и предел блока бандла — от головы
    // опроса блоков, которая могла не дойти до блока approve. Ждём её (не дольше feed.stale_after_ms); строки журнала
    // dex.approve_seen — внутри.
    super::approve_seen::settle(&env.ctx, &env.heads, &seen)
        .await
        .map_err(|e| e.with_approve_gas(gas))?;
    Ok(gas)
}

/// Решение 236, дополнение (техлид 09.11): газ разрешений, отправленных перед обменом, — в итог обмена: успех — в факт
/// транзакции (ChainTx::approve_gas_bnb), ошибка — в поле ошибки (GatewayError::approve_gas_bnb; факт tx не трогается).
/// Принимает: итог обмена, газ разрешений (None — не было). Возвращает: тот же итог. Ошибок своих нет.
pub fn with_approve_gas<T: HasChain>(
    r: GatewayResult<T>,
    gas: Option<Decimal>,
) -> GatewayResult<T> {
    if gas.is_none() {
        return r;
    }
    match r {
        Ok(mut t) => {
            if let Some(c) = t.chain_mut() {
                c.approve_gas_bnb = gas;
            }
            Ok(t)
        }
        Err(e) => Err(e.with_approve_gas(gas)),
    }
}

/// Итог обмена с фактом транзакции (TradeResult — свой; итог цикла — его trade). Ошибок нет.
pub trait HasChain {
    /// Факт транзакции для правки (None — факта нет).
    fn chain_mut(&mut self) -> Option<&mut ChainTx>;
}

impl HasChain for TradeResult {
    fn chain_mut(&mut self) -> Option<&mut ChainTx> {
        self.chain.as_mut()
    }
}

impl HasChain for crate::core::types::CycleTradeResult {
    fn chain_mut(&mut self) -> Option<&mut ChainTx> {
        self.trade.chain.as_mut()
    }
}

/// Свежая сборка после разрешений (решение 121 B1) не должна требовать новых: иначе вход вырос (покупка) или
/// разрешение не легло — второй approve не делаем (маршрут снова устареет), своп не отправляем. Ошибки: QuoteMismatch.
pub fn no_new_approvals(ctx: &Ctx, p: &Plan) -> GatewayResult<()> {
    if p.approvals.is_empty() {
        return Ok(());
    }
    Err(ctx.err(
        ErrorCode::QuoteMismatch,
        "после approve свежий маршрут требует нового разрешения (вход больше разрешённого) — своп не отправлен",
    ))
}

/// Уведомление «после approve маршрут собран заново» (решение 121 B1) — в журнале интерфейса и в Telegram, если
/// событие dex.rebuilt_after_approve включено. Дополнение 303 (журнал): в тексте — базовый блок пробы после пересборки
/// (голова опроса блоков, от неё же срок транзакции). Принимает: окружение, запрос, номер базового блока пробы.
/// Ошибок нет.
pub fn rebuilt_notice(env: &Env, req: &TradeRequest, probe_block: u64) {
    env.stats.emit(MarketEvent::Notice {
        venue: env.ctx.venue(),
        code: "dex.rebuilt_after_approve".into(),
        text: format!(
            "{:?} {} {}: разрешения (approve) отправлены — маршрут, минимумы и транзакция обмена собраны заново и \
             снова сверены с худшей ценой {}; проба перед отправкой — на блоке {probe_block}",
            req.side, req.qty, req.asset.ticker, req.worst_price
        ),
    });
}

use crate::gateway::tip_budget::{Gross, ProfitBudget};

type ReducedBuy = tokio::sync::oneshot::Receiver<Option<(Decimal, std::time::Instant)>>;

tokio::task_local! { static ROUTER_FLOOR: U256; }

pub(super) fn tipped_router_floor() -> Option<U256> {
    ROUTER_FLOOR.try_with(|v| *v).ok()
}

/// Bind the paying variant to the original plan and preserve its encoded minimum.
pub(super) struct RouterAdmission {
    budget: ProfitBudget,
    reduced_buy: Option<ReducedBuy>,
}

impl RouterAdmission {
    fn bind(
        self,
        request: &TradeRequest,
        parse: &super::swap_ctx::SwapCtx,
        plan: &Plan,
        base: U256,
    ) -> Option<(ProfitBudget, U256)> {
        if parse.wallet.is_none() || request.deal_id.is_empty() {
            return None;
        }
        Some((
            self.ready_budget()?,
            plan.tip_output_floor(base, plan.min_total())?,
        ))
    }

    fn ready_budget(mut self) -> Option<ProfitBudget> {
        if let Some(quote) = &mut self.reduced_buy {
            let (net, deadline) = quote.try_recv().ok()??;
            self.budget.expires = self.budget.expires.min(deadline);
            if std::time::Instant::now() >= self.budget.expires {
                return None;
            }
            self.budget.profit_usdt = self.budget.profit_usdt.min(net);
        }
        (self.budget.profit_usdt > self.budget.min_usdt).then_some(self.budget)
    }
}

pub(super) fn wallet_input<'a>(
    steps: impl Iterator<Item = &'a super::chain::Step>,
) -> Option<U256> {
    steps
        .filter(|step| step.from_wallet)
        .try_fold(U256::ZERO, |sum, step| {
            sum.checked_add(step.order.amount_in)
        })
}

/// Evaluate the final prepared route (after approvals, re-quote, or measured output).
/// The original swap minimum remains byte-identical on all channels.
pub(super) fn router_budget(
    ctx: &Ctx,
    req: &TradeRequest,
    decimals: (u8, u8),
    input: impl FnOnce() -> Option<U256>,
    expected: impl FnOnce() -> Option<rust_decimal::Decimal>,
) -> Option<RouterAdmission> {
    use super::super::num;
    let budget = crate::gateway::tip_budget::current()?;
    if !super::ur_tip::pinned_chain(super::super::node::chain_id::chain_id(ctx).ok()?)
        // Решение 530: бюджет чаевых — только когда расчётная монета площадки = валюте её сети (dex.net_currency).
        || ctx.text("venue.quote_asset").ok()? != ctx.text(crate::settings::net_currency::KEY).ok()?
    {
        return None;
    }
    let expected = expected()?;
    let paid = || num::to_decimal(input()?, decimals.1);
    final_budget(
        budget,
        req.side,
        req.qty,
        paid,
        expected,
        crate::core::tip_reprice::reduced_buy,
    )
}

fn final_budget(
    mut budget: ProfitBudget,
    side: crate::core::types::Side,
    qty: rust_decimal::Decimal,
    paid: impl FnOnce() -> Option<rust_decimal::Decimal>,
    expected: rust_decimal::Decimal,
    reprice: impl FnOnce(Decimal, Decimal) -> Option<ReducedBuy>,
) -> Option<RouterAdmission> {
    use crate::core::types::Side;
    use rust_decimal::Decimal;
    if expected <= Decimal::ZERO {
        return None;
    }
    let mut reduced_buy = None;
    match (side, budget.planned_gross?) {
        (Side::Buy, Gross::Buy { .. }) => {
            let input = paid()?;
            if input <= Decimal::ZERO {
                return None;
            }
            budget = budget.after_buy(input)?;
            if expected < qty {
                reduced_buy = Some(reprice(expected, input)?);
            }
        }
        (Side::Sell, Gross::Sell { proceeds }) => {
            let delta = expected.checked_sub(proceeds)?;
            budget.profit_usdt = budget.profit_usdt.checked_add(delta)?;
        }
        _ => return None,
    }
    (budget.profit_usdt > budget.min_usdt).then_some(RouterAdmission {
        budget,
        reduced_buy,
    })
}

/// Обмен после разрешений: база проверки баланса — баланс выходного токена кошелька, прочитанный прямо перед подписью
/// обмена; чаевые — к обмену. Принимает: окружение, место в очереди, план, отметку «идёт обмен» (держится до занятия
/// nonce обмена). Возвращает: итог транзакции обмена. Ошибки: каналы, узел (баланс), резерв BNB.
pub(super) async fn send_swap(
    env: &Env,
    slot: &Slot,
    p: Plan,
    guard: SwapGuard,
    trade: (&TradeRequest, &super::swap_ctx::SwapCtx),
    admission: Option<RouterAdmission>,
    rebuild: Option<super::replace::PlanRebuild>,
) -> GatewayResult<txs::Done> {
    let base = balances::token_units(&env.ctx, p.token_out, p.wallet).await?;
    let data = p.data(base);
    // Продажа BNB (решение 62): сумма и газ — только сверх резерва на газ (exec/native.rs).
    if !p.value().is_zero() {
        native::reserve_ok(env, p.wallet, (p.router, &data), p.value()).await?;
    }
    // Решение 497 (S1): запрос и контекст разбора — в строку попыток до отправки (exec/restart_row.rs).
    let outgoing = super::restart_row::scope(
        trade.0.clone(),
        trade.1.clone(),
        txs::send(env, slot, p.router, data, p.value(), true, Some(guard)),
    );
    if p.direct_market().is_some() {
        super::solidly_direct::SENDING.scope((), outgoing).await
    } else if let Some((budget, floor)) = admission
        .filter(|_| super::ur_tip::pinned_router(p.router))
        .and_then(|a| a.bind(trade.0, trade.1, &p, base))
    {
        let linked = super::super::send::tip_variants::with_trade(trade.0, trade.1, outgoing);
        let tipped = crate::gateway::tip_budget::scope(Some(budget), Box::pin(linked));
        ROUTER_FLOOR.scope(floor, Box::pin(tipped)).await
    } else if let Some(rp) = rebuild {
        // Решение 497 (R1): замещение только в этой ветке (без брони). Новый план обязан иметь тот же router (to),
        // тот же token_out и тот же вид value; calldata — с ИСХОДНЫМ base (пока nonce не занят, баланс token_out тот же).
        let (router, token_out, native) = (p.router, p.token_out, !p.value().is_zero());
        let ctx = env.ctx.clone();
        let rb: super::replace::Rebuild = std::sync::Arc::new(move || {
            let (rp, ctx) = (rp.clone(), ctx.clone());
            Box::pin(async move {
                let p2 = rp().await?;
                if p2.router != router
                    || p2.token_out != token_out
                    || p2.value().is_zero() == native
                {
                    return Err(ctx.err(
                        ErrorCode::NoRoute,
                        "замещение: другой роутер, монета выхода или вид value",
                    ));
                }
                Ok(super::replace::Rebuilt {
                    to: p2.router,
                    data: p2.data(base),
                    value: p2.value(),
                })
            })
        });
        super::replace::scope(rb, outgoing).await
    } else {
        outgoing.await
    }
}

/// Снимки именно тех пулов, из которых подготовлена отправка, и действительный минимум calldata.
/// Форматируем только при подтверждённом отказе: обычный обмен не читает узел и не пишет журнал.
pub(super) fn rejection_state(
    mut error: crate::gateway::errors::GatewayError,
    entries: &[&super::super::pools::registry::Entry],
    probe_block: u64,
    min_out: U256,
) -> crate::gateway::errors::GatewayError {
    use std::fmt::Write;

    if error.code != ErrorCode::ChannelRejected {
        return error;
    }
    let _ = write!(
        error.message,
        "; блок подготовки {probe_block}, minOut (единиц токена выхода) {min_out}, шагов {}",
        entries.len()
    );
    // Несколько путей могут использовать одно состояние. Ограничиваем только размер диагностической строки.
    for entry in entries.iter().take(4) {
        let pool = &entry.pool;
        let _ = write!(
            error.message,
            "; {} {:?} #{} получен {}",
            pool.family,
            pool.reference,
            pool.block,
            pool.received_at
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
        );
    }
    error
}

#[cfg(test)]
#[path = "router_budget_tests.rs"]
mod router_budget_tests;

/// Код ошибки разрешения (approve), не вошедшего успешно (решение 497, Q7). Принимает: исход транзакции разрешения.
/// Возвращает: NotIncluded (nonce занят отменой, хеш — в tx.cancel_hash) — TxNotIncluded: повтор продажи безопасен
/// (решение 229); прочее (откат в блоке) — SwapReverted, как раньше. Все сети (файл общий). Ошибок нет.
fn approve_fail_code(outcome: TxOutcome) -> ErrorCode {
    if outcome == TxOutcome::NotIncluded {
        ErrorCode::TxNotIncluded
    } else {
        ErrorCode::SwapReverted
    }
}

#[cfg(test)]
#[path = "swap_send_q7_tests.rs"]
mod q7_tests;
