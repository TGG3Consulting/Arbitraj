//! Файл: venues/bsc_dex/quote/approve_gas.rs
//! Что делает: газ разрешений для котировки (решение 35: «газ approve, первый раз на монету»): есть ли у кошелька
//! разрешения ERC-20 → Permit2 и Permit2 → Universal Router маршрута на сумму сделки; нет — газ, измеренный пробным
//! обменом в первом пуле маршрута (разрешения одни на токен входа первого шага, от пула не зависят).
//! Маршрут через исполнитель ArbExecutor (решение 122, часть X): ERC-20 allowance кошелька исполнителю (память).
//! Решение 271 (ревью): графовый маршрут, первый хоп которого — форк, без исполнителя идёт бандлом, и нога форка
//! берёт ERC-20 approve РОУТЕРУ ФОРКА (dex.router, без Permit2 — exec/bundle.rs, wallet/approve.rs::fork_missing):
//! ERC-20 allowance кошелька роутеру форка (память); dex.universal_router у форка не нужен и не читается.
//! Решение 271 (дополнение): ИСПОЛНИМЫЙ граф формы «бандл» без исполнителя — газ разрешений по ВСЕМ группам бандла
//! (группы Universal Router и пары «токен — роутер форка», как exec/bundle.rs) — quote/approve_bundle.rs; ветка
//! «первый хоп — форк» ниже остаётся только у неисполнимого графа (сигнал).
//! Решение 750: токен входа и сторона замера — по цепочке пулов первой доли (approve_bundle.rs sold), а не по полю coin первого пула.
//! Кто вызывает: quote/mod.rs.
//! От чего зависит: quote/approve_bundle.rs, quote/graph_exec.rs (graph_form), exec/executor/mod.rs (takes), wallet/approve.rs, wallet/allow_cache.rs, wallet/signer.rs, check/state.rs, pools/registry.rs, num.rs.
//! Настройки: dex.universal_router, dex.permit2 [вид пула] (прямой маршрут), dex.router [форк первого хопа], smart.universal_router, smart.permit2
//! [bsc_dex] (умный); через approve.rs — dex.approve_unlimited, dex.permit2_expiration_s.

use crate::core::types::{Quote, RouteMode, Side};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::num;
use super::super::wallet::{approve, signer};
use super::Quoting;

/// Газ разрешений, если их у кошелька ещё нет (решение 35: «газ approve, первый раз на монету»): текущие разрешения
/// ERC-20 → Permit2 и Permit2 → Universal Router маршрута против суммы сделки; газ — измеренный пробным обменом
/// в первом пуле маршрута (разрешения одни на токен, от пула не зависят).
/// Возвращает: единицы газа или None — разрешения уже есть. Ошибки: ключ кошелька, адреса, узел, газ не измерен.
pub async fn units(
    q: &Quoting,
    quote: &Quote,
    coin_dec: u8,
    usdt_dec: u8,
) -> GatewayResult<Option<u64>> {
    Ok(details(q, quote, coin_dec, usdt_dec).await?.map(|(u, _)| u))
}

/// Суммарный замер газа и количество отдельных транзакций разрешений (плата за публикацию Base начисляется каждой).
pub async fn details(
    q: &Quoting,
    quote: &Quote,
    coin_dec: u8,
    usdt_dec: u8,
) -> GatewayResult<Option<(u64, usize)>> {
    let ctx = &q.ctx;
    // Продажа нативной BNB (решение 62): платит роутер из WRAP_ETH — разрешений кошелька нет (exec/native.rs).
    if quote.side == Side::Sell && super::super::exec::native::is_native(ctx, &quote.asset) {
        return Ok(None);
    }
    let bad = || {
        ctx.err(
            ErrorCode::BadResponse,
            "сумма не переводится в единицы токена",
        )
    };
    let route = quote
        .route
        .as_ref()
        .ok_or_else(|| ctx.err(ErrorCode::Internal, "у котировки нет маршрута"))?;
    let (leg, hop) = route
        .legs
        .first()
        .and_then(|l| Some((l, l.hops.first()?)))
        .ok_or_else(|| ctx.err(ErrorCode::Internal, "в маршруте нет пула"))?;
    let e = q
        .reg
        .get(&hop.pool)
        .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "пул маршрута больше не в реестре"))?;
    let (token, amount) = match quote.side {
        Side::Buy => (
            e.usdt,
            num::to_units(quote.avg_price * quote.fillable_qty, usdt_dec),
        ),
        // Решение 750: платит монета сделки — у первого пула она бывает и встречным токеном записи.
        Side::Sell => (
            super::approve_bundle::sold(q, leg).unwrap_or(e.coin),
            num::to_units(quote.fillable_qty, coin_dec),
        ),
    };
    let paid = super::graph_legs::hop_side(&e, token).unwrap_or(quote.side);
    let amount = amount.ok_or_else(bad)?;
    if matches!(hop.fee_mode,Some(crate::core::types::RouterFeeMode::BancorLegacy{native:true,..}|crate::core::types::RouterFeeMode::Mooniswap{native:true,..}|crate::core::types::RouterFeeMode::DefiPlaza{native:true,..}|crate::core::types::RouterFeeMode::YieldBasis{native:true,..}|crate::core::types::RouterFeeMode::BalancerV1{native:true,..}|crate::core::types::RouterFeeMode::BancorV3{native:true,..}|crate::core::types::RouterFeeMode::UniswapV1{native:true,..})) && token==ctx.addr("dex.native_wrapped")?{return Ok(None);}
    if let Some(crate::core::types::RouterFeeMode::FluxEth{target,..})=hop.fee_mode {
        let m=super::super::exec::flux_eth::Market::read(ctx,&e,ctx.dex_addr("dex.universal_router",e.family.id)?!=target)?;
        if target!=m.router{return Err(bad());}
        if token==m.wrapped{return Ok(None);}
        let owner=signer::address(ctx)?; let now=block_time(q).await?;
        if m.module {let current=q.allow.erc20(ctx,token,owner,target).await?;let n=approve::fork_known(ctx,token,target,current,amount)?.len();if n==0{return Ok(None);}return Ok(measured(q,&e.pool.reference,paid)?.map(|gas|(gas,n)));}
        let r=q.allow.read(ctx,token,owner,m.permit,m.router).await?;
        let count=approve::lacking(ctx,&r,(token,m.permit,m.router),amount,now)?.len();
        if count==0{return Ok(None);} return Ok(measured(q,&e.pool.reference,paid)?.map(|gas|(gas,count)));
    }
    if matches!(&e.pool.state,crate::core::types::PoolState::Carbon(s) if s.native_side.and_then(|i|s.tokens.get(i)).copied()==Some(token)){return Ok(None);}
    if super::ekubo_v2_pricing::enabled(&e) && matches!(&e.pool.state,crate::core::types::PoolState::Ekubo(d) if d.native==Some(token)) {return Ok(None);}
    if route.mode==RouteMode::Direct && e.family.variant==super::super::pools::family_variant::Variant::Surge
        && e.family.executor_kind.is_none(){return Ok(None);}
    if quote.side == Side::Buy
        && super::vista_pricing::native_router(&e)
        && ctx
            .text("venue.quote_asset")
            .is_ok_and(|t| super::vista_pricing::cash(ctx, &t, token))
    {
        return Ok(None);
    }
    // Решение 122 (часть X): маршрут через исполнитель ArbExecutor — одно разрешение ERC-20 исполнителю, без Permit2
    // (память — wallet/allow_cache.rs::erc20). Газ — тот же измеренный пробным обменом (верхняя оценка).
    let native = super::super::exec::native::is_native(ctx, &quote.asset);
    if let Some(x) = super::super::exec::executor::takes(ctx, &q.reg, route, native)? {
        let wallet = signer::address(ctx)?;
        if q.allow.erc20(ctx, token, wallet, x).await? >= amount {
            return Ok(None);
        }
        return Ok(measured(q, &e.pool.reference, paid)?.map(|u| (u, 1)));
    }
    // Решение 271 (дополнение): исполнимый граф формы «бандл» без исполнителя (exec/trade.rs → exec/bundle_trade.rs) —
    // разрешения по всем группам бандла, а не только по первому хопу первой доли (quote/approve_bundle.rs).
    if route.mode == RouteMode::Graph
        && route.executable
        && super::graph_exec::graph_form(ctx, route) == super::graph_exec::GraphForm::Bundle
    {
        return super::approve_bundle::details(q, quote, route, (coin_dec, usdt_dec)).await;
    }
    // Решение 271 (ревью): первый хоп — форк (граф, без исполнителя) — нога форка в бандле: одно ERC-20 approve роутеру
    // форка на токен входа (exec/bundle.rs, wallet/approve.rs::fork_missing — тот же allowance(кошелёк, роутер)).
    // Решение 280: первый хоп — V2-форк без роутера (без исполнителя маршрут — сигнал): роутера нет, разрешение пошло
    // бы исполнителю — газ, измеренный пробой (dex.router не читается).
    let permit_market = super::direct_allowance::permit_router(ctx,&e,route.mode,hop.fee_mode)?;
    if permit_market.is_none() && route.mode == RouteMode::Direct
        && let Some(router) = super::direct_allowance::spender(ctx, &e, hop.fee_mode, native)?
    {
        let wallet = signer::address(ctx)?;
        let current = q.allow.erc20(ctx, token, wallet, router).await?;
        let count = approve::fork_known(ctx, token, router, current, amount)?.len();
        if count == 0 {
            return Ok(None);
        }
        return Ok(measured(q, &e.pool.reference, paid)?.map(|units| (units, count)));
    }
    if super::v2_pair_quote::on(&e) {
        return Ok(measured(q, &e.pool.reference, paid)?.map(|u| (u, 1)));
    }
    if route.mode == RouteMode::Graph && e.family.fork {
        let router = ctx.dex_addr("dex.router", e.family.id)?;
        let wallet = signer::address(ctx)?;
        if q.allow.erc20(ctx, token, wallet, router).await? >= amount {
            return Ok(None);
        }
        return Ok(measured(q, &e.pool.reference, paid)?.map(|u| (u, 1)));
    }
    let (ur, permit2) = if let Some(pair)=permit_market {pair} else if route.mode == RouteMode::Smart {
        (
            ctx.addr("smart.universal_router")?,
            ctx.addr("smart.permit2")?,
        )
    } else {
        (
            ctx.dex_addr("dex.universal_router", e.family.id)?,
            ctx.dex_addr("dex.permit2", e.family.id)?,
        )
    };
    let wallet = signer::address(ctx)?;
    let now = block_time(q).await?;
    // Разрешения — из памяти до транзакции кошелька (wallet/allow_cache.rs, решение 61), не с узла на каждый тик.
    let r = q.allow.read(ctx, token, wallet, permit2, ur).await?;
    let approvals = approve::lacking(ctx, &r, (token, permit2, ur), amount, now)?;
    if approvals.is_empty() {
        return Ok(None);
    }
    Ok(measured(q, &e.pool.reference, paid)?.map(|u| (u, approvals.len())))
}

/// Время блока для срока разрешений, секунды; у снимка «без узла» (решение 770) — часы сервера: узел не ждём. Ошибки: узел.
pub(super) async fn block_time(q: &Quoting) -> GatewayResult<u64> {
    if q.allow.is_quiet() {
        return Ok(chrono::Utc::now().timestamp().unsigned_abs());
    }
    q.heads.at(&q.ctx).await.map(|(_, now)| now)
}

/// Газ разрешений, измеренный пробным обменом в пуле (сторона покупки или продажи). Ошибки: CoinNotChecked — не измерен.
/// Зовёт также quote/approve_bundle.rs.
pub(super) fn measured(
    q: &Quoting,
    pool: &crate::core::types::PoolRef,
    side: Side,
) -> GatewayResult<Option<u64>> {
    // Решение 409: факты пула без копии.
    let f = q.checks.pool_arc(pool);
    let g = if side == Side::Buy {
        f.gas_approve_buy
    } else {
        f.gas_approve_sell
    };
    g.map(Some).ok_or_else(|| {
        q.ctx.err(
            ErrorCode::CoinNotChecked,
            "газ разрешений не измерен пробным обменом",
        )
    })
}
