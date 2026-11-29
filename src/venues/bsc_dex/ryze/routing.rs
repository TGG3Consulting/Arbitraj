//! Сравнение Ryze с уже найденным исполнимым маршрутом по общей стоимости; временная книга остаётся только индикативной.
use super::super::{hashflow, parts::Parts, quote::direct, rfq_skip};

/// Имя источника в причинах отказа (rfq_skip).
const LABEL: &str = "Ryze";
use super::{
    deployment::Config,
    market::{Snapshot, Ticket},
};
use crate::{
    core::types::{Asset, DexRoute, Quote, RouteMode, Side},
    gateway::errors::{ErrorCode, GatewayResult},
};
use rust_decimal::Decimal;
use std::time::Duration;

pub(in crate::venues::bsc_dex) fn active(p: &Parts) -> bool {
    p.ctx.chain_id() == Some(super::CHAIN_ID) && p.ctx.flag("ryze.trading").unwrap_or(false)
}
pub(in crate::venues::bsc_dex) async fn consider(
    p: &Parts,
    asset: &Asset,
    side: Side,
    qty: Decimal,
    baseline: GatewayResult<Quote>,
) -> GatewayResult<Quote> {
    // Аудит RFQ п.17: при включённом Ryze каждый откат к котировке пулов — с причиной (событие rfq_skip, одна
    // причина — раз на поколение настроек), а не молча.
    let skip = |why: &str| rfq_skip::note(p, LABEL, why);
    let c = match Config::why(&p.ctx) {
        Ok(c) => c,
        Err(why) => {
            if active(p) {
                skip(&why);
            }
            return baseline;
        }
    };
    let Some(coin) = asset.contract else {
        return baseline;
    };
    if qty <= Decimal::ZERO
        || baseline
            .as_ref()
            .is_err_and(|e| !matches!(e.code, ErrorCode::NoRoute | ErrorCode::StaleData))
        || super::super::exec::native::is_native(&p.ctx, asset)
    {
        return baseline;
    }
    if direct::taxes(&p.quoting(), asset).is_err() {
        // На новой сети налог токена ещё не измерен (check/deal_taxes) — до замера Ryze не участвует.
        skip(&format!(
            "налог токена {} ещё не измерен в этой сети",
            asset.ticker
        ));
        return baseline;
    }
    // Живой бот 29.11.2026 (сборка e8fe375c5, VVV bingx → base_dex): подбор объёма денежного круга на Base — 3282
    // запроса к узлу за одну предпроверку. По коду: при ryze.trading = да точный замер Ryze (Snapshot::read + measure —
    // голова, verify, decimals ×2, nonce, баланс, разрешение, validatePath, physical, HTTP quote) шёл на КАЖДОЙ котировке
    // круга (quote_stage::settlement), не только на финальной. Как у Hanji (planned_credit) и Raindex (голова — только на
    // финале): вне финала — индикативная книга (RelayIndicative; круг принимает её вне финала —
    // quote_stage::settlement_quote_supported), точный замер с билетом — только финальная котировка (исполнение круга
    // берёт маршрут под final_scope: settlement_run.rs, settlement_demand.rs).
    let firm = crate::gateway::quote_stage::is_final();
    let read = async {
        if firm {
            let s = Snapshot::read(p, c.clone()).await?;
            s.measure(p, coin, side, qty, None).await
        } else {
            let cached = p.ryze.indicative(&c, coin, side, qty)?;
            super::budget::router_ready(&p.ctx, &c.router_origin).then_some(cached)
        }
    };
    let Some(ms) = p.ctx.int("ryze.quote_budget_ms").ok().filter(|v| *v > 0) else {
        skip("не задана ryze.quote_budget_ms (> 0)");
        return baseline;
    };
    let Ok(Some((ticket, cash))) = tokio::time::timeout(Duration::from_millis(ms), read).await
    else {
        // Индикативно — нет книги монеты (обычное дело, без причины); на точной цене — снимок или замер не пришли.
        if firm {
            skip("снимок пулов или замер Ryze не получен за ryze.quote_budget_ms");
        }
        return baseline;
    };
    let Some(mut q) = quote(p, asset, &ticket, qty, cash, None) else {
        skip("котировка Ryze не собрана (газ, расчётная монета или тикер газа)");
        return baseline;
    };
    if let Ok(base) = &baseline {
        let (Some(old), Some(new)) = (
            hashflow::routing::total(p, base).await,
            hashflow::routing::total(p, &q).await,
        ) else {
            skip("не посчитан итог котировки для сравнения с пулами");
            return baseline;
        };
        if (side == Side::Buy && new >= old) || (side == Side::Sell && new <= old) {
            return baseline;
        }
    }
    if firm {
        if let Err(reason) = super::budget::available(&p.ctx).await {
            return baseline.map_err(|_| p.ctx.err(ErrorCode::RateLimited, reason));
        }
        let id = p.ryze.store(ticket);
        if let Some(r) = &mut q.route {
            r.mode = crate::core::types::RouteMode::Relay(id);
            r.executable = true;
        }
    }
    Ok(q)
}

use alloy::primitives::B256;
pub fn quote(
    p: &Parts,
    asset: &Asset,
    t: &Ticket,
    qty: Decimal,
    gross: Decimal,
    id: Option<B256>,
) -> Option<Quote> {
    if t.side == Side::Buy
        && crate::gateway::quote_stage::buy_budget(p.ctx.place.id, t.order.tokenIn)
            .is_some_and(|limit| gross > limit)
    {
        return None;
    }
    Some(Quote {
        venue: p.ctx.venue(),
        asset: asset.clone(),
        side: t.side,
        qty,
        fillable_qty: qty,
        avg_price: gross.checked_div(qty)?,
        costs: vec![],
        route: Some(DexRoute {
            mode: id.map_or(RouteMode::RelayIndicative, RouteMode::Relay),
            legs: vec![],
            block: t.block,
            gas_units: 0,
            executable: id.is_some(),
            exec_note: Some("Ryze: плата релея учтена во входной сумме".into()),
        }),
        signal_route: None,
        at: t.at,
        pick: Some("Ryze MultiHopRouter".into()),
    })
}
