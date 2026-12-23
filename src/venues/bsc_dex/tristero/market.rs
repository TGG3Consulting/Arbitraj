//! Котировка Tristero против обычного маршрута (venue.rs quote → consider), как pancakex/market.rs: только продажа
//! монеты за валюту сети (API даёт только точный вход — docs «Get a spot swap quote»: src_token_quantity), только
//! биржа ↔ DEX (в граф и круги не входит). Цена — гарантированный минимум min_quantity (худшее). Не финальная
//! котировка — RouteMode::Tristero(None) (неисполнимо, только сравнение); финальная — билет в книге и
//! RouteMode::Tristero(Some(digest)).
//! Проверки до билета: роутер ответа есть в tristero.contracts и его код на блоке совпал (keccak), срок ордера ≤
//! tristero.max_lifetime_sec, монета и валюта — пара сделки, сумма — точный вход, баланс и разрешение Permit2 кошелька,
//! nonce Permit2 свободен (nonceBitmap).
//! Кто вызывает: venue.rs. От чего зависит: client.rs, wire.rs, book.rs, recovery.rs (unused), hashflow::routing.
//! Настройки: tristero.trading, tristero.contracts, tristero.quote_budget_ms, tristero.max_lifetime_sec.
use super::{Config, LABEL, book::Ticket, client, enabled, recovery, wire};
use crate::{
    core::types::{Asset, DexRoute, Quote, RouteMode, Side},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        quote_stage,
    },
    venues::bsc_dex::{
        exec, hashflow, num, parts::Parts, pools::{dagrow, solidly_classic_factory}, quote::white_state, rfq_skip,
        wallet::signer,
    },
};
use alloy_primitives::{U256, keccak256};
use rust_decimal::Decimal;
use serde_json::json;

/// Что делает: котировка и билет. Принимает: части, монету, объём. Возвращает: (билет, котировка) или причину отказа.
async fn price(p: &Parts, a: &Asset, qty: Decimal) -> Result<(Ticket, Quote), String> {
    let ctx = &p.ctx;
    let cfg = Config::read(ctx).ok_or("tristero.contracts не задана или не по формату")?;
    let coin = a.contract.ok_or("у монеты нет контракта")?;
    let cash = p.tokens.usdt(ctx).map_err(|e| e.message)?;
    let who = signer::address(ctx).map_err(|e| e.message)?;
    let (cd, sd) = tokio::try_join!(p.tokens.decimals(ctx, coin), p.tokens.decimals(ctx, cash)).map_err(|e| e.message)?;
    let raw = num::to_units(qty, cd).filter(|v| !v.is_zero()).ok_or("объём не в единицах монеты")?;
    let h = white_state::head(ctx, "latest").await.map_err(|e| e.message)?;
    let chain = cfg.chain.to_string();
    let body = json!({"src_chain_id": chain, "src_token_address": coin, "src_token_quantity": raw.to_string(),
        "src_wallet_address": who, "dst_chain_id": chain, "dst_token_address": cash, "dst_wallet_address": who});
    let raw_q = client::post(ctx, "/quotes", &body).await.map_err(|e| e.message)?;
    let q = wire::parse(&raw_q).ok_or("ответ /quotes без нужных полей")?;
    let now: u64 = h.timestamp.to();
    let life = ctx.int("tristero.max_lifetime_sec").map_err(|e| e.message)?;
    if (q.src, q.dst, q.src_quantity) != (coin, cash, raw) || q.min_quantity.is_zero() || q.filler.is_zero() {
        return Err("котировка не на эту пару или сумму".into());
    }
    if q.deadline <= now || q.deadline - now > life {
        return Err(format!("срок ордера вне (0, tristero.max_lifetime_sec = {life} с]"));
    }
    let hash = cfg.router(q.router).ok_or(format!("роутер {} нет в tristero.contracts", q.router))?;
    let at = h.selector();
    solidly_classic_factory::bind(ctx, q.router, hash, None, &at).await.map_err(|e| e.message)?;
    if dagrow::balance(ctx, coin, who, &at).await.map_err(|e| e.message)? < raw
        || dagrow::allowance(ctx, coin, who, cfg.permit2, &at).await.map_err(|e| e.message)? < raw
    {
        return Err("нет баланса или разрешения Permit2 кошелька (approve ставит владелец)".into());
    }
    // nonce Permit2 — из соли и срока ордера (unordered nonce: слово ≥ 1, бит), свободен ли — nonceBitmap на блоке.
    let seed = U256::from_be_bytes(keccak256(json!([who, q.order_id, q.dark_salt.to_string(), q.deadline]).to_string()).0);
    let nonce = (seed >> 16) | (U256::ONE << 200);
    if !recovery::unused(ctx, cfg.permit2, who, nonce, &at).await.map_err(|e| e.message)? {
        return Err("nonce Permit2 уже использован".into());
    }
    let gross = num::to_decimal(q.min_quantity, sd).ok_or("минимум выплаты вне Decimal")?;
    let order = wire::Order { q, owner: who, amount: raw, nonce, chain: cfg.chain, permit2: cfg.permit2 };
    let id = order.digest();
    let t = Ticket { order, qty, decimals: (cd, sd), generation: ctx.settings.generation() };
    let q = Quote {
        venue: ctx.venue(), asset: a.clone(), side: Side::Sell, qty, fillable_qty: qty,
        avg_price: gross.checked_div(qty).ok_or("цена вне Decimal")?, costs: vec![],
        route: Some(DexRoute { mode: RouteMode::Tristero(Some(id)), legs: vec![], block: h.number.to(), gas_units: 0,
            executable: true, exec_note: Some(LABEL.into()) }),
        signal_route: None, at: chrono::Utc::now(), pick: Some(LABEL.into()),
    };
    Ok((t, q))
}

/// Что делает: лучшая из прежней котировки и Tristero. Возвращает: прежний итог или котировку Tristero.
pub(in crate::venues::bsc_dex) async fn consider(p: &Parts, a: &Asset, side: Side, qty: Decimal, base: GatewayResult<Quote>) -> GatewayResult<Quote> {
    if !enabled(&p.ctx) || side != Side::Sell || qty <= Decimal::ZERO
        || base.as_ref().is_err_and(|e| !matches!(e.code, ErrorCode::NoRoute | ErrorCode::StaleData))
        || exec::native::is_native(&p.ctx, a)
    {
        return base;
    }
    if crate::venues::bsc_dex::quote::direct::taxes(&p.quoting(), a).is_err() {
        rfq_skip::note(p, LABEL, &format!("налог токена {} не измерен", a.ticker));
        return base;
    }
    let Ok(ms) = p.ctx.int("tristero.quote_budget_ms") else {
        rfq_skip::note(p, LABEL, "не задана tristero.quote_budget_ms");
        return base;
    };
    let (t, mut q) = match tokio::time::timeout(std::time::Duration::from_millis(ms), price(p, a, qty)).await {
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
    if quote_stage::is_final() {
        p.ext.tristero.put(t);
    } else if let Some(r) = q.route.as_mut() {
        r.mode = RouteMode::Tristero(None);
        r.executable = false;
    }
    Ok(q)
}
