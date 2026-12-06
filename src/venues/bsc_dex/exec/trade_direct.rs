//! Файл: venues/bsc_dex/exec/trade_direct.rs
//! Что делает: сделка прямого маршрута DEX (одна доля: один пул или пара пулов через промежуточную монету, решение 52 —
//! exec/live.rs, exec/chain.rs): пересчёт по живому состоянию пулов, проверка худшей цены, минимум «получить не
//! меньше», сверка с квотером на сумме сделки (решение 32, exec/precheck.rs), разрешения (Permit2), обмен через
//! Universal Router с проверкой реально полученного баланса в той же транзакции, ожидание итога своим узлом, факт по
//! логам. Минимум выхода — exec/leg_min.rs (решение 228; одна доля — как раньше); графовая прямая форма (решение 83) —
//! минимум предторговой верификации нижней границей последнему шагу.
//! Решение 121 B1 (как решение 99): если разрешения отправлялись (каждое ждёт блока — секунды), маршрут, минимумы и
//! calldata обмена собираются ЗАНОВО на живом состоянии и снова сверяются с req.worst_price (у графа — повторная
//! верификация); свежей сборке нужно новое разрешение — своп не отправляется (QuoteMismatch), второго approve нет.
//! Выходной токен не должен ждать поступлений во время обмена (wallet/inflows.rs); чаевые — только к обмену.
//! Итог и ошибку подписывает исполнителем «свой сборщик: прямой» вызывающий (exec/trade.rs, решение 121 B7). Повторов нет (стартовое правило Тиграна).
//! Решение 177: продажа выхода (TradeRequest.exit_position) при расхождении с квотером — продажа по квотеру
//! (exec/exit_quote.rs): ожидаемое, худшая цена и минимумы — от квотера; строка «— продажа по квотеру» — в журнал и в
//! TradeResult.executor (хронология сделки). Остальные — решение 261: сверка односторонняя (квотер меньше расчёта
//! больше допуска — стоп; больше — сделка идёт, строка «в нашу сторону» в хронологию — exec/quoter_favour.rs).
//! Решение 248 (кейс SMARS 10.11): проба продажи выхода откатилась «мало на выходе» (custom error Universal Router,
//! exec/ur_short.rs) — пере-замер реального выхода и новый минимум (exec/ur_remeasure.rs), как 247 у исполнителя.
//! Кто вызывает: exec/trade.rs (RouteMode::Direct и графовая прямая форма).
//! От чего зависит: exec/trade.rs (общие шаги), exec/swap_ctx.rs (контекст разбора в «чем найти», решение 231), check/sim_base.rs (блок пробы, решение 127), exec/live.rs, exec/chain.rs, exec/plan.rs, exec/native.rs,
//! exec/trade_direct_prep.rs (подготовка доли), exec/quoter_favour.rs (журнал «в нашу сторону»), exec/ur_remeasure.rs (проба и пере-замер), exec/executor/trade.rs (expected, coin_tax), exec/verify_gate.rs, exec/leg_min.rs, exec/result.rs, quote/direct.rs, quote/via.rs,
//! wallet/nonce.rs, wallet/inflows.rs, pools/registry.rs.
//! Настройки: через вызываемые — exec.dex_slippage_pct, dex.*, verify.*, send.*, channel.*.

use rust_decimal::Decimal;

use crate::core::types::{DexRoute, RouteLeg, Side, TradeRequest, TradeResult};
use crate::gateway::errors::GatewayResult;
use crate::gateway::events::MarketEvent;

use super::super::check::sim_base::{self, Base};
use super::super::pools::registry::Entry;
use super::super::quote::via::Via;
use super::super::quote::{Quoting, direct};
use super::super::wallet::nonce::Nonces;
use super::executor::trade::{coin_tax, expected};
use super::native;
use super::plan::{self, Plan};
use super::swap_ctx::SwapCtx;
use super::trade::{
    no_new_approvals, rebuilt_notice, send_approvals, send_swap, sides, with_approve_gas,
    worst_positive,
};
use super::trade_direct_prep::{Prep, prepare};
use super::txs::Env;
use super::{quoter_favour, result, ur_remeasure, verify_gate};

/// Сделка прямого маршрута. Принимает: котировку, окружение, очередь кошелька, запрос, маршрут из запроса, его долю,
/// свежие минимумы графовой верификации (Some — графовая прямая форма; None — классика). Ошибки: NoRoute,
/// QuoteMismatch (цена хуже допустимой, новое разрешение после approve), CoinNotChecked, настройки, каналы,
/// SwapReverted / TxNotIncluded / NonceConflict / OutcomeUnknown (с фактом транзакции).
pub async fn trade(
    q: &Quoting,
    env: &Env,
    nonces: &Nonces,
    req: TradeRequest,
    route: &DexRoute,
    leg: &RouteLeg,
    graph_mins: Option<Vec<Decimal>>,
) -> GatewayResult<TradeResult> {
    let ctx = &q.ctx;
    worst_positive(ctx, &req)?;
    let (coin, usdt, decs) = sides(q, &req).await?;
    let out_token = if req.side == Side::Buy { coin } else { usdt };
    let notice = |text: String| {
        env.stats.emit(MarketEvent::Notice {
            venue: ctx.venue(),
            code: "dex.swap_waits_inflow".into(),
            text,
        });
    };
    let guard = env.inflows.swap(ctx, out_token, &notice).await?;
    let taxes = direct::taxes_at(q, &req.asset, Some(req.qty))?;
    let v = Via {
        q,
        coin,
        usdt,
        side: req.side,
        taxes: &taxes,
        coin_dec: decs.0,
        usdt_dec: decs.1,
    };
    let is_native = native::is_native(ctx, &req.asset);
    super::market_plan::router_shape(q, route, leg, is_native, usdt)?;
    if leg.hops.iter().any(|h| {
        q.reg
            .entry(&h.pool)
            .is_some_and(|e| super::temple_wallet::enabled(&e))
    }) && (leg.hops.len() != 1
        || route.legs.len() != 1
        || route.mode != crate::core::types::RouteMode::Direct
        || is_native
        || native::cash(ctx, &ctx.text("venue.quote_asset")?, usdt))
    {
        return Err(ctx.err(
            crate::gateway::errors::ErrorCode::NoRoute,
            "TempleDAO: прямому модулю требуется один ERC20 шаг кошелька",
        ));
    }
    if let Some(e) = leg
        .hops
        .iter()
        .filter_map(|h| q.reg.entry(&h.pool))
        .find(|e| super::carbon_direct::enabled(e))
        && (leg.hops.len() != 1
            || route.legs.len() != 1
            || route.mode != crate::core::types::RouteMode::Direct
            || !matches!(&e.pool.state,crate::core::types::PoolState::Carbon(s) if s.native_side.is_some()==(is_native||native::cash(ctx,&ctx.text("venue.quote_asset")?,usdt))))
    {
        return Err(ctx.err(
            crate::gateway::errors::ErrorCode::NoRoute,
            "Carbon: требуется прямая сделка в выбранной физической валюте",
        ));
    }
    if leg.hops.iter().any(|h| {
        q.reg
            .entry(&h.pool)
            .is_some_and(|e| super::mint_club_direct::enabled(&e))
    }) && (leg.hops.len() != 1
        || route.legs.len() != 1
        || route.mode != crate::core::types::RouteMode::Direct
        || is_native
        || native::cash(ctx, &ctx.text("venue.quote_asset")?, usdt))
    {
        return Err(ctx.err(
            crate::gateway::errors::ErrorCode::NoRoute,
            "Mint Club: требуется прямая сделка ERC20 владельца",
        ));
    }
    let mut prep = prepare(&v, &req, leg, graph_mins.as_deref(), decs, is_native).await?;
    let slot = nonces.acquire(ctx).await?;
    let wallet = slot.from;
    let selected = super::market_plan::Selection::for_leg(leg);
    let (mut p, mut at) = build(q, &prep, wallet, selected).await?;
    let approved = send_approvals(env, &slot, &p.approvals).await?;
    // Решение 236, дополнение (техлид 09.11): газ разрешений — в итог обмена и в любую ошибку после них (swap_send.rs).
    let out: GatewayResult<TradeResult> = async {
        if approved.is_some() {
            // Решение 121 B1: разрешения ждали своих блоков — маршрут и минимумы устарели. Графу — свежая верификация
            // (минимумы и граница сделки), затем пересчёт доли по живому состоянию и новая сборка обмена.
            let mins = match graph_mins {
                Some(_) => Some(verify_gate::gate(q, env, &req, route).await?.amount_out_min),
                None => None,
            };
            prep = prepare(&v, &req, leg, mins.as_deref(), decs, is_native).await?;
            (p, at) = build(q, &prep, wallet, selected).await?;
            no_new_approvals(ctx, &p)?;
            rebuilt_notice(env, &req, at.number);
        }
        let router = is_native.then_some(p.router);
        let tin = if req.side == Side::Buy { usdt } else { coin };
        let early_parse = || {
            SwapCtx::swap(
                wallet,
                (tin, out_token),
                decs,
                router.as_slice(),
                None,
                None,
            )
        };
        let work = async {
            let entries: Vec<&Entry> = prep.path.hops.iter().map(|h| &h.entry).collect();
            // Решение 248 (кейс SMARS): откат продажи выхода «мало на выходе» — пере-замер реального выхода
            // (exec/ur_remeasure.rs): план заново с минимумами шагов 1 ед., замер, новый минимум проверки баланса.
            let mut measured_bound = None;
            if let Some(orig) = ur_remeasure::check(env, &req, &p, &entries, at).await? {
                let exp = [(expected(&prep.path, req.side), coin_tax(&v, &prep.path))];
                let old = p.min_total();
                ur_remeasure::unit_mins(prep.steps.iter_mut());
                let (probe, at2) = build(q, &prep, wallet, selected).await?;
                no_new_approvals(ctx, &probe)?;
                let (fixed, line, bound) = ur_remeasure::measure(
                    env,
                    &req,
                    probe,
                    &entries,
                    at2,
                    &exp,
                    (old, decs.1),
                    orig,
                )
                .await?;
                measured_bound = Some(bound);
                p = fixed;
                at = at2;
                prep.note = Some(
                    prep.note
                        .take()
                        .map_or(line.clone(), |n| format!("{n}; {line}")),
                );
            }
            // Решение 261: «в нашу сторону» — в журнал один раз, по последней подготовке.
            quoter_favour::log(ctx, &req, &prep.favour).await;
            // Решение 231 (дополнение): контекст разбора — в «чем найти» любой ошибки «исход неизвестен» ниже (exec/swap_ctx.rs).
            let mut sc = SwapCtx::swap(
                wallet,
                (tin, out_token),
                decs,
                router.as_slice(),
                None,
                prep.note.clone(),
            );
            super::market_receipt::capture(&mut sc, &p, wallet);
            let min_out = p.min_total();
            let admission = super::swap_send::router_budget(
                ctx,
                &req,
                decs,
                || super::swap_send::wallet_input(prep.steps.iter()),
                || measured_bound.or_else(|| Some(expected(&prep.path, req.side))),
            );
            // Решение 497 (R1): замещение — только продажа выхода, план не из пере-замера (ограничение интегратора) и
            // без особого состояния рынка (модульные/подписанные поручения, RFQ, доказательства рынка) — иначе на сроке
            // только пустая отмена.
            let special = sc.registered_v3.is_some()
                || sc.module_order().is_some()
                || sc.tokenlon.is_some()
                || sc.native_rfq.is_some()
                || sc.shiba.is_some()
                || sc.ammalgam.is_some()
                || sc.empire.is_some()
                || sc.prop.is_some();
            let rebuild = (req.side == Side::Sell
                && crate::gateway::exit_scope::is_exit()
                && measured_bound.is_none()
                && !special)
                .then(|| {
                    rebuild_of(
                        q,
                        env,
                        &req,
                        route,
                        leg,
                        graph_mins.is_some(),
                        (coin, usdt, decs),
                        (is_native, wallet, selected),
                        &prep,
                    )
                });
            let outgoing = send_swap(env, &slot, p, guard, (&req, &sc), admission, rebuild);
            let d = super::settlement_swap::with_parse(&sc, outgoing)
                .await
                .map_err(|e| {
                    sc.attach(super::swap_send::rejection_state(
                        e, &entries, at.number, min_out,
                    ))
                })?;
            GatewayResult::Ok((d, sc))
        };
        let (d, sc) =
            super::direct_claim::scope(env, &slot, &req, early_parse, Box::pin(work)).await?;
        drop(slot);
        let mut sc = SwapCtx {
            tip_bnb: d.tip_bnb,
            ..sc
        };
        super::market_receipt::check_module_cancel(ctx, &sc, &d)
            .await
            .map_err(|e| sc.attach(e.with_tx(d.chain.clone())))?;
        if let Some(cancel) = d.chain.cancel_hash
            && let Some(proof) = sc.registered_v3.as_deref().filter(|p| p.market.maverick)
        {
            let inspect = async {
                let receipt = super::super::send::receipt::read(ctx, cancel)
                    .await?
                    .ok_or_else(|| {
                        ctx.err(
                            crate::gateway::errors::ErrorCode::OutcomeUnknown,
                            "Нет квитанции отмены Maverick V2",
                        )
                    })?;
                super::maverick_two_wire::cancelled(
                    ctx,
                    proof,
                    d.chain.hash,
                    cancel,
                    d.chain.nonce,
                    &receipt,
                )
                .await
            }
            .await;
            inspect.map_err(|e| sc.attach(e.with_tx(d.chain.clone())))?;
        }
        if let Some(receipt) = &d.receipt {
            super::market_receipt::included(
                &mut sc,
                ctx,
                d.chain.hash,
                Some(d.chain.nonce),
                receipt,
            )
            .await
            .map_err(|e| sc.attach(e.with_tx(d.chain.clone())))?;
        }
        let mut r = result::with_native_fact(
            ctx,
            req,
            d,
            wallet,
            (tin, out_token),
            decs,
            router.as_slice(),
            Some(&sc),
        )
        .map_err(|e| sc.attach(e))?;
        // Решение 177: «продажа по квотеру» — в хронологию сделки (exec/result.rs by допишет её к исполнителю).
        if prep.note.is_some() && sc.prop.is_none() {
            r.executor = prep.note;
        }
        Ok(r)
    }
    .await;
    with_approve_gas(out, approved)
}

/// Решение 497 (R1; ответы интегратора 05.12): пересборка того же пути на свежих состояниях — так же, как после
/// разрешений: верификация графа (минимумы), prepare + build с тем же выбором, без новых разрешений; путь (пулы) обязан
/// совпасть с исходным, сумма — req.qty, граница — req.worst_price (проверяет prepare). Принимает: котировку,
/// окружение, запрос, маршрут, долю, графовая ли форма, (монета, USDT, точности), (нативная, кошелёк, выбор), исходную
/// подготовку. Возвращает: сборщик плана. Ошибок нет (ошибки — в самой сборке).
#[allow(clippy::too_many_arguments)]
fn rebuild_of(
    q: &Quoting,
    env: &Env,
    req: &TradeRequest,
    route: &DexRoute,
    leg: &RouteLeg,
    graph: bool,
    (coin, usdt, decs): (
        alloy_primitives::Address,
        alloy_primitives::Address,
        (u8, u8),
    ),
    (is_native, wallet, selected): (
        bool,
        alloy_primitives::Address,
        super::market_plan::Selection,
    ),
    prep: &Prep,
) -> super::replace::PlanRebuild {
    let pools0: Vec<_> = prep
        .path
        .hops
        .iter()
        .map(|h| h.entry.pool.reference.clone())
        .collect();
    let (q, env, req, route, leg) = (
        q.clone(),
        env.clone(),
        req.clone(),
        route.clone(),
        leg.clone(),
    );
    std::sync::Arc::new(move || {
        let (q, env, req, route, leg, pools0) = (
            q.clone(),
            env.clone(),
            req.clone(),
            route.clone(),
            leg.clone(),
            pools0.clone(),
        );
        Box::pin(async move {
            let taxes = direct::taxes_at(&q, &req.asset, Some(req.qty))?;
            let v = Via {
                q: &q,
                coin,
                usdt,
                side: req.side,
                taxes: &taxes,
                coin_dec: decs.0,
                usdt_dec: decs.1,
            };
            let mins = match graph {
                true => Some(
                    verify_gate::gate(&q, &env, &req, &route)
                        .await?
                        .amount_out_min,
                ),
                false => None,
            };
            let prep = prepare(&v, &req, &leg, mins.as_deref(), decs, is_native).await?;
            let pools: Vec<_> = prep
                .path
                .hops
                .iter()
                .map(|h| h.entry.pool.reference.clone())
                .collect();
            if pools != pools0 {
                return Err(q.ctx.err(
                    crate::gateway::errors::ErrorCode::NoRoute,
                    "замещение: путь (пулы) изменился",
                ));
            }
            let (p2, _) = build(&q, &prep, wallet, selected).await?;
            no_new_approvals(&q.ctx, &p2)?;
            Ok(p2)
        })
    })
}

/// План обмена на текущем блоке: время блока и разрешения, которых не хватает сейчас (exec/plan.rs). Принимает:
/// котировку, долю, кошелёк. Возвращает: план и базовый блок пробы (голова + 1 с, решение 127 — срок плана от той же
/// головы). Ошибки: NotConfigured, Internal, узел.
async fn build(
    q: &Quoting,
    prep: &Prep,
    wallet: alloy_primitives::Address,
    selected: super::market_plan::Selection,
) -> GatewayResult<(Plan, Base)> {
    let (at, now) = sim_base::head(&q.ctx, &q.heads).await?;
    if let Some(selected) = selected.fluid_hop {
        return Ok((
            Box::pin(super::fluid_lite_plan::hop_plan(
                &q.ctx,
                &prep.steps,
                wallet,
                at.number,
                selected,
            ))
            .await?,
            at,
        ));
    }
    if let ([s], [h]) = (prep.steps.as_slice(), prep.path.hops.as_slice())
        && let Some(market) = selected
            .native_flat
            .map(|_| super::market_plan::Market::NativeFlat)
            .or_else(|| super::market_plan::Market::of(&s.entry))
    {
        let p = Box::pin(market.plan(
            &q.ctx,
            s,
            h,
            (wallet, at.number),
            s.order.token_in == s.entry.usdt,
            selected,
        ))
        .await?;
        return Ok((p, at));
    }
    let p = plan::build(&q.ctx, &prep.steps, wallet, now, false)
        .await?
        .with_native(prep.wrap);
    Ok((p, at))
}
