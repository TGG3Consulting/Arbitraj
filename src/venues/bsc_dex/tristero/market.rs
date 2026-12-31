//! Котировка Tristero против обычного маршрута (venue.rs quote → consider): только продажа монеты за валюту сети (API
//! даёт только точный вход), только биржа ↔ DEX (в граф и круги не входит) и только финальная котировка пути сделки
//! (quote_stage::is_final) — как Swaap и Renegade (В4 критики 23.12.2026): живой экран и поиск объёма API не трогают.
//! Цена — гарантированный роутером минимум min_quantity. Билет — в книгу, маршрут — RouteMode::Tristero(Some(digest)).
//! Шлюз подписи закрыт (accepted.rs) — сети нет, причина событием dex.rfq_skipped и строкой на экране кошелька.
//! Кто вызывает: ext_source/mod.rs consider_orders. От чего зависит: accepted.rs, check.rs, client.rs, wire.rs, book.rs,
//! hashflow::routing (сравнение). Настройки: tristero.trading, tristero.contracts, tristero.quote_budget_ms, условия
//! check.rs.
use super::{Config, LABEL, accepted, book::Ticket, check, client, enabled, wire};
use crate::{
    core::types::{Asset, DexRoute, Quote, RouteMode, Side},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        quote_stage,
    },
    venues::bsc_dex::{exec, hashflow, num, parts::Parts, quote::white_state, rfq_skip, wallet::signer},
};
use alloy_primitives::{U256, keccak256};
use rust_decimal::Decimal;
use serde_json::json;

/// Что делает: котировка и билет. Принимает: части, монету, объём. Ошибки: причина отказа.
async fn price(p: &Parts, a: &Asset, qty: Decimal) -> Result<(Ticket, Quote), String> {
    let ctx = &p.ctx;
    let say = |e: crate::gateway::errors::GatewayError| e.message;
    let cfg = Config::read(ctx).ok_or("tristero.contracts не задана или не по формату")?;
    accepted::open(&accepted::ROWS, cfg.chain)?;
    let coin = a.contract.ok_or("у монеты нет контракта")?;
    let cash = p.tokens.usdt(ctx).map_err(say)?;
    if coin == cash {
        return Err("монета и валюта выплаты — один токен".into());
    }
    let who = signer::address(ctx).map_err(say)?;
    let (cd, sd) = tokio::try_join!(p.tokens.decimals(ctx, coin), p.tokens.decimals(ctx, cash)).map_err(say)?;
    let raw = num::to_units(qty, cd).filter(|v| !v.is_zero()).ok_or("объём не в единицах монеты")?;
    let chain = cfg.chain.to_string();
    let body = json!({"src_chain_id": chain, "src_token_address": coin, "src_token_quantity": raw.to_string(),
        "src_wallet_address": who, "dst_chain_id": chain, "dst_token_address": cash, "dst_wallet_address": who});
    let reply = client::post(ctx, "/quotes/", &body).await.map_err(say)?;
    let q = wire::parse(&reply, cfg.chain, who)?;
    if (q.src, q.dst, q.src_quantity) != (coin, cash, raw) || q.min_quantity.is_zero() || q.filler.is_zero() {
        return Err("котировка не на эту пару или сумму".into());
    }
    // nonce Permit2 — из номера, соли и срока ордера (unordered nonce: слово ≥ 2^192, как у SDK — далеко от чужих).
    let seed = U256::from_be_bytes(keccak256(json!([who, q.order_id, q.dark_salt.to_string(), q.deadline]).to_string()).0);
    let nonce = (seed >> 16) | (U256::ONE << 200);
    let gross = num::to_decimal(q.min_quantity, sd).ok_or("минимум выплаты вне Decimal")?;
    let order = wire::Order { q, owner: who, amount: raw, nonce, chain: cfg.chain, permit2: cfg.permit2 };
    let h = white_state::head(ctx, "latest").await.map_err(say)?;
    check::eligible(ctx, &order, h).await?;
    let mode = RouteMode::Tristero(Some(order.digest()));
    let t = Ticket { order, qty, decimals: (cd, sd), generation: ctx.settings.generation() };
    let q = Quote {
        venue: ctx.venue(), asset: a.clone(), side: Side::Sell, qty, fillable_qty: qty,
        avg_price: gross.checked_div(qty).ok_or("цена вне Decimal")?, costs: vec![],
        route: Some(DexRoute { mode, legs: vec![], block: h.number.to(), gas_units: 0, executable: true, exec_note: Some(LABEL.into()) }),
        signal_route: None, at: chrono::Utc::now(), pick: Some(LABEL.into()),
        cash: crate::core::types::Cash::Base,
        raw: None,
    };
    Ok((t, q))
}

/// Что делает: лучшая из прежней котировки и Tristero. Возвращает: прежний итог или котировку Tristero.
pub(in crate::venues::bsc_dex) async fn consider(p: &Parts, a: &Asset, side: Side, qty: Decimal, base: GatewayResult<Quote>) -> GatewayResult<Quote> {
    if !enabled(&p.ctx) || !quote_stage::is_final() || side != Side::Sell || qty <= Decimal::ZERO
        || base.as_ref().is_err_and(|e| !matches!(e.code, ErrorCode::NoRoute | ErrorCode::StaleData))
        || exec::native::is_native(&p.ctx, a)
    {
        return base;
    }
    if let Err(why) = check::untaxed(p.quoting().checks.coin_of(a).map(|c| c.taxes).as_ref()) {
        rfq_skip::note(p, LABEL, &format!("{}: {why}", a.ticker));
        return base;
    }
    let Ok(ms) = p.ctx.int("tristero.quote_budget_ms") else {
        rfq_skip::note(p, LABEL, "не задана tristero.quote_budget_ms");
        return base;
    };
    let (t, q) = match tokio::time::timeout(std::time::Duration::from_millis(ms), price(p, a, qty)).await {
        Ok(Ok(v)) => v,
        Ok(Err(why)) => {
            rfq_skip::note(p, LABEL, &why);
            return base;
        }
        Err(_) => return base,
    };
    if let Ok(old) = &base {
        let (Some(before), Some(after)) = (hashflow::routing::total(p, old).await, hashflow::routing::total(p, &q).await) else {
            return base;
        };
        if after <= before {
            return base;
        }
    }
    p.ext.tristero.put(t);
    Ok(q)
}
