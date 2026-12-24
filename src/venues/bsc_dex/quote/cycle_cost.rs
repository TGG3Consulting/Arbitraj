//! Файл: venues/bsc_dex/quote/cycle_cost.rs
//! Что делает: расчёт цикла DEX ↔ DEX на заданный вход (решение 124) — для подбора размера ядром (core/size_search.rs
//! через Venue::dex_cycle_quote) и для проверки перед сделкой. Все затраты решения 85: комиссии всех пулов, крючки и
//! проскальзывание на каждом шаге — уже в выходе (quote/cycle.rs eval, математика пулов); газ BSC свопов (замер пробы
//! каждого пула — Usable.gas) × цена газа (как при отправке: eth_gasPrice с надбавкой, не ниже минимума готовых
//! каналов); газ разрешения базовой монеты исполнителю, если его ещё нет (память разрешений wallet/allow_cache.rs, газ —
//! замер пробы первого пула, верхняя оценка — как quote/approve_gas.rs); чаевые канала (send::planned_tip) и газ их
//! транзакции перевода (send/tip_gas.rs — оценка узла, Тигран 09.11: согласовано) — только у формы «исполнитель»
//! (одна транзакция с чаевыми); бандл свопов их не шлёт — в расчёте их нет (exec/cycle_steps.rs plan_tip). Налог
//! токена: через налоговые токены цикл не строится (quote/cycle_scan.rs tax_free) — структурно 0. Перевода, вывода,
//! депозита и риска движения цены за перевод у цикла НЕТ.
//! Курсы (для бюджета ядра в USDT и учёта сделки): базовая USDT — 1; WBNB — лучший пул WBNB–USDT реестра (решение 62:
//! WBNB ≈ BNB, quote/rate.rs); прочие базовые — лучший пул «базовая — USDT»; нет пула — этап 5 (решение 565): курсы
//! последнего прохода вселенной через пулы (quote/usd_path.rs last), нет и их — расчёта нет (NoRoute).
//! Газ разрешений бандла (Permit2 каждого участка) здесь не оценивается — его меряет симуляция перед отправкой, и
//! проверка чистой прибыли после симуляции его учитывает (exec/cycle_trade.rs).
//! Решение 273: пул Solidly цикла на паузе фабрики или цена газа плана выше его maxGasPrice — NoRoute с причиной
//! (exec/solidly_gate.rs planned).
//! Кто вызывает: venue.rs (dex_cycle_quote), exec/{cycle_trade, cycle_dry}.rs.
//! От чего зависит: quote/{cycle, rate, route_calc}.rs, exec/{cycle_gate, cycle_steps}.rs, send/mod.rs, wallet/{balances, signer}.rs,
//! check/state.rs (газ разрешения), num.rs, tokens.rs.
//! Настройки: dex.native_wrapped [bsc_dex]; через вызываемые — exec.executor_address, channel.*, send.*.

use super::super::pools::v4_native_gate::{self, Gate};
use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{CycleQuote, Side};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::exec::cycle_gate::{self, Form};
use super::super::exec::cycle_steps;
use super::super::num;
use super::super::send;
use super::super::wallet::{balances, signer};
use super::graph_legs::hop_side;
use super::route_calc::Leg;
use super::{Quoting, cycle, rate};

/// Курсы для цикла: USDT за 1 базовой, USDT за 1 BNB, базовой за 1 BNB.
#[derive(Debug, Clone, Copy)]
pub struct Rates {
    pub base_usdt: Decimal,
    pub bnb_usdt: Decimal,
    pub bnb_in_base: Decimal,
}

/// Курсы по пулам реестра. Принимает: базовую монету. Ошибки: NotConfigured (dex.native_wrapped, адрес USDT), NoRoute
/// (нет пула базовая–USDT или WBNB–USDT), BadResponse (числа), узел (decimals).
pub async fn rates(q: &Quoting, base: Address) -> GatewayResult<Rates> {
    match rates_inner::<false>(q, base).await {
        // Этап 5 (решение 565, С5): прямого пула нет — курсы прохода вселенной через пулы (usd_path.rs remember).
        Err(e) if e.code == ErrorCode::NoRoute => match super::usd_path::last(q.ctx.place.id, base) {
            Some((b, n)) if b > Decimal::ZERO => Ok(Rates { base_usdt: b, bnb_usdt: n, bnb_in_base: n / b }),
            _ => Err(e),
        },
        r => r.map(|v| v.0),
    }
}

/// Earliest observation among the actual pools determining both conversion rates.
/// Separate cycle cash has its own replacement path and no pool witness here.
pub(crate) async fn rates_observed(q: &Quoting, base: Address) -> GatewayResult<(Rates, Option<chrono::DateTime<chrono::Utc>>)> {
    if q.ctx.settings.matrix_tips_enabled() {
        rates_inner::<true>(q, base).await
    } else {
        rates_inner::<false>(q, base).await
    }
}

async fn rates_inner<const OBSERVE: bool>(
    q: &Quoting, base: Address,
) -> GatewayResult<(Rates, Option<chrono::DateTime<chrono::Utc>>)> {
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
    let observe = |token, units| {
        if OBSERVE {
            rate::to_usdt_observed(ctx, &q.reg, usdt, token, units)
        } else {
            rate::to_usdt(ctx, &q.reg, usdt, token, units).map(|amount| (amount, None))
        }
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

/// Для отдельной кассы оцениваем стоимость пополнения всего оплачиваемого газа на конкретный размер.
pub(crate) fn paid_rates(
    q: &Quoting,
    base: Address,
    native: Decimal,
    r: Rates,
) -> GatewayResult<Rates> {
    if native <= Decimal::ZERO
        || !super::cycle_cash::configured(q)?.is_some_and(|p| p.token == base)
    {
        return Ok(r);
    }
    let cash = q.tokens.usdt(&q.ctx)?;
    if base == cash {
        return Ok(r);
    }
    let wei = super::direct::ceil_units(native, num::BNB_DECIMALS).ok_or_else(|| {
        q.ctx.err(
            ErrorCode::BadResponse,
            "Стоимость газа цикла вне пределов wei",
        )
    })?;
    let total = super::cycle_cash::replacement(q, base, cash, wei)?;
    let rate = total.checked_div(native).ok_or_else(|| {
        q.ctx.err(
            ErrorCode::BadResponse,
            "Стоимость ETH для цикла вне пределов Decimal",
        )
    })?;
    Ok(Rates {
        base_usdt: Decimal::ONE,
        bnb_usdt: rate,
        bnb_in_base: rate,
    })
}

/// Расчёт цикла на вход. Принимает: котировку, ноги (по памяти или свежие), базовую монету, вход, курсы, нужен ли
/// баланс кошелька. Возвращает: CycleQuote. Ошибки: NoRoute (форма не годится, шаг не исполним целиком), CoinNotChecked
/// (газ разрешения не измерен), NotConfigured (каналы, адреса), BadResponse, узел (цена газа, баланс).
pub async fn quote(
    q: &Quoting,
    legs: &[Leg],
    base: Address,
    input: Decimal,
    (r, with_wallet): (Rates, bool),
) -> GatewayResult<CycleQuote> {
    let ctx = &q.ctx;
    let form = cycle_gate::form(ctx, legs)?;
    let path = cycle::eval(ctx, legs, input)?;
    let fees = q.gas.for_quote(ctx, &q.heads).await?;
    let wei = fees
        .wei(ctx, &q.heads)
        .await?
        .max(send::planned_floor(ctx)?);
    // Решение 273: пауза фабрики / предел цены газа пары Solidly по цене газа плана — цикл неисполним с причиной.
    super::super::exec::solidly_gate::planned(ctx, &fees, legs.iter().map(|l| &l.entry), wei)?;
    // Решение 584: нативный Uniswap V4 ноги — по форме: бандл — ворота UR; исполнитель / займ — ворота исполнителя
    // (S ∧ (G_rec ∨ G_v7 окружения / заёмщика); шаг исполнителя форма уже проверила — exec/cycle_gate.rs).
    let gate = if matches!(form, Form::Bundle) { Gate::Ur } else { Gate::Exec };
    if let Some(w) = v4_native_gate::first_refusal(ctx, legs.iter().map(|l| &l.entry), gate) {
        return Err(ctx.err(ErrorCode::NoRoute, w));
    }
    let swap_units: u64 = path.hops.iter().map(|h| super::step_gas::units(&h.entry, &h.usable, h.token_in, Some(h.swapped.amount_in))).sum();
    let approve_units = approve_units(q, legs, form, base, input).await?;
    let all_units = swap_units.saturating_add(approve_units);
    let extra = fees.extra(ctx, all_units, 1 + usize::from(approve_units != 0))?;
    let gas = wei
        .saturating_mul(U256::from(all_units))
        .saturating_add(extra);
    let bad = || ctx.err(ErrorCode::BadResponse, "газ цикла не помещается в Decimal");
    // Тигран 09.11 (согласовано): газ отдельной транзакции перевода чаевых (send/tip_gas.rs, та же цена газа). Чаевые и
    // их газ — только у формы, которая их шлёт: исполнитель (одна транзакция); бандл свопов — нет (план = факт).
    let with_tip = matches!(form, Form::Executor(_));
    // Аудит 28.11.2026 (F): газ перевода чаевых — с надбавкой OP Stack его транзакции (у BSC — 0).
    let (tip, tip_gas) = cycle_steps::plan_tip_extra(ctx, &fees, wei, with_tip).await?;
    let cost_bnb = num::to_decimal(gas, num::BNB_DECIMALS).ok_or_else(bad)? + tip + tip_gas;
    let r = paid_rates(q, base, cost_bnb, r)?;
    let cost_base = cost_bnb * r.bnb_in_base;
    let wallet_base = if with_wallet {
        let w = signer::address(ctx)?;
        let units = balances::token_units(ctx, base, w).await?;
        let d = q.tokens.decimals(ctx, base).await?;
        Some(num::to_decimal(units, d).ok_or_else(bad)?)
    } else {
        None
    };
    Ok(CycleQuote {
        input: path.coins,
        output: path.usdt,
        cost_bnb,
        cost_base,
        net_base: path.usdt - path.coins - cost_base,
        base_usdt: r.base_usdt,
        bnb_usdt: r.bnb_usdt,
        wallet_base,
        form: form.text(),
        // Решение 566: режим кошелька — займа нет; решение 603 — признак верха цикла.
        loan_fee_base: Decimal::ZERO,
        loan_cap: None, loan_limits: Vec::new(), proof: super::cycle_proof::of(ctx, legs),
    })
}

/// Газ разрешения базовой монеты исполнителю, если его нет (единицы газа; 0 — разрешение есть или форма — бандл).
/// Ошибки: CoinNotChecked — газ разрешения не измерен пробой первого пула; ключ кошелька, узел.
async fn approve_units(
    q: &Quoting,
    legs: &[Leg],
    form: Form,
    base: Address,
    input: Decimal,
) -> GatewayResult<u64> {
    let ctx = &q.ctx;
    let Form::Executor(x) = form else {
        return Ok(0);
    };
    let first = &legs[0];
    let need = num::to_units(input, first.dec_in)
        .ok_or_else(|| ctx.err(ErrorCode::BadResponse, "вход цикла не в единицах"))?;
    let wallet = signer::address(ctx)?;
    if q.allow.erc20(ctx, base, wallet, x).await? >= need {
        return Ok(0);
    }
    let f = q.checks.pool_arc(&first.entry.pool.reference);
    let g = match hop_side(&first.entry, base) {
        Some(Side::Buy) => f.gas_approve_buy,
        _ => f.gas_approve_sell,
    };
    g.ok_or_else(|| {
        let why = "газ разрешения базовой монеты исполнителю не измерен пробой первого пула цикла";
        ctx.err(ErrorCode::CoinNotChecked, why)
    })
}
