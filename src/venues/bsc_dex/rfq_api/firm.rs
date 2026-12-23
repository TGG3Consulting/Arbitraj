//! Одна подписанная котировка Swaap / Renegade: запрос к API, сверка контракта (роль + keccak кода), разрешение
//! кошелька, симуляция платежа на блоке и запись в книгу. Ручная котировка (venue.rs source_quote) — тот же путь.
//! Swaap: на цепи выплата может быть хуже симуляции до guaranteed_price ответа, поэтому в доказательство идут худшие
//! суммы по ней (rfq_api/worst.rs); их и сверяет rfq_api/trade.rs с худшей ценой поручения. Renegade: цена фиксирована.
//! Кто вызывает: rfq_api/routing.rs (автоматически, только финальная котировка), venue.rs (ручная).
//! От чего зависит: rfq_api/{swaap, renegade, roles, proof, book}.rs, pools/dagrow.rs, quote/white_state.rs.
//! Настройки: *.trading, *.roles, *.min_validity_ms, swaap.tolerance.
use super::{Kind, Saved, book, book::Ticket, enabled, fail, renegade, roles, swaap, timely, worst};
use crate::{
    gateway::{
        errors::GatewayResult,
        source_quote::{Preview, Request},
    },
    venues::bsc_dex::{exec::signed_call::Erc20Call, num, parts::Parts, pools::dagrow, quote::white_state, wallet},
};
use alloy_primitives::{Address, Bytes, U256, keccak256};
use rust_decimal::Decimal;
use serde_json::json;
use std::sync::Arc;

/// Ответ API: контракт исполнения, calldata, срок (секунды), цены и допуск запроса (Swaap; у Renegade цена фиксирована).
pub(super) struct Offer {
    pub(super) to: Address,
    pub(super) data: Bytes,
    pub(super) expiry: u64,
    pub(super) quoted: Option<(worst::Quoted, Decimal)>,
}

/// Запрос: пара, сумма (вход — продажа, выход — покупка), предельный дебет.
#[derive(Clone, Copy)]
pub(super) struct Ask {
    pub(super) input: Address,
    pub(super) output: Address,
    pub(super) qty: U256,
    pub(super) by_target: bool,
    pub(super) maximum: U256,
}

/// Что делает: котировка → проверенный билет. Принимает: части кошелька сделки (Parts::bound), источник, запрос.
/// Возвращает: билет (ещё не в книге). Ошибки: источник выключен, нет баланса или разрешения, чужой контракт,
/// срок мал, симуляция не подтвердила суммы, guaranteed_price не опознана, худшие суммы вне бюджета.
pub(super) async fn ticket(p: &Parts, k: Kind, a: Ask) -> GatewayResult<Ticket> {
    let ctx = &p.ctx;
    ctx.bound()?;
    let who = wallet::signer::address(ctx)?;
    let label = k.label();
    let chain = ctx.chain_id().ok_or_else(|| fail(ctx, format!("{label}: у площадки нет сети")))?;
    if !enabled(ctx, k) || a.input == a.output || a.qty.is_zero() {
        return Err(fail(ctx, format!("{label}: источник выключен ({}) или запрос неверен", k.keys().trading)));
    }
    let generation = ctx.settings.generation();
    let (di, dout) = tokio::try_join!(p.tokens.decimals(ctx, a.input), p.tokens.decimals(ctx, a.output))?;
    let h = white_state::head(ctx, "latest").await?;
    let debit = if a.by_target { a.maximum } else { a.qty };
    let need = if a.by_target { U256::ONE } else { a.qty };
    if dagrow::balance(ctx, a.input, who, &h.selector()).await? < need {
        return Err(fail(ctx, format!("{label}: на кошельке не хватает входа")));
    }
    let offer = match k {
        Kind::Swaap => swaap::offer(ctx, who, chain, (a.input, a.output), a.qty, a.by_target).await?,
        Kind::Renegade => renegade::offer(ctx, (a.input, a.output), a.qty, a.by_target).await?,
    };
    let role = roles::find(ctx, k, offer.to)?;
    role.check(ctx, &h.selector()).await?;
    if dagrow::allowance(ctx, a.input, who, offer.to, &h.selector()).await? < debit {
        return Err(fail(ctx, format!("{label}: нет разрешения кошелька {who} контракту {} (approve ставит владелец)", offer.to)));
    }
    if !timely(ctx, k, offer.expiry) {
        return Err(fail(ctx, format!("{label}: срок котировки меньше {}", k.keys().min_validity_ms)));
    }
    let call = Erc20Call { chain, payer: who, module: offer.to, calldata: keccak256(&offer.data) };
    let mut proof = Saved {
        kind: k, call, router: role, input: a.input, output: a.output, amount: debit,
        minimum: if a.by_target { a.qty } else { U256::ONE }, expiry: offer.expiry,
    };
    let (spent, net, gas) = proof.measure(ctx, h, &offer.data).await?;
    if (!a.by_target && spent != a.qty) || (a.by_target && (net < a.qty || spent > a.maximum)) {
        return Err(fail(ctx, format!("{label}: симуляция дала другие суммы, чем запрошено")));
    }
    // Продажа: вход точный, худший — выход; покупка: выход точный (не меньше qty), худший — дебет.
    let (amount, minimum) = match offer.quoted {
        Some((q, t)) => worst::bounds(q, t, (spent, net), (di, dout), a.by_target)
            .ok_or_else(|| fail(ctx, format!("{label}: expected_price ответа не сходится с симуляцией — guaranteed_price не к чему отнести")))?,
        None => (spent, net),
    };
    if amount > debit || minimum.is_zero() {
        return Err(fail(ctx, format!("{label}: худшие суммы по guaranteed_price вне бюджета")));
    }
    proof.amount = amount;
    proof.minimum = if a.by_target { a.qty } else { minimum };
    Ok(Ticket {
        proof, data: offer.data, spent, received: net, gas, requested_output: a.by_target.then_some(a.qty),
        head: h, generation, di, dout,
    })
}

/// Что делает: ручная котировка (экран кошелька, «Проверить котировку»). Принимает: части, источник, запрос
/// (только firm: кошелёк сделки, минимум; для точного выхода — maximum_raw). Возвращает: итог симуляции.
/// При allow_trade котировка кладётся в книгу (её может взять торговое ядро). Ошибки: см. ticket.
pub(in crate::venues::bsc_dex) async fn preview(p: &Parts, k: Kind, r: Request) -> GatewayResult<Preview> {
    let label = k.label();
    let bad = || fail(&p.ctx, format!("{label}: нужны два разных ERC20, одна точная сумма и кошелёк сделки"));
    let f = r.firm.as_ref().ok_or_else(bad)?;
    let account = p.bound(&f.wallet);
    let who = wallet::signer::address(&account.ctx)?;
    let exact = |s: Option<&str>| num::exact_amount(s, None, 0);
    let by_target = r.buy_amount_raw.is_some();
    let qty = if by_target { exact(r.buy_amount_raw.as_deref()) } else { exact(r.amount_raw.as_deref()) }.ok_or_else(bad)?;
    let maximum = if by_target { exact(f.maximum_raw.as_deref()).ok_or_else(bad)? } else { qty };
    let minimum = exact(Some(f.minimum_raw.as_str())).ok_or_else(bad)?;
    if r.trader != Some(who) || r.input.is_zero() || r.output.is_zero() || r.market.is_some() || f.fee_tenths_bps.is_some() {
        return Err(bad());
    }
    let t = ticket(&account, k, Ask { input: r.input, output: r.output, qty, by_target, maximum }).await?;
    if t.proof.minimum < minimum {
        return Err(fail(&p.ctx, format!("{label}: худший выход {} меньше минимума", t.proof.minimum)));
    }
    let report = Preview {
        source: k.source().into(), input: r.input, output: r.output,
        spent_raw: t.spent.to_string(), received_raw: t.received.to_string(),
        unspent_raw: maximum.saturating_sub(t.spent).to_string(), fee: None,
        block_hash: format!("{:#x}", t.head.hash), block: Some(t.head.number.to()), expires: Some(t.proof.expiry),
        details: json!({"type":"wallet_simulation","contract":t.proof.call.module,"gas":t.gas,
            "worst_debit":t.proof.amount.to_string(),"worst_out":t.proof.minimum.to_string(),"allow_trade":f.allow_trade}),
    };
    if f.allow_trade {
        book(p, k).put(Arc::new(t));
    }
    Ok(report)
}
