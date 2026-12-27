//! Файл: venues/bsc_dex/quote/cycle_rates.rs
//! Что делает: курсы цикла DEX ↔ DEX — база и натив в расчётной монете (вынесено из quote/cycle_cost.rs, решение 638-1: файл
//! больше 200 строк). Правило ОДНО у плана, живой сделки и сухой сделки — где отказывает одна, отказывают все:
//! 1) база — расчётная монета: 1; натив — лучший пул «обёртка — расчётная» (решение 62: WBNB ≈ BNB, quote/rate.rs), прочие
//!    базы — лучший пул «база — расчётная»: сначала свой реестр, при промахе — реестр рынка (у вселенной пулы рынка — там);
//! 2) живого пула нет — курсы последнего прохода вселенной через пулы (quote/usd_path.rs last, решение 565), если им не больше
//!    feed.stale_after_ms; старше — StaleData; их нет — NoRoute.
//!
//! До 638-1 живая сделка второго шага не имела, а реестр рынка не смотрел никто: «WETH — USDT» только у рынка — план шёл, а
//! сделка получала NoRoute до отправки; сухая сделка считала по плану и этого не показывала. Срока у запасного курса не было.
//! Кто вызывает: через cycle_cost.rs — venue.rs (dex_cycle_quote), exec/{cycle_trade, cycle_dry, cycle_dry_flash}.rs.
//! От чего зависит: quote/{rate, usd_path, cycle_cash}.rs, pools/registry_peer.rs (peer), num.rs, tokens.rs.
//! Настройки: dex.native_wrapped, feed.stale_after_ms [площадка DEX].

use std::time::Duration;

use alloy_primitives::Address;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::num;
use super::{Quoting, rate, usd_path};

/// Курсы для цикла: USDT за 1 базовой, USDT за 1 BNB, базовой за 1 BNB.
#[derive(Debug, Clone, Copy)]
pub struct Rates {
    pub base_usdt: Decimal,
    pub bnb_usdt: Decimal,
    pub bnb_in_base: Decimal,
}

/// Курсы и самое раннее наблюдение пулов, их давших (None — не наблюдалось: запасной курс, отдельная касса).
pub type Seen = GatewayResult<(Rates, Option<DateTime<Utc>>)>;

/// Курсы цикла (см. шапку). Принимает: базовую монету. Ошибки: NotConfigured (dex.native_wrapped, адрес USDT,
/// feed.stale_after_ms), NoRoute (курса нет), StaleData (запасной курс старше срока), BadResponse (числа), узел (decimals).
pub async fn rates(q: &Quoting, base: Address) -> GatewayResult<Rates> {
    let live = rates_inner::<false>(q, base).await;
    or_last(q, base, live).map(|v| v.0)
}

/// Курсы живой сделки: то же правило и, при матрице чаевых, самое раннее наблюдение пулов, давших оба курса (срок курса для
/// бюджета чаевых). У запасного курса и отдельной кассы наблюдения нет — бюджета чаевых от прибыли нет. Ошибки: как rates.
pub async fn rates_observed(q: &Quoting, base: Address) -> Seen {
    let live = if q.ctx.settings.matrix_tips_enabled() {
        rates_inner::<true>(q, base).await
    } else {
        rates_inner::<false>(q, base).await
    };
    or_last(q, base, live)
}

/// Живого пула нет (NoRoute) — курсы последнего прохода не старше feed.stale_after_ms (см. шапку). Ошибки: как rates.
fn or_last(q: &Quoting, base: Address, live: Seen) -> Seen {
    let ctx = &q.ctx;
    // Отдельная касса (cycle_cash.rs) считает базу за 1 сама.
    let apart = super::cycle_cash::configured(q)?.is_some_and(|p| p.token == base) && q.tokens.usdt(ctx)? != base;
    match live {
        Err(e) if e.code == ErrorCode::NoRoute => {
            passed(q, base).map(|r| (r, None)).map_err(|p| if p.code == ErrorCode::NoRoute { e } else { p })
        }
        // Решение 720: живой курс — лучший прямой пул без проверки, и пул-призрак делал прибыль любой. Во вселенной сделка берёт только
        // свежий курс прохода (он через проверенные пулы) у любой базы, и у обёртки натива, и у расчётной монеты; нет его — отказ.
        Ok((_, at)) if ctx.universe && !apart => passed(q, base).map(|r| (r, at)),
        // Решение 690: у рынка база в сделке не дороже, чем в расчёте круга.
        Ok((mut r, at)) if r.base_usdt != r.bnb_usdt && r.base_usdt != Decimal::ONE => {
            let max = Duration::from_millis(ctx.int("feed.stale_after_ms").unwrap_or(0));
            if let Some((b, _, seen)) = usd_path::last(ctx.place.id, base)
                && b > Decimal::ZERO && b < r.base_usdt && seen.elapsed() <= max
            {
                (r.base_usdt, r.bnb_in_base) = (b, r.bnb_usdt / b);
            }
            Ok((r, at))
        }
        r => r,
    }
}

/// Курсы базы и натива последнего прохода не старше feed.stale_after_ms. Ошибки: NoRoute (проход базу не оценил), StaleData, NotConfigured.
fn passed(q: &Quoting, base: Address) -> GatewayResult<Rates> {
    let ctx = &q.ctx;
    let Some((b, n, at)) = usd_path::last(ctx.place.id, base).filter(|l| l.0 > Decimal::ZERO && l.1 > Decimal::ZERO) else {
        return Err(ctx.err(ErrorCode::NoRoute, "курс базы круга по проверенным пулам ещё не посчитан"));
    };
    let (age, max) = (at.elapsed(), ctx.int("feed.stale_after_ms")?);
    if age > Duration::from_millis(max) {
        let why = format!(
            "курс базы цикла: живого пула нет, а курсу последнего прохода {} мс — больше feed.stale_after_ms ({max} мс)",
            age.as_millis()
        );
        return Err(ctx.err(ErrorCode::StaleData, why));
    }
    // У обёртки натива курс один: газ в базе — единица на единицу.
    if ctx.addr("dex.native_wrapped").is_ok_and(|w| w == base) {
        return Ok(Rates { base_usdt: b, bnb_usdt: b, bnb_in_base: Decimal::ONE });
    }
    let bnb_in_base = n.checked_div(b).ok_or_else(|| ctx.err(ErrorCode::BadResponse, "курс цикла не переводится в число"))?;
    Ok(Rates { base_usdt: b, bnb_usdt: n, bnb_in_base })
}

async fn rates_inner<const OBSERVE: bool>(
    q: &Quoting, base: Address,
) -> GatewayResult<(Rates, Option<DateTime<Utc>>)> {
    let ctx = &q.ctx;
    let cash = q.tokens.usdt(ctx)?;
    if let Some(physical) = super::cycle_cash::checked(q, base).await?
        && physical != cash
    {
        q.tokens.decimals(ctx,cash).await?;
        let price = super::cycle_cash::native_usdt(q, physical, cash)?;
        return Ok((Rates {
            base_usdt: Decimal::ONE,
            bnb_usdt: price,
            bnb_in_base: price,
        }, None));
    }
    let usdt = cash;
    let wbnb = ctx.addr("dex.native_wrapped")?;
    let usdt_dec = q.tokens.decimals(ctx, usdt).await?;
    let bad = || ctx.err(ErrorCode::BadResponse, "курс цикла не переводится в число");
    let one = |d: u8| super::super::math::ten::pow(u64::from(d));
    let from = |reg, token, units| {
        if OBSERVE {
            rate::to_usdt_observed(ctx, reg, usdt, token, units)
        } else {
            rate::to_usdt(ctx, reg, usdt, token, units).map(|amount| (amount, None))
        }
    };
    // Решение 638-1: у вселенной пулы рынка лежат в его реестре (peer) — при промахе своего.
    let observe = |token, units| {
        from(&q.reg, token, units).or_else(|e| match q.reg.peer() {
            Some(p) if e.code == ErrorCode::NoRoute => from(p, token, units),
            _ => Err(e),
        })
    };
    let (bnb_units, mut observed) = observe(wbnb, one(num::BNB_DECIMALS))?;
    let bnb_usdt = num::to_decimal(bnb_units, usdt_dec).ok_or_else(bad)?;
    let base_usdt = if base == usdt {
        Decimal::ONE
    } else if base == wbnb {
        bnb_usdt
    } else {
        let d = q.tokens.decimals(ctx, base).await?;
        let (units, at) = observe(base, one(d))?;
        observed = observed.zip(at).map(|(a, b)| a.min(b));
        num::to_decimal(units, usdt_dec)
            .ok_or_else(bad)?
    };
    if base_usdt <= Decimal::ZERO || bnb_usdt <= Decimal::ZERO {
        return Err(ctx.err(ErrorCode::NoRoute, "курс базовой или BNB в USDT — 0"));
    }
    let bnb_in_base = if base == wbnb {
        Decimal::ONE
    } else {
        bnb_usdt / base_usdt
    };
    Ok((Rates { base_usdt, bnb_usdt, bnb_in_base }, observed))
}
