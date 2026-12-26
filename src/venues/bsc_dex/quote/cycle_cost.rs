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
//! Курсы (для бюджета ядра в USDT и учёта сделки) — quote/cycle_rates.rs.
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
use super::{Quoting, cycle};

/// Курсы цикла — quote/cycle_rates.rs (вынос, решение 638-1); прежний путь сохранён для вызывающих.
pub use super::cycle_rates::{Rates, rates, rates_observed};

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
    (r, with_wallet, loan): (Rates, bool, bool),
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
    // Решение 691: в займе базу платит заёмщик, кошелёк исполнителю ничего не разрешает — газа разрешения нет.
    let approve_units = if loan { 0 } else { approve_units(q, legs, form, base, input).await? };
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
