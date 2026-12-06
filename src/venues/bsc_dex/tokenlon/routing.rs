//! Штатный выбор Tokenlon. Чистая стоимость сравнивается с полным имеющимся маршрутом на том же количестве.
use super::{client, profile, receipt::Proof, sim, wire};
use crate::{
    core::types::{Asset, Cost, CostKind, DexRoute, Quote, RouteMode, Side},
    gateway::quote_stage,
    venues::bsc_dex::{exec, gas_ticker, num, parts::Parts, quote::direct, send, wallet},
};
use alloy::signers::{SignerSync, local::PrivateKeySigner};
use alloy_primitives::{Address, Bytes, U256};
use chrono::Utc;
use rust_decimal::Decimal;

pub(in crate::venues::bsc_dex) struct Ticket {
    pub(super) proof: Proof,
    pub(super) data: Bytes,
    pub(super) qty: Decimal,
    pub(super) side: Side,
    pub(super) decs: (u8, u8),
    pub(super) revision: u64,
}

fn market(p: &Parts, asset: &Asset) -> Option<(Address, Address)> {
    let base = asset.contract?;
    let weth = p.ctx.addr("dex.native_wrapped").ok()?;
    let quote = p.tokens.usdt(&p.ctx).ok()?;
    (base != quote && (base == weth) == exec::native::is_native(&p.ctx, asset))
        .then_some((base, quote))
}
pub(in crate::venues::bsc_dex) fn available(p: &Parts, asset: &Asset, side: Side) -> bool {
    super::enabled(&p.ctx)
        && market(p, asset).is_some_and(|(b, q)| !p.tokenlon.rates(p, b, q, side).is_empty())
}
pub(in crate::venues::bsc_dex) fn breaks(
    p: &Parts,
    asset: &Asset,
    side: Side,
    max: Decimal,
) -> Vec<Decimal> {
    if !super::enabled(&p.ctx) {
        return vec![];
    }
    let Some((b, q)) = market(p, asset) else {
        return vec![];
    };
    let Some(dec) = p.tokens.decimals_known(b) else {
        return vec![];
    };
    let mut sizes = std::collections::BTreeSet::new();
    for (size, rate) in p.tokenlon.rates(p, b, q, side) {
        let low = rate.min.round_dp_with_strategy(
            u32::from(dec),
            rust_decimal::RoundingStrategy::ToPositiveInfinity,
        );
        let high = max
            .min(rate.max)
            .round_dp_with_strategy(u32::from(dec), rust_decimal::RoundingStrategy::ToZero);
        sizes.extend(
            [size, low, high]
                .into_iter()
                .filter(|v| *v > Decimal::ZERO && *v >= low && *v <= high),
        );
    }
    sizes.into_iter().collect()
}

fn prepare(
    c: &super::super::ctx::Ctx,
    raw: &serde_json::Value,
    key: &PrivateKeySigner,
    i: Address,
    o: Address,
) -> Option<wire::Prepared> {
    let mut salt = [0u8; 32];
    getrandom::fill(&mut salt).ok()?;
    let roles = super::roles::FrozenRoles::read(c)?;
    let terms = wire::Terms {
        roles,
        payer: key.address(),
        recipient: key.address(),
        input: i,
        output: o,
        spent: super::quantity(&raw["takerAssetAmount"])?,
        minimum: U256::from(1),
    };
    let now = u64::try_from(Utc::now().timestamp()).ok()?;
    wire::prepare(raw, &terms, U256::from_be_bytes(salt), now)
}

#[path = "competition.rs"]
mod competition;
pub(in crate::venues::bsc_dex) use competition::compete;

type Offer = (Quote, Option<Ticket>);

/// Пустая причина — Tokenlon эту пару и сторону не котирует (нет рынка или ставок): не отказ, заметка не пишется.
pub(super) const SILENT: &str = "";

/// Что делает: индикативная (firm = false) или подписанная (firm = true) котировка Tokenlon.
/// Принимает: части площадки, монету, сторону, объём, стадию. Возвращает: котировку и билет (у подписанной).
/// Ошибки: Err(причина) — аудит 28.11.2026, п. 6: причина идёт в заметку котировки (competition.rs choose);
/// Err(SILENT) — пару Tokenlon не котирует.
async fn candidate(
    p: &Parts,
    asset: &Asset,
    side: Side,
    qty: Decimal,
    firm: bool,
) -> Result<Offer, String> {
    let c = &p.ctx;
    let e =
        |what: &str, err: crate::gateway::errors::GatewayError| format!("{what}: {}", err.message);
    let mode = send::gas_mode::read(c).map_err(|x| e("модель газа dex.gas_mode", x))?;
    if mode != send::gas_mode::GasMode::Ethereum {
        return Err(format!(
            "модель газа {} — Tokenlon только для ethereum_eip1559",
            mode.as_str()
        ));
    }
    let rev = c.settings.generation();
    let (base, quote) = market(p, asset).ok_or(SILENT)?;
    let depth = p.tokenlon.rates(p, base, quote, side);
    if depth.is_empty() {
        return Err(SILENT.into());
    }
    let buy = side == Side::Buy;
    direct::taxes(&p.quoting(), asset).map_err(|x| e("налоги монеты", x))?;
    let head = p.heads.fresh(c).map_err(|x| e("голова узла", x))?;
    p.lag.check(c).map_err(|x| e("узел отстаёт", x))?;
    let cap = c
        .dec("tokenlon.gas_budget_native")
        .map_err(|x| e("бюджет газа", x))?;
    if cap <= Decimal::ZERO {
        return Err("tokenlon.gas_budget_native не больше 0".into());
    }
    let ready = send::select(c, &p.stats).map_err(|x| e("каналы отправки", x))?;
    if ready.is_empty() {
        return Err("нет готового канала отправки".into());
    }
    if send::tip(&ready).is_some() {
        return Err("выбран канал с чаевыми — Tokenlon отправляется без чаевых".into());
    }
    let ticker = gas_ticker::read(c).map_err(|x| e("тикер газа", x))?;
    let (i, o) = if buy { (quote, base) } else { (base, quote) };
    let estimate = if firm {
        Decimal::ZERO
    } else {
        super::gas::indicative(p, head.number, i, o).ok_or("газ пары не оценён")?
    };
    // Лестница SDK хранит только измеренные размеры; окончательный запрос допускает и новый размер.
    let observed = depth
        .iter()
        .find_map(|(n, rate)| (*n == qty).then_some(rate.price));
    if observed.is_none() {
        if !depth
            .iter()
            .any(|(_, rate)| rate.min <= qty && qty <= rate.max)
        {
            return Err("объём вне пределов ставок".into());
        }
        if !firm {
            p.tokenlon.request_size(p, base, quote, side, qty);
            return Err("размер запрошен у SDK, ставки на него ещё нет".into());
        }
    }
    let mut q = Quote {
        venue: c.venue(),
        asset: asset.clone(),
        side,
        qty,
        fillable_qty: qty,
        avg_price: observed
            .and_then(|r| {
                if buy {
                    Decimal::ONE.checked_div(r)
                } else {
                    Some(r)
                }
            })
            .unwrap_or(Decimal::ZERO),
        costs: vec![Cost::new(CostKind::Gas, estimate, ticker.clone(), false)],
        signal_route: None,
        at: Utc::now(),
        pick: Some(super::LABEL.into()),
        route: Some(DexRoute {
            mode: RouteMode::RfqIndicative,
            legs: vec![],
            block: head.number,
            gas_units: 0,
            executable: false,
            exec_note: Some(super::LABEL.into()),
        }),
    };
    if !firm {
        return Ok((q, None));
    }
    c.bound().map_err(|x| e("счёт", x))?;
    let key = wallet::signer::signer(c).map_err(|x| e("ключ кошелька", x))?;
    let m = profile::markets(c)
        .ok_or("рынки Tokenlon не заданы")?
        .into_iter()
        .find(|m| m.base_token == base && m.quote_token == quote)
        .ok_or("пары нет в рынках Tokenlon")?;
    let (db, dc) = tokio::try_join!(p.tokens.decimals(c, base), p.tokens.decimals(c, quote))
        .map_err(|x| e("decimals", x))?;
    let target = direct::ceil_units(qty, db).ok_or("объём не в единицах токена")?;
    if num::to_decimal(target, db) != Some(qty) {
        return Err("объём не в единицах токена".into());
    }
    let mut req = client::Query {
        base: m.base,
        quote: m.quote,
        side,
        amount: qty,
        base_dec: db,
        input: i,
        output: o,
    };
    let issued = client::firm(c, &key, &req)
        .await
        .map_err(|x| e("подписанная ставка", x))?;
    let mut prepared = prepare(c, &issued.raw_order, &key, i, o).ok_or("ставка не разобрана")?;
    if buy && prepared.proof.net < target {
        let next = gross_for_net(target, prepared.proof.fee)
            .ok_or("комиссия ставки не позволяет добрать объём")?;
        req.amount = num::to_decimal(next, db).ok_or("объём с комиссией не в числах")?;
        if num::to_units(req.amount, db) != Some(next) {
            return Err("объём с комиссией не в единицах токена".into());
        }
        if !depth
            .iter()
            .any(|(_, r)| r.min <= req.amount && req.amount <= r.max)
        {
            return Err("объём с комиссией вне пределов ставок".into());
        }
        let fresh = client::firm(c, &key, &req)
            .await
            .map_err(|x| e("подписанная ставка", x))?;
        prepared = prepare(c, &fresh.raw_order, &key, i, o).ok_or("ставка не разобрана")?;
    }
    let proof = &prepared.proof;
    if (buy && proof.net < target) || (!buy && proof.terms.spent != target) {
        return Err("ставка не на запрошенный объём".into());
    }
    if !super::timely(c, proof.expiry) {
        return Err("срок ставки истекает".into());
    }
    if buy
        && !fits_principal(
            proof.terms.spent,
            dc,
            quote_stage::buy_budget(c.place.id, quote),
        )
    {
        return Err("ставка больше бюджета покупки".into());
    }
    let sig = key
        .sign_hash_sync(&prepared.sign_digest)
        .map_err(|_| "подпись ставки не удалась")?;
    let data = prepared.calldata(&sig).ok_or("calldata не собрана")?;
    let proof = prepared.proof;
    let (block, gas) = sim::run(c, &proof, &data)
        .await
        .map_err(|x| e("симуляция", x))?;
    let margin = c
        .dec("send.gas_limit_margin_pct")
        .map_err(|x| e("запас газа", x))?;
    let gas_limit = send::tx::with_margin(c, alloy_primitives::U64::from(gas), margin)
        .map_err(|x| e("лимит газа", x))?;
    let price = exec::tx_fee::price(&p.env(), &ready, None)
        .await
        .map_err(|x| e("цена газа", x))?;
    let max_fee = exec::gas_fund::need_wei(U256::ZERO, price.cap(), gas_limit, None);
    // Монета газа Ethereum — 18 знаков (num::BNB_DECIMALS — знаки нативной монеты EVM; в профиле сети знаков нет).
    let cap_wei = num::to_units(cap, num::BNB_DECIMALS).ok_or("бюджет газа не в wei")?;
    if max_fee > cap_wei {
        return Err(format!(
            "предел газа {max_fee} wei выше tokenlon.gas_budget_native"
        ));
    }
    let native_value = sim::value(&proof);
    let need = exec::gas_fund::need_wei(native_value, price.cap(), gas_limit, None);
    let need = exec::gas_fund::add_native_reserve(c, native_value, need)
        .map_err(|x| e("резерв газа", x))?;
    exec::gas_fund::ensure(c, key.address(), need)
        .await
        .map_err(|x| e("монета газа кошелька", x))?;
    // Ethereum L1: тот же снимок type-2, что в резерве. Calldata не покидает локальную симуляцию.
    let send::tx_price::TxPrice::Eip1559(fees, base_fee) = price else {
        return Err("цена газа не type-2".into());
    };
    let effective = base_fee
        .checked_add(U256::from(fees.tip))
        .ok_or("цена газа переполнена")?
        .min(U256::from(fees.max_fee));
    let cost = effective
        .checked_mul(U256::from(gas))
        .and_then(|w| num::to_decimal(w, num::BNB_DECIMALS))
        .ok_or("газ не в числах")?;
    if cost > cap {
        return Err(format!(
            "газ {} выше tokenlon.gas_budget_native {}",
            cost.normalize(),
            cap.normalize()
        ));
    }
    let cash = if buy {
        num::to_decimal(proof.terms.spent, dc)
    } else {
        num::to_decimal(proof.net, dc)
    }
    .ok_or("сумма ставки не в числах")?;
    q.avg_price = cash.checked_div(qty).ok_or("нулевой объём")?;
    q.costs = vec![Cost::new(CostKind::Gas, cost, ticker, false)];
    q.route = Some(DexRoute {
        mode: RouteMode::Rfq(proof.tx_hash),
        legs: vec![],
        block,
        gas_units: gas,
        executable: true,
        exec_note: Some(super::LABEL.into()),
    });
    if rev != c.settings.generation() {
        return Err("настройки сменились во время проверки".into());
    }
    if !super::timely(c, proof.expiry) {
        return Err("срок ставки истекает".into());
    }
    q.at = Utc::now();
    Ok((
        q,
        Some(Ticket {
            proof,
            data,
            qty,
            side,
            decs: (db, dc),
            revision: rev,
        }),
    ))
}

fn fits_principal(spent: U256, decimals: u8, principal: Option<Decimal>) -> bool {
    principal.is_none_or(|cap| num::to_units(cap, decimals).is_some_and(|limit| spent <= limit))
}

fn gross_for_net(net: U256, fee: u16) -> Option<U256> {
    if fee >= 10000 || net.is_zero() {
        return None;
    }
    Some(
        net.checked_mul(U256::from(10000))?
            .div_ceil(U256::from(10000 - fee)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn buy_gross_covers_requested_net_by_exactly_one_minimal_unit() {
        for (target, fee) in [
            (40_000_000_000_000_000u64, 30u16),
            (1_000_000_000, 4),
            (101, 30),
            (1, 9999),
            (100, 0),
        ] {
            let want = U256::from(target);
            let gross = gross_for_net(want, fee).unwrap();
            let paid = |v: U256| v * U256::from(10000 - fee) / U256::from(10000);
            assert!(paid(gross) >= want);
            assert!(paid(gross - U256::from(1)) < want);
        }
        assert_eq!(gross_for_net(U256::ZERO, 10), None);
        assert_eq!(gross_for_net(U256::from(100), 10000), None);
        assert_eq!(gross_for_net(U256::MAX, 30), None);
    }
}
