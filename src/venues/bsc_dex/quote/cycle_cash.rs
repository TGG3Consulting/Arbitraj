//! Подлинность расчётного ERC20 проверяется один раз на значение профиля dex_dex.cycle_cash по финализированному коду и
//! неизменяемой связи с мостом.
use super::super::node::kept_read;
use super::Quoting;
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    settings::cycle_cash::{self, Profile},
};
use alloy_primitives::Address;
pub(super) fn configured(q: &Quoting) -> GatewayResult<Option<Profile>> {
    cycle_cash::read(&q.ctx.settings, q.ctx.place.id)
        .map_err(|why| q.ctx.err(ErrorCode::NotConfigured, why))
}
pub(super) async fn checked(q: &Quoting, base: Address) -> GatewayResult<Option<Address>> {
    let ctx = &q.ctx;
    let Some(p) = configured(q)?.filter(|p| p.token == base) else {
        return Ok(None);
    };
    // Аудит 28.11.2026 (rest_18, K): проверка привязана к значению профиля dex_dex.cycle_cash (токен, сеть, мост), а не к
    // поколению всех настроек: смена любой другой настройки повторной проверки по узлу не требует. Сама проверка читает
    // код и связи на финализированном блоке (pools/cycle_cash.rs verify) — неизменяемый контракт там уже не меняется.
    let revision = ctx.settings.generation();
    let known = |entry: &Option<(u64, Profile, u8)>| {
        let decimals = entry.as_ref().filter(|(_, profile, _)| *profile == p)?.2;
        q.tokens.remember_decimals(base, decimals);
        Some(p.token)
    };
    let hit = {
        let entry = q.tokens.cycle_cash.lock().await;
        known(&entry)
    };
    if hit.is_some() {
        return Ok(hit);
    }
    // Решение 630: проверку брошенный расчёт не прерывает, её очередь — своя (node/kept_read.rs); замок памяти — у вызывающего.
    let key = (std::sync::Arc::as_ptr(&q.tokens.cycle_cash) as usize, String::new());
    let turn = kept_read::turn("cycle_cash", key).await;
    let mut entry = q.tokens.cycle_cash.lock().await;
    let hit = known(&entry);
    if hit.is_some() {
        return Ok(hit);
    }
    let own = q.clone();
    let read = async move {
        let decimals = super::super::pools::cycle_cash::verify(&own.ctx, p).await?;
        if configured(&own)?.filter(|x| x.token == base) != Some(p) {
            return Err(own.ctx.err(
                ErrorCode::StaleData,
                "Профиль расчётной валюты изменился во время проверки",
            ));
        }
        own.tokens.remember_decimals(base, decimals);
        // Расчёт брошен — замок свободен, итог пишем сами; иначе его пишет вызывающий.
        if let Ok(mut entry) = own.tokens.cycle_cash.try_lock() {
            *entry = Some((revision, p, decimals));
        }
        Ok(decimals)
    };
    let decimals = kept_read::kept(ctx, turn, read).await?;
    *entry = Some((revision, p, decimals));
    Ok(Some(p.token))
}

/// Сколько подтверждённых USDT нужно для восполнения именно потраченного количества ETH.
/// Стоимость по точному выходу учитывает комиссию и ликвидность каждой ноги обмена.
pub(super) fn replacement(
    q: &Quoting,
    physical: Address,
    cash: Address,
    wei: alloy_primitives::U256,
) -> GatewayResult<rust_decimal::Decimal> {
    use super::super::{num, pools::registry::Entry};
    use super::{graph_legs::hop_side, pool_quote, select};
    use alloy_primitives::U256;
    use rust_decimal::Decimal;
    if wei.is_zero() {
        return Ok(Decimal::ZERO);
    }
    let ctx = &q.ctx;
    let decimals = |token| {
        q.tokens.decimals_known(token).ok_or_else(|| {
            ctx.err(
                ErrorCode::StaleData,
                "Точность расчётной валюты ещё не подтверждена",
            )
        })
    };
    let physical_decimals = decimals(physical)?;
    let cash_decimals = decimals(cash)?;
    let wrapped = ctx.addr("dex.native_wrapped")?;
    let ask = |e: &Entry, input: Address, want: U256| -> Option<U256> {
        if !e.valid {
            return None;
        }
        // Решение 584: ворота круга (как quote/cycle.rs).
        let usable = select::usable_via(q, e, hop_side(e, input)?, cash_decimals, super::super::pools::v4_native_gate::Gate::Cycle).ok()?;
        if !usable.hook_pct.is_zero() || !usable.tax_pct.is_zero() {
            return None;
        }
        let fill = pool_quote::swap(ctx, e, input, false, want).ok()?;
        (fill.complete && fill.amount_out >= want && !fill.amount_in.is_zero())
            .then_some(fill.amount_in)
    };
    let direct = q
        .reg
        .pair_arcs(physical, wrapped)
        .iter()
        .filter_map(|e| ask(e, physical, wei))
        .min();
    let via = if cash != physical && cash != wrapped {
        let first = q.reg.pair_arcs(physical, cash);
        q.reg
            .pair_arcs(cash, wrapped)
            .iter()
            .filter_map(|last| {
                let need = ask(last, cash, wei)?;
                first
                    .iter()
                    .filter(|e| !e.shares_liquidity(last))
                    .filter_map(|e| ask(e, physical, need))
                    .min()
            })
            .min()
    } else {
        None
    };
    direct
        .into_iter()
        .chain(via)
        .min()
        .and_then(|n| num::to_decimal(n, physical_decimals))
        .ok_or_else(|| {
            ctx.err(
                ErrorCode::NoRoute,
                "Нет проверенной котировки покупки потраченного ETH за расчётный USDT",
            )
        })
}

/// Начальный ориентир для ранжирования: исполнимая покупка настроенного количества ETH, приведённая к одному ETH.
pub(super) fn native_usdt(
    q: &Quoting,
    physical: Address,
    cash: Address,
) -> GatewayResult<rust_decimal::Decimal> {
    let bad = || {
        q.ctx.err(
            ErrorCode::NotConfigured,
            "Положительный размер пробы газа должен точно выражаться в wei",
        )
    };
    let probe = q.ctx.dec("dex_dex.cash_probe_native")?;
    let decimals = super::super::num::BNB_DECIMALS;
    let wei = super::super::num::to_units(probe, decimals)
        .filter(|n| !n.is_zero() && super::super::num::to_decimal(*n, decimals) == Some(probe))
        .ok_or_else(bad)?;
    replacement(q, physical, cash, wei)?
        .checked_div(probe)
        .ok_or_else(bad)
}
