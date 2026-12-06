//! Файл: venues/bsc_dex/exec/trade.rs
//! Что делает: сделка DEX по маршруту из котировки — выбор пути исполнения и общие шаги. Прямой режим (один пул или
//! пара пулов через промежуточную монету, решение 52) — exec/trade_direct.rs; умный маршрут (RouteMode::Smart) —
//! exec/trade_smart.rs. Общие шаги здесь: адреса и decimals сторон, проверка цены и минимум доли (exec/order.rs),
//! отправка разрешений и обмена — exec/swap_send.rs (реэкспорт отсюда).
//! Решение 121 B1 (как решение 99 у KyberSwap): если разрешения отправлялись — маршрут, минимумы и calldata обмена
//! собираются заново и снова сверяются с req.worst_price; новое разрешение после этого — отказ (no_new_approvals).
//! Не исполнилось — ошибка с фактом транзакции (газ мог сгореть), повторов нет (стартовое правило Тиграна).
//! Графовый маршрут (RouteMode::Graph, решения 83, 84): перед формированием ордера — предторговая верификация точечным
//! Multicall3 (exec/verify_gate.rs) за правилом шлюза: Reject → ошибка, ордер не формируем; Ok → свежие amountOutMin
//! по ногам. Дальше по форме (quote/graph_route::graph_form): прямая (одна доля, один хоп) — exec/trade_direct.rs;
//! один Universal Router PancakeSwap — умным (exec/trade_smart.rs); мульти-роутер — атомарным бандлом (exec/bundle_trade.rs),
//! а при заданном exec.executor_address — одной транзакцией через свой исполнитель ArbExecutor (exec/executor/trade.rs,
//! решение 122, часть X).
//! sends_tip — тот же выбор пути для плана: чаевые канала и газ их перевода в котировке только у путей одной
//! транзакцией; у бандла свопов их нет (Тигран 09.11: согласовано; вызывает quote/mod.rs).
//! Кто вызывает: venue.rs (контракт trade), quote/mod.rs (sends_tip); общие шаги — exec/trade_direct.rs, exec/trade_smart.rs,
//! exec/bundle_trade.rs, exec/verify_gate.rs.
//! От чего зависит: exec/swap_ctx.rs (подпись в «чем найти», решение 231), exec/trade_direct.rs, exec/trade_smart.rs, exec/bundle_trade.rs, exec/executor/*, exec/verify_gate.rs, exec/order.rs,
//! exec/plan.rs, exec/txs.rs, exec/native.rs, quote/graph_route.rs, wallet/nonce.rs, wallet/inflows.rs, wallet/balances.rs.
//! Настройки: exec.dex_slippage_pct, exec.executor_address [bsc_dex] (допуск; исполнитель); через вызываемые — dex.*, send.*, channel.*.
//! Уведомление: dex.rebuilt_after_approve (маршрут собран заново после разрешений, решение 121 B1).
//! Решение 121 B7: итог и любая ошибка сделки подписаны исполнителем (exec/result.rs by) — здесь, для всех путей
//! («свой сборщик: прямой / умный / бандл / исполнитель»).
//!
//! Минимум выхода и проверка цены — exec/order.rs (худшая цена ≤ 0 или минимум 0 — ошибка до отправки).
//! Нативная монета BNB (решение 62) — exec/native.rs: WRAP_ETH / UNWRAP_WETH в той же транзакции, резерв на газ не трогается.

use std::sync::Arc;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{DexRoute, RouteMode, TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::pools::registry::Registry;
use super::super::quote::Quoting;
use super::super::quote::graph_route::{self, GraphForm};
use super::super::wallet::nonce::Nonces;
pub use super::order::{check_price, order, worst_positive};
pub(super) use super::swap_send::send_swap;
pub use super::swap_send::{no_new_approvals, rebuilt_notice, send_approvals, with_approve_gas};
use super::txs::Env;
use super::{bundle_trade, executor, result, trade_direct, trade_smart, verify_gate};

/// Сделка. Итог и любая ошибка подписаны исполнителем (решение 121 B7): «свой сборщик: прямой / умный / бандл» —
/// по форме маршрута из запроса (как выберет run). Ошибки: NoRoute, QuoteMismatch (цена хуже допустимой),
/// CoinNotChecked, настройки, каналы, SwapReverted / TxNotIncluded / NonceConflict (с фактом транзакции).
pub async fn trade(
    q: &Quoting,
    env: &Env,
    nonces: &Nonces,
    req: TradeRequest,
) -> GatewayResult<TradeResult> {
    // Решение 500 (Р21 п. 1): очередь кошелька остановлена — попытка сделки к узлу не ходит (ни верификации, ни сборки,
    // ни approve): та же ошибка QueueHalted «не отправлено», что дал бы acquire после всех запросов.
    nonces.not_halted(&q.ctx)?;
    let who = req.route.as_ref().map_or(result::BY_DIRECT, |r| {
        by_whom(
            &q.ctx,
            &q.reg,
            r,
            super::native::is_native(&q.ctx, &req.asset),
        )
    });
    // Решение 231 (дополнение): подпись — и в «чем найти» ошибки «исход неизвестен» (позднее выяснение подпишет так же).
    let oasis_route = req
        .route
        .as_ref()
        .filter(|r| {
            r.legs.iter().flat_map(|l| &l.hops).any(|hop| {
                q.reg
                    .entry(&hop.pool)
                    .is_some_and(|e| super::super::quote::oasis_pricing::is_oasis(&e))
            })
        })
        .cloned();
    // The same route future is polled in its current task, with the Oasis context when needed.
    // Решение 497 (E1): подпись операции для алерта застревания (exec/op_label.rs).
    let (side, coin) = (req.side, req.asset.ticker.clone());
    let trade = Box::pin(super::op_label::scope(side, coin, run(q, env, nonces, req)));
    let result = if let Some(route) = oasis_route {
        super::oasis_direct::scope(q, &route, trade).await
    } else {
        trade.await
    };
    result::by(result, who).map_err(|e| super::swap_ctx::who(e, who))
}

/// Кто исполнит маршрут — по тем же правилам, что выбор пути в run: умный режим — умный; граф — по форме
/// (quote/graph_route::graph_form), форма «бандл», которую берёт исполнитель (executor::takes), — исполнитель (решение 122);
/// иначе прямой. Ошибок нет (адрес не читается — подпись бандла, сама сделка вернёт ошибку настройки).
fn by_whom(ctx: &Ctx, reg: &Registry, route: &DexRoute, native: bool) -> &'static str {
    match route.mode {
        RouteMode::NativeRfqSettlement(_) => super::super::native_rfq::LABEL,
        RouteMode::Rfq(_) | RouteMode::RfqIndicative => {
            // У первых маршрутов Hashflow отсутствовал маркер источника. Для отправленного
            // обмена восстановление берёт первоначальное имя исполнителя из SwapCtx.who.
            match route.exec_note.as_deref() {
                Some(super::super::dexalot::LABEL) => super::super::dexalot::LABEL,
                Some(super::super::tokenlon::LABEL) => super::super::tokenlon::LABEL,
                Some(super::super::airswap::LABEL) => super::super::airswap::LABEL,
                Some(super::super::textile::LABEL) => super::super::textile::LABEL,
                Some(super::super::epsilon::DIRECT) => super::super::epsilon::DIRECT,
                Some(super::super::epsilon::LABEL) => super::super::epsilon::LABEL,
                Some(super::super::gladius::LABEL) => super::super::gladius::LABEL,
                Some(super::super::native_rfq::LABEL) => super::super::native_rfq::LABEL,
                _ => "Hashflow RFQT",
            }
        }
        RouteMode::ZeroEx(_) => super::super::zeroex::LABEL,
        RouteMode::PropSettlementSlot(_) => "PropAMM",
        RouteMode::Slot(_) | RouteMode::SlotIndicative => "FermiSwap",
        RouteMode::PancakeX(_) => super::super::pancakex::market::LABEL,
        RouteMode::Raindex(_) | RouteMode::RaindexSettlement(_) => super::super::raindex::LABEL,
        RouteMode::Relay(_) | RouteMode::RelayIndicative => "Ryze",
        RouteMode::Orderbook(_) | RouteMode::OrderbookIndicative
            if route.exec_note.as_deref() == Some(super::super::epsilon::DIRECT) =>
        {
            super::super::epsilon::DIRECT
        }
        RouteMode::Orderbook(_) | RouteMode::OrderbookIndicative
            if route.exec_note.as_deref() == Some(super::super::epsilon::LABEL) =>
        {
            super::super::epsilon::LABEL
        }
        RouteMode::Orderbook(_) | RouteMode::OrderbookIndicative => "Hanji",
        RouteMode::Smart => result::BY_SMART,
        RouteMode::Graph => match graph_route::graph_form(ctx, route) {
            GraphForm::Direct => result::BY_DIRECT,
            GraphForm::OneUr => result::BY_SMART,
            GraphForm::Bundle
                if matches!(executor::takes(ctx, reg, route, native), Ok(Some(_))) =>
            {
                result::BY_EXECUTOR
            }
            GraphForm::Bundle => result::BY_BUNDLE,
        },
        RouteMode::Direct => result::BY_DIRECT,
    }
}

/// Отправит ли путь исполнения маршрута чаевые канала — для плана (Тигран 09.11: согласовано — план совпадает с
/// фактом). Путь — тот же выбор, что в run (by_whom): одиночная транзакция (прямой, умный, исполнитель — exec/txs.rs
/// send с чаевыми) — да; бандл свопов графа (exec/bundle_send.rs → send::dispatch_slice, чаевых не принимает) — нет.
/// Маршрута нет или графовый маршрут неисполним (сделки нет, путь не выбирается) — да, как было.
/// Принимает: окружение, маршрут котировки, нативная ли монета (exec/native.rs). Ошибок нет.
pub fn sends_tip(ctx: &Ctx, reg: &Registry, route: Option<&DexRoute>, native: bool) -> bool {
    match route {
        Some(r) if r.mode == RouteMode::Graph && r.executable => {
            by_whom(ctx, reg, r, native) != result::BY_BUNDLE
        }
        _ => true,
    }
}

/// Выбор пути исполнения и сама сделка (без подписи исполнителя). Ошибки: как у trade.
async fn run(
    q: &Quoting,
    env: &Env,
    nonces: &Nonces,
    req: TradeRequest,
) -> GatewayResult<TradeResult> {
    let ctx = &q.ctx;
    // Данные пулов отстают (лента квитанций догоняет, решение 72) — сделки нет.
    q.lag.check(ctx)?;
    let route = req.route.clone().ok_or_else(|| {
        ctx.err(
            ErrorCode::NoRoute,
            "В запросе нет маршрута DEX из котировки",
        )
    })?;
    // Графовый маршрут (решения 80, 84): неисполнимый как есть — отказ до сделки (деньги не рискуют). Исполнимый —
    // по форме (quote/graph_route::graph_form): прямая (одна доля, один хоп) идёт прямым путём (trade_direct); один Universal
    // Router PancakeSwap — умным путём (как RouteMode::Smart); мульти-роутер — атомарным бандлом свопов (exec/bundle_trade).
    // Предторговая верификация (решение 83) — для всех форм; её свежие amountOutMin по ногам идут в исполнение.
    let mut graph_mins: Option<Vec<Decimal>> = None;
    // Решение «335 (В1, пакет)»: окружение котировки со свежими записями пулов маршрута из верификации — проба крючков
    // перед сделкой (exec/trade_probe.rs hooks_again) берёт их на блоке верификации, не читая пулы второй раз.
    let mut graph_q: Option<Quoting> = None;
    if route.mode == RouteMode::Graph {
        if !route.executable {
            let why = route
                .exec_note
                .clone()
                .unwrap_or_else(|| "граф-маршрут не исполним как есть (решение 84)".to_string());
            return Err(ctx.err(ErrorCode::NoRoute, why));
        }
        // Предторговая верификация за правилом шлюза (решение 83): Reject → ошибка, ордер не формируем;
        // Ok → свежие amountOutMin по ногам.
        let verified = verify_gate::gate(q, env, &req, &route).await?;
        let q: &Quoting = graph_q.insert(Quoting {
            route_fresh: Some(Arc::new(verified.fresh.clone())),
            ..q.clone()
        });
        match graph_route::graph_form(ctx, &route) {
            GraphForm::Direct => graph_mins = Some(verified.amount_out_min),
            GraphForm::OneUr => {
                return trade_smart::trade(
                    q,
                    env,
                    nonces,
                    req,
                    &route,
                    Some(verified.amount_out_min),
                )
                .await;
            }
            // Решение 122 (часть X): задан exec.executor_address — одной транзакцией через свой исполнитель.
            GraphForm::Bundle => {
                let cash_target = super::super::quote::vista_pricing::native_cash_target(&route);
                let is_native = super::native::is_native(ctx, &req.asset) || cash_target.is_some();
                if let Some(x) = executor::takes(ctx, &q.reg, &route, is_native)? {
                    return executor::trade::trade(q, env, nonces, req, &route, verified, x).await;
                }
                if cash_target.is_some() {
                    return Err(ctx.err(
                        ErrorCode::NoRoute,
                        "Поручению оплаты ETH нужен выбранный исполнитель",
                    ));
                }
                return bundle_trade::trade(q, env, nonces, req, &route, verified).await;
            }
        }
    }
    let q = graph_q.as_ref().unwrap_or(q);
    let leg = match (route.mode, route.legs.as_slice()) {
        (RouteMode::Smart, _) => {
            return trade_smart::trade(q, env, nonces, req, &route, None).await;
        }
        (RouteMode::Direct | RouteMode::Graph, [leg]) => leg.clone(),
        _ => {
            return Err(ctx.err(ErrorCode::NoRoute, "Прямой маршрут должен быть одной долей"));
        }
    };
    if route.mode == RouteMode::Direct
        && let [h] = leg.hops.as_slice()
        && q.reg
            .entry(&h.pool)
            .is_some_and(|e| super::super::quote::ekubo_v2_pricing::enabled(&e))
    {
        let native = super::native::is_native(ctx, &req.asset)
            || super::native::cash(ctx, &ctx.text("venue.quote_asset")?, q.tokens.usdt(ctx)?);
        return Box::pin(super::ekubo_v2_direct::NATIVE.scope(
            native,
            trade_direct::trade(q, env, nonces, req, &route, &leg, graph_mins),
        ))
        .await;
    }
    if route.mode == RouteMode::Direct
        && let [h] = leg.hops.as_slice()
        && q.reg
            .entry(&h.pool)
            .is_some_and(|e| super::super::quote::vista_pricing::native_router(&e))
    {
        let native = super::native::is_native(ctx, &req.asset)
            || super::super::quote::vista_pricing::cash(
                ctx,
                &ctx.text("venue.quote_asset")?,
                q.tokens.usdt(ctx)?,
            );
        return Box::pin(super::vista_direct::NATIVE.scope(
            (
                native,
                matches!(
                    h.fee_mode,
                    Some(
                        crate::core::types::RouterFeeMode::NativeGrossMinimum
                            | crate::core::types::RouterFeeMode::NativeSettlement {
                                gross_minimum: true
                            }
                    )
                ),
                super::mint_club_direct::selected(&leg),
            ),
            trade_direct::trade(q, env, nonces, req, &route, &leg, graph_mins),
        ))
        .await;
    }
    if route.mode == RouteMode::Direct
        && let [hop] = leg.hops.as_slice()
        && q.reg
            .get(&hop.pool)
            .is_some_and(|e| super::super::quote::frax_pricing::is_frax(&e))
    {
        return Box::pin(super::frax_direct::SCOPE.scope(
            (),
            trade_direct::trade(q, env, nonces, req, &route, &leg, graph_mins),
        ))
        .await;
    }
    if route.mode == RouteMode::Direct
        && let [h] = leg.hops.as_slice()
        && q.reg.get(&h.pool).is_some_and(|e| {
            e.family.variant == super::super::pools::family_variant::Variant::WhiteSwap
        })
    {
        return Box::pin(super::white_direct::SCOPE.scope(
            (),
            trade_direct::trade(q, env, nonces, req, &route, &leg, graph_mins),
        ))
        .await;
    }
    trade_direct::trade(q, env, nonces, req, &route, &leg, graph_mins).await
}

/// Адреса монеты и расчётной монеты и их decimals. Ошибки: NoRoute (у монеты нет адреса в сети площадки), NotConfigured, узел.
pub async fn sides(q: &Quoting, req: &TradeRequest) -> GatewayResult<(Address, Address, (u8, u8))> {
    let ctx = &q.ctx;
    let coin = req.asset.contract.ok_or_else(|| {
        ctx.err(
            ErrorCode::NoRoute,
            format!(
                "{}: нет адреса контракта в {}",
                req.asset.ticker,
                super::super::place_label::network(ctx)
            ),
        )
    })?;
    let usdt = q.tokens.usdt(ctx)?;
    let decs = (
        q.tokens.decimals(ctx, coin).await?,
        q.tokens.decimals(ctx, usdt).await?,
    );
    Ok((coin, usdt, decs))
}
