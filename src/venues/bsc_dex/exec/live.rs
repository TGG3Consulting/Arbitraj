//! Файл: venues/bsc_dex/exec/live.rs
//! Что делает: путь доли маршрута из котировки, пересчитанный по живому состоянию его пулов прямо перед сделкой:
//! один пул (тот же расчёт, что у котировки, quote/direct.rs) или пара пулов через промежуточную монету
//! (quote/via.rs, решение 52). Допуск пула — по свежим итогам проверок (quote/select.rs); влияние крючка B/C — на сумме
//! сделки по факту пробы (решение 32; «335 (лесенка влияния)» — exec/hook_trade.rs: оценка → проба всех долей одним
//! пакетом → расчёт по лесенке сделки). Пара: промежуточная монета включена и без налогов,
//! у монеты с налогом — только V2 на каждом шаге (решение 39), прямой режим — оба пула одного Universal Router.
//! Доля графа из трёх и более пулов (решение 122 R2) — exec/live_hops.rs.
//! Решение 750: у пары пулов сторона каждого (допуск, газ, крючок, налог) — по токену его шага (quote/graph_legs.rs chain), а не по
//! стороне сделки: монета сделки бывает встречным токеном записи (обе монеты — в подписке и среди промежуточных).
//! Кто вызывает: exec/trade_direct_prep.rs (path), exec/hook_trade.rs (share).
//! От чего зависит: exec/hook_trade.rs, exec/live_hops.rs, quote/direct.rs, quote/via.rs, quote/path.rs, quote/select.rs,
//! quote/graph_legs.rs (chain), quote/pool_role.rs, quote/direct_route.rs (один роутер), pools/registry.rs, pools/mids.rs, tokens.rs, exec/quoter_refetch.rs (решение 382:
//! перечитанные после расхождения с квотером пулы доли — Quoting.pinned — вместо памяти).
//! Настройки: через вызываемые — см. их шапки.

use rust_decimal::Decimal;

use crate::core::types::{RouteHop, Side};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::check::quoter_amount;
use super::super::pools::mids::Mid;
use super::super::pools::registry::Entry;
use super::super::quote::direct::{self, Candidate};
use super::super::quote::path::Path;
use super::super::quote::pool_role::Role;
use super::super::quote::via::Via;
use super::super::quote::{direct_route, graph_legs, pool_tax, select};
use super::hook_trade::{self, TradeHooks};

/// Живой путь одной доли с пробой крючков на её сумме (exec/hook_trade.rs paths). Принимает: расчёт путей, пулы доли из
/// котировки, количество монет доли, прямой ли режим (пара — одного Universal Router). Возвращает: путь и факты пробы
/// (ревью Н7: выход квотера на сумме сделки — сверке прямого режима). Ошибки: NoRoute (пул пропал, не допущен, пара не
/// годится, проба на сумме сделки не прошла), CoinNotChecked, QuoteMismatch, BadResponse, узел.
pub async fn path(
    v: &Via<'_>,
    hops: &[RouteHop],
    qty: Decimal,
    direct_mode: bool,
) -> GatewayResult<(Path, TradeHooks)> {
    let (mut p, th) = hook_trade::paths(v, &[(hops, qty)], direct_mode).await?;
    let one = p
        .pop()
        .ok_or_else(|| v.q.ctx.err(ErrorCode::NoRoute, "доля без пути"))?;
    Ok((one, th))
}

/// Путь доли по текущим проверкам и фактам пробы этой сделки (без узла, кроме decimals). Решение 122 R2: доля графа из
/// трёх и более пулов — exec/live_hops.rs. Принимает: как path, и факты пробы. Ошибки: как path, кроме пробы.
pub async fn share(
    v: &Via<'_>,
    hops: &[RouteHop],
    qty: Decimal,
    direct_mode: bool,
    th: &TradeHooks,
) -> GatewayResult<Path> {
    let (q, ctx) = (v.q, &v.q.ctx);
    if hops.len() > 2 {
        return super::live_hops::path(v, hops, qty, th).await;
    }
    let found = hops
        .iter()
        .map(|h| {
            // Решение 382: перечитанная после расхождения с квотером запись (Quoting.pinned), иначе из памяти.
            let mut e=super::quoter_refetch::entry(q,&h.pool)
                .ok_or_else(||ctx.err(ErrorCode::NoRoute,"Пул маршрута больше не в реестре"))?;
            if let Some(crate::core::types::RouterFeeMode::EulerModuleV5{module,executor})=h.fee_mode {
                if direct_mode || !e.family.variant.euler() || e.family.executor_kind!=Some(super::super::pools::exec_kind::ExecKind::Balancer)
                    || ctx.dex_addr("dex.router",e.family.id)?!=module || super::executor::address(ctx)?!=Some(executor){
                    return Err(ctx.err(ErrorCode::NoRoute,"EulerSwap: выбранный модуль или исполнитель изменился"));
                }
                e.key=None;
            }
            Ok(e)
        })
        .collect::<GatewayResult<Vec<Entry>>>()?;
    // Решение 770: пул «монета — R» лежит в реестре стороной R (обе — промежуточные) — токены шага берутся цепочкой, как у длинных путей. То же у обмена
    // выручки кругов: пул, записанный валютой обмена, иначе продал бы её, а не базу.
    if let [e] = found.as_slice() && q.any_side() && v.side == Side::Sell && e.coin != v.coin {
        return super::live_hops::path(v, hops, qty, th).await;
    }
    // Родной MarSwap при положительной оплате ETH считает эту ногу без процента.
    // Для проверки кода и пары в плане остаётся исходная ставка LP по тому же реестру.
    if let ([h],[e])=(hops,found.as_slice())
        && let Some(crate::core::types::RouterFeeMode::NativeFlat{target,wei})=h.fee_mode {
        if !direct_mode || wei.is_zero() || !super::mars_plan::applicable(ctx,e) || ctx.dex_addr("dex.router",e.family.id)?!=target {
            return Err(ctx.err(ErrorCode::NoRoute,"MarSwap: недействительные параметры фиксированной оплаты"));
        }
        let mut paid=e.clone();paid.pool.fee_pips=Some(0);
        let mut p=eval(v,&[paid],qty,true,th).await?;
        let [hop]=p.hops.as_mut_slice() else{return Err(ctx.err(ErrorCode::NoRoute,"MarSwap: ожидался прямой путь"))};
        hop.entry=e.clone();return Ok(p);
    }
    if let [e]=found.as_slice() && let Some(order)=super::yield_basis_requote::selected(hops){
        return Box::pin(super::yield_basis_requote::path(v,e,qty,direct_mode,order,None)).await;
    }
    let mut p=eval(v, &found, qty, direct_mode, th).await?;
    if let [e]=found.as_slice() && super::carbon_direct::enabled(e){
        Box::pin(super::carbon_direct::adjust(ctx,&mut p,hops,v.side==crate::core::types::Side::Buy)).await?;
    }
    Ok(p)
}

/// Путь доли по текущим проверкам пулов (допуск, лесенка влияния крючка с фактами сделки — TradeHooks::apply).
/// Принимает: расчёт путей, пулы доли (записи из памяти), количество монет, прямой ли режим, факты пробы. Ошибки: как
/// share.
async fn eval(
    v: &Via<'_>,
    found: &[Entry],
    qty: Decimal,
    direct_mode: bool,
    th: &TradeHooks,
) -> GatewayResult<Path> {
    let (q, ctx) = (v.q, &v.q.ctx);
    let sides = sides(v, found)?;
    let mut entries = Vec::with_capacity(found.len());
    for (mut e, side) in found.iter().cloned().zip(sides) {
        if super::super::pools::sectorone::enabled(&e) {
            let tag=super::quoter_refetch::block(q).map(|b|format!("{b:#x}")).unwrap_or_else(||"latest".into());
            let head=super::super::quote::white_state::head(ctx,&tag).await?;
            Box::pin(super::super::pools::sectorone::check(ctx,&e,&head.selector(),direct_mode)).await?;
        }
        if e.family.variant.defiplaza(){
            let tag=super::quoter_refetch::block(q).map(|b|format!("{b:#x}")).unwrap_or_else(||"latest".into());
            let at=super::super::pools::nami::block(ctx,&tag).await?;
            let fresh=Box::pin(super::super::pools::defiplaza::state(ctx,e.family,e.pool.reference.address(),(e.pool.token0,e.pool.token1),&at)).await?;
            e.pool.state=crate::core::types::PoolState::DefiPlaza(Box::new(fresh));
        }
        if e.family.variant == super::super::pools::family_variant::Variant::Memebox {
            let at=super::quoter_refetch::block(q).map(|b|format!("{b:#x}")).unwrap_or_else(||"latest".into());
            let head=super::super::quote::white_state::head(ctx,&at).await?;
            Box::pin(super::super::pools::memebox::refresh(ctx,&mut e,head)).await?;
        }
        if let Some((wallet, rebate, adapter)) = super::oasis_direct::chosen(&e) {
            let at = super::quoter_refetch::block(q)
                .map(|b| format!("{b:#x}"))
                .unwrap_or_else(|| "latest".into());
            let head = super::super::quote::white_state::head(ctx, &at).await?;
            let m = Box::pin(super::super::quote::oasis_pricing::state(
                ctx, &e, wallet, head, adapter,
            ))
            .await?;
            if (adapter || rebate)
                && super::super::quote::oasis_pricing::use_rebate(&m, adapter) != rebate
            {
                return Err(ctx.err(
                    ErrorCode::StaleData,
                    "OasisSwap: изменилась ставка кошелька",
                ));
            }
            super::super::quote::oasis_pricing::apply(&mut e, &m, head, rebate);
        }
        if direct_mode
            && found.len() == 1
            && super::white_direct::selected()
            && e.family.variant == super::super::pools::family_variant::Variant::WhiteSwap
        {
            let at = super::quoter_refetch::block(q)
                .map(|b| format!("{b:#x}"))
                .unwrap_or_else(|| "latest".into());
            Box::pin(super::super::quote::white_state::refresh(ctx, &mut e, &at)).await?;
        }
        if direct_mode
            && found.len() == 1
            && e.family.variant == super::super::pools::family_variant::Variant::DeltaSwap
        {
            let at = super::quoter_refetch::block(q)
                .map(|b| format!("{b:#x}"))
                .unwrap_or_else(|| "latest".into());
            let head = super::super::quote::white_state::head(ctx, &at).await?;
            Box::pin(super::super::pools::deltaswap::refresh(ctx, &mut e, head)).await?;
        }
        if found.len() == 1
            && super::frax_direct::selected()
            && super::super::quote::frax_pricing::is_frax(&e)
        {
            let at = super::quoter_refetch::block(q)
                .map(|b| format!("{b:#x}"))
                .unwrap_or_else(|| "latest".into());
            let h = super::super::quote::white_state::head(ctx, &at).await?;
            Box::pin(super::super::quote::frax_pricing::refresh(ctx, &mut e, h)).await?;
        }
        // Решение 584: пул выбранного маршрута — ворота исполнителя (S ∧ (G_rec ∨ G_v7)); форма выбрана при котировке,
        // сборка (exec/chain_native.rs, exec/executor/entry.rs) проверяет точно.
        // Решение 750: один пул — сторона сделки, как раньше; у пары — роль пула в пути.
        let role = if found.len() == 1 { Role::Whole } else { Role::of(&e, v.coin, v.side) };
        let mut u = select::usable_via_role(q, &e, side, v.usdt_dec, super::super::pools::v4_native_gate::Gate::Exec, role)
            .map_err(|why| ctx.err(ErrorCode::NoRoute, format!("{}: {why}", e.family.title)))?;
        th.apply(&e.pool.reference, side, quoter_amount::hooked(&e), &mut u);
        entries.push((e, u));
    }
    match entries.as_slice() {
        [(e, u)] => {
            // Решение «335 (лесенка влияния)»: допуск с влиянием крючка, применённым на входе этого расчёта.
            let (swapped, coins, usdt, u) =
                direct::calc_u(ctx, e, u, v.side, qty, (v.coin_dec, v.usdt_dec))?;
            let c = Candidate {
                entry: e.clone(),
                usable: u,
                swapped,
                coins,
                usdt,
            };
            Path::one(ctx, c, v.side, (v.coin_dec, v.usdt_dec))
        }
        [a, b] => {
            // Покупка: a — «промежуточная — USDT», b — «монета — промежуточная»; продажа — наоборот.
            let (p1, p2) = if v.side == Side::Buy { (a, b) } else { (b, a) };
            let m = mid(v, &p1.0, &p2.0)?;
            v.mid_ok(&m).map_err(|w| ctx.err(ErrorCode::NoRoute, w))?;
            // Решение 39 по налогу пула (решение 146): пул с налогом стороны > 0 — только V2.
            for (e, u) in [p1, p2] {
                pool_tax::v2_only(e, u)
                    .map_err(|w| ctx.err(ErrorCode::NoRoute, format!("{}: {w}", e.family.title)))?;
            }
            if direct_mode {
                direct_route::one_router(ctx, &a.0, &b.0)
                    .map_err(|w| ctx.err(ErrorCode::NoRoute, w))?;
            }
            let dec = q.tokens.decimals(ctx, m.address).await?;
            v.calc(&m, dec, p1, p2, qty)
        }
        _ => Err(ctx.err(
            ErrorCode::NoRoute,
            "доля — один пул или два через промежуточную монету",
        )),
    }
}

/// Стороны пулов доли в порядке исполнения (решение 750): один пул — сторона сделки, пара — по токенам шагов от входа сделки к её
/// выходу. Ошибки: NoRoute — цепочка рвётся или ведёт не в тот токен.
fn sides(v: &Via<'_>, found: &[Entry]) -> GatewayResult<Vec<Side>> {
    if found.len() != 2 {
        return Ok(vec![v.side; found.len()]);
    }
    let (start, end) = match v.side {
        Side::Buy => (v.usdt, v.coin),
        Side::Sell => (v.coin, v.usdt),
    };
    graph_legs::chain(found, start)
        .filter(|c| c.last().is_some_and(|x| x.1 == end))
        .map(|c| c.into_iter().map(|x| x.2).collect())
        .ok_or_else(|| not_a_path(v))
}

/// Пулы пары не ведут от входа сделки к выходу. Ошибок нет.
fn not_a_path(v: &Via<'_>) -> GatewayError {
    v.q.ctx.err(ErrorCode::NoRoute, "пулы доли не образуют путь через промежуточную монету")
}

/// Промежуточная монета пары: P1 — «m — USDT», P2 — «монета — m» в любом виде записи (решение 750), m включена сейчас. Решение 770: при продаже за валюту R
/// пул «R — расчётная монета» записан стороной R (coin = R) — тогда m на его другой стороне. Ошибки: NoRoute.
fn mid(v: &Via<'_>, p1: &Entry, p2: &Entry) -> GatewayResult<Mid> {
    let ctx = &v.q.ctx;
    let turned = v.q.any_side() && p1.coin == v.usdt;
    let (m, cash) = if turned { (p1.usdt, p1.coin) } else { (p1.coin, p1.usdt) };
    if cash != v.usdt || ![(v.coin, m), (m, v.coin)].contains(&(p2.coin, p2.usdt)) {
        return Err(not_a_path(v));
    }
    v.q.mids
        .active(ctx)
        .into_iter()
        .find(|x| x.address == m)
        .ok_or_else(|| {
            ctx.err(
                ErrorCode::NoRoute,
                format!("промежуточная монета {m} сейчас не включена"),
            )
        })
}
