//! Одна подписанная котировка Swaap / Renegade: запрос к API, сверка контракта (роль + keccak кода), разрешение
//! кошелька, симуляция платежа на блоке и запись в книгу. Ручная котировка (venue.rs source_quote) — тот же путь.
//! Допуск цены (только Swaap, swaap.tolerance): на цепи выплата может быть хуже симуляции в пределах допуска, поэтому
//! в доказательство идут худшие пределы — продажа: минимум выхода ⌊net·(1 − t)⌋, покупка: дебет ⌈spent·(1 + t)⌉; их и
//! сверяет rfq_api/trade.rs с худшей ценой поручения (гипотеза Г8: смысл tolerance — допуск к expected_price; закрывает
//! запись ручных котировок после ввода ключа).
//! Кто вызывает: rfq_api/routing.rs (автоматически, только финальная котировка), venue.rs (ручная).
//! От чего зависит: rfq_api/{swaap, renegade, roles, proof, book}.rs, pools/dagrow.rs, quote/white_state.rs.
//! Настройки: *.trading, *.roles, *.min_validity_ms, swaap.tolerance.
use super::{Kind, Saved, book, book::Ticket, enabled, fail, renegade, roles, swaap, timely};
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

/// Ответ API: контракт исполнения, calldata, срок (секунды), допуск цены (Renegade — 0).
pub(super) struct Offer {
    pub(super) to: Address,
    pub(super) data: Bytes,
    pub(super) expiry: u64,
    pub(super) tolerance: Decimal,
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

/// Что делает: x·(1 ± t) с округлением в осторожную сторону. Принимает: сумму, допуск, вверх ли.
fn widen(x: U256, t: Decimal, up: bool) -> Option<U256> {
    let one = U256::from(10u64).pow(U256::from(18u64));
    let t = num::to_units(t, 18)?;
    if up {
        let n = x.checked_mul(one.checked_add(t)?)?;
        Some(n.checked_add(one - U256::ONE)? / one)
    } else {
        Some(x.checked_mul(one.checked_sub(t)?)? / one)
    }
}

/// Что делает: котировка → проверенный билет. Принимает: части кошелька сделки (Parts::bound), источник, запрос.
/// Возвращает: билет (ещё не в книге). Ошибки: источник выключен, нет баланса или разрешения, чужой контракт,
/// срок мал, симуляция не подтвердила суммы, худшие пределы вне бюджета.
pub(super) async fn ticket(p: &Parts, k: Kind, a: Ask) -> GatewayResult<Ticket> {
    let ctx = &p.ctx;
    ctx.bound()?;
    let who = wallet::signer::address(ctx)?;
    let label = k.label();
    let chain = ctx.chain_id().ok_or_else(|| fail(ctx, format!("{label}: у площадки нет сети")))?;
    if !enabled(ctx, k) || a.input == a.output || a.qty.is_zero() {
        return Err(fail(ctx, format!("{label}: источник выключен ({}) или запрос неверен", k.key("trading"))));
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
        return Err(fail(ctx, format!("{label}: срок котировки меньше {}", k.key("min_validity_ms"))));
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
    let bad = || fail(ctx, format!("{label}: худший предел допуска вне бюджета"));
    // Продажа: вход точный, худший — выход; покупка: выход точный (не меньше qty), худший — дебет.
    if a.by_target {
        proof.amount = widen(spent, offer.tolerance, true).filter(|v| *v <= debit).ok_or_else(bad)?;
        proof.minimum = a.qty;
    } else {
        proof.amount = spent;
        proof.minimum = widen(net, offer.tolerance, false).filter(|v| !v.is_zero()).ok_or_else(bad)?;
    }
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
