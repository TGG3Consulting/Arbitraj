//! Файл: venues/bsc_dex/check/native_probe.rs
//! Что делает: проба нативной монеты BNB (решение 62) в пуле её обёртки WBNB — после обычной пробы (check/probe.rs:
//! налоги WBNB как ERC-20 — стандартной проверкой, без исключений в вердиктах). В одном симулированном блоке
//! eth_simulateV1 от имени кошелька тем же путём, что сделка (exec/native.rs, exec/plan.rs): USDT на кошелёк из
//! другого пула → разрешения → покупка с UNWRAP_WETH на кошелёк → продажа половины купленного с value и WRAP_ETH →
//! нативный перевод четверти на пустой адрес. Меряется: газ обёртки сверх газа того же обмена токеном (покупка,
//! продажа) — затрата WrapGas котировки; газ нативного перевода — стоимость вывода на биржу. В обмене проверяется
//! «кто меняет» (check/emitter.rs, решение 59).
//! Налога у нативного перевода нет: это не вызов контракта токена (value транзакции), налог взять некому.
//! Пул, через который сделки BNB нет (форк V2 со своим classic V2 Router, вид только с исполнителем —
//! exec/native.rs::trade_path), не пробуется: в факты пула и журнал (Info, один раз) — точная причина.
//! Решение 272: у кошелька проб исполнитель v2 и пул исполним шагом исполнителя (exec/native_exec.rs::exec_ok) — такой
//! пул пробуется через executeNative (check/native_probe_exec.rs) вместо отказа; не v2 — точная причина в фактах пула
//! (ревью 272, Б3: «газ обёртки через исполнитель не измерен: … переразверните исполнитель кошелька проб»).
//! Кто вызывает: check/taxes.rs (после удачной пробы пула нативной монеты).
//! От чего зависит: check/simulate.rs, check/sim_base.rs (время блока), check/probe.rs (Measured), check/probe_calls.rs, check/emitter.rs,
//! check/state.rs, exec/plan.rs, exec/native.rs, wallet/balances.rs, pools/registry.rs.
//! Настройки: через вызываемые — dex.native_ticker, dex.native_wrapped, адреса Universal Router и Permit2.
//!
//! Сумма покупки — та же check.probe_usdt, что у обычной пробы; продажа и перевод — доли купленного в обычной пробе
//! (то же состояние блока, у WBNB налога нет). Пустой адрес — как в check/probe.rs. Газ — gasUsed вызова
//! (execution-apis execute.yaml, CallResult.gasUsed); «сверх» — разность с обычной пробой того же пула, не меньше 0.

use alloy_primitives::{Address, Bytes, U256, keccak256};

use crate::core::types::{Asset, Side};
use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::plan::{self, Order, Plan};
use super::super::exec::{executor, native, native_exec};
use super::super::node::heads::Heads;
use super::super::pools::exec_kind;
use super::super::pools::registry::Entry;
use super::super::wallet::balances;
use super::emitter;
use super::probe::Measured;
use super::probe_calls as pc;
use super::sim_base;
use super::simulate::{self, Call};
use super::state::Checks;

/// Проба нативной монеты для пула и запись итога в checks (PoolFacts::wrap_gas, газ нативного перевода); монета пула
/// не нативная — ничего. Принимает: пул, (источник USDT, кошелёк, начало пробы — 631), сумму USDT пробы, головы, итог пробы.
/// Ошибок нет: сбой — Some(Err(причина)) в фактах пула и запись в журнал; котировка BNB без замера — «не проверено».
pub async fn after(
    ctx: &Ctx,
    checks: &Checks,
    e: &Entry,
    (source, wallet, start): (Address, Address, std::time::Instant),
    usdt_amount: U256,
    heads: &Heads,
    m: &Measured,
) {
    let asset = Asset {
        chain: super::asset_chain::of(ctx),
        ticker: e.ticker.clone(),
        contract: Some(e.coin),
    };
    // Только V2/V3 (exec/native.rs::pool_ok): через V4 / Infinity BNB не торгуется — и мерить нечего.
    // Решение 272: и любой вид с шагом исполнителя (pools/exec_kind.rs::via_executor) — мерить через executeNative.
    // Решение 395: пул менеджера (V4 / Infinity) на стороне BNB шагом исполнителя не берётся — как раньше, без пробы.
    let kind_exec = exec_kind::via_executor(ctx, e.family)
        && !e.family.executor_kind.is_some_and(|k| k.singleton());
    if !native::is_native(ctx, &asset) || !(native::pool_ok(e.pool.kind) || kind_exec) {
        return;
    }
    // Сделки BNB через пул форка V2 или вида только с исполнителем без исполнителя v2 нет (exec/native.rs::trade_path)
    // — проба не запускается (раньше шла через Universal Router и требовала dex.universal_router у форка). Причина — в
    // факты пула и в журнал один раз (при смене). Ревью 272 (Б3): вид исполним шагом исполнителя, а исполнитель
    // кошелька проб не годен (v1 / не сверен / обёртка не та — executor::native_block) — точная причина вместо текста
    // про classic V2 Router форка; после переразвёртывания и сверки кошелька проб газ перемеряется сам (venue.rs
    // check_executor → внеочередная перепроверка монеты).
    let via_exec = native::trade_path(e.family).is_err() && native_exec::exec_ok(ctx, e.family);
    let skip = match native::trade_path(e.family) {
        Err(fork) if kind_exec && !via_exec => Some(executor::native_block(ctx).map_or(fork, |why| {
            format!(
                "газ обёртки через исполнитель не измерен: {why} (кошелёк строки «Пробы и сигналы» — переразверните \
                 исполнитель кошелька проб; после сверки газ перемеряется сам)"
            )
        })),
        Err(why) if !via_exec => Some(why),
        _ => None,
    };
    if let Some(why) = skip {
        let same = matches!(&checks.pool(&e.pool.reference).wrap_gas, Some(Err(w)) if *w == why);
        if !same {
            let msg = format!(
                "{} {}: проба нативной монеты (WRAP/UNWRAP) не запускается — {why}",
                e.family.title, e.ticker
            );
            ctx.log(Level::Info, "dex.native_probe", msg, None).await;
        }
        checks.update_pool(&e.pool.reference, |f| f.wrap_gas = Some(Err(why)));
        return;
    }
    let probed = if via_exec {
        super::native_probe_exec::run(ctx, e, (source, wallet), usdt_amount, heads, m).await
    } else {
        run(ctx, e, source, wallet, usdt_amount, heads, m).await
    };
    let res = match probed {
        Ok(Ok((buy, sell, transfer))) => {
            checks.set_native_transfer_gas(e.coin, transfer);
            Ok((buy, sell))
        }
        Ok(Err(why)) => Err(why),
        Err(err) => Err(err.message),
    };
    if let Err(why) = &res {
        let msg = format!(
            "{} {}: проба нативной монеты (WRAP/UNWRAP) не прошла — {why}",
            e.family.title, e.ticker
        );
        ctx.log(Level::Warn, "dex.native_probe", msg, None).await;
    }
    checks.probed(&e.pool.reference, start, |f| f.wrap_gas = Some(res));
}

/// Симуляция. Возвращает: Ok(Ok((газ сверх покупки, газ сверх продажи, газ перевода))), Ok(Err(причина)) — вызов
/// откатился или обычная продажа не измерена. Ошибки: настройки, узел, «кто меняет».
async fn run(
    ctx: &Ctx,
    e: &Entry,
    source: Address,
    wallet: Address,
    usdt_amount: U256,
    heads: &Heads,
    m: &Measured,
) -> GatewayResult<Result<(u64, u64, u64), String>> {
    let Some((sell_erc20, _)) = m.gas_sell else {
        return Ok(Err(
            "обычная продажа пробы не прошла — сравнить не с чем".into()
        ));
    };
    // Доли ½ (продажа) и ¼ (перевод) купленного — те же, что в обычной пробе (check/probe.rs: half и quarter
    // после покупки): проба меряет газ, а не цену, и не должна упираться в остаток.
    let (sell_amt, send_amt) = (m.buy_got / U256::from(2u8), m.buy_got / U256::from(4u8));
    if send_amt.is_zero() {
        return Ok(Err("куплено слишком мало для пробы".into()));
    }
    // Поверх одного блока `at`, срок транзакции — от его времени (как в обычной пробе, check/probe.rs, решение 61);
    // симулированный блок — голова + 1 с (решение 127, check/sim_base.rs).
    let (at, now) = sim_base::head(ctx, heads).await?;
    let buy = side_plan(ctx, e, Side::Buy, usdt_amount, wallet, now).await?;
    let sell = side_plan(ctx, e, Side::Sell, sell_amt, wallet, now).await?;
    let mut list = vec![pc::transfer(source, e.usdt, wallet, usdt_amount)];
    list.extend(buy.approvals.iter().map(|(to, d)| Call {
        from: wallet,
        to: *to,
        input: d.clone(),
    }));
    let b = list.len();
    let usdt_base = balances::token_units(ctx, e.usdt, wallet).await?;
    let empty = Address::from_slice(&keccak256(wallet.as_slice())[12..]);
    list.extend([
        Call {
            from: wallet,
            to: buy.router,
            input: buy.data(U256::ZERO),
        },
        Call {
            from: wallet,
            to: sell.router,
            input: sell.data(usdt_base),
        },
        Call {
            from: wallet,
            to: empty,
            input: Bytes::new(),
        },
    ]);
    let values = [(b + 1, sell.value()), (b + 2, send_amt)];
    let res = simulate::run_valued(ctx, &list, &values, at).await?;
    if let Some((i, r)) = res.iter().enumerate().find(|(_, r)| !r.ok()) {
        let what = match i.checked_sub(b) {
            Some(0) => ("покупка с UNWRAP", usdt_amount),
            Some(1) => ("продажа с WRAP", sell_amt),
            Some(2) => ("нативный перевод", send_amt),
            _ if i == 0 => ("перевод USDT на кошелёк проб", usdt_amount),
            _ => ("разрешение", U256::ZERO),
        };
        let why = super::native_probe_exec::step_why("через роутер", i, what, &r.why());
        return Ok(Err(why));
    }
    for i in [b, b + 1] {
        if let Err(why) = emitter::check(ctx, &[e], &res[i].logs).await {
            return Ok(Err(why));
        }
    }
    let gas = |i: usize| res[i].gas_used.to::<u64>();
    Ok(Ok((
        extra(gas(b), m.gas_buy),
        extra(gas(b + 1), sell_erc20),
        gas(b + 2),
    )))
}

/// Газ обёртки сверх обмена токеном: газ обмена с WRAP/UNWRAP − газ того же обмена токеном WBNB. Разность меньше 0
/// (обмен с обёрткой дешевле — например, нет записи баланса WBNB кошелька) — 0: обмен в котировке уже посчитан по
/// газу обмена токеном, он выше настоящего, и затрата завышается — это безопасная сторона (решение 62). Ошибок нет.
pub fn extra(native: u64, erc20: u64) -> u64 {
    native.saturating_sub(erc20)
}

/// План одной стороны с нативной монетой (как в сделке: exec/native.rs::adapt). Минимум — 1 единица (проба меряет газ,
/// минимум 0 запрещён). Ошибки: как у plan::build и native::adapt.
async fn side_plan(
    ctx: &Ctx,
    e: &Entry,
    side: Side,
    amount: U256,
    wallet: Address,
    now: u64,
) -> GatewayResult<Plan> {
    let (tin, tout) = match side {
        Side::Buy => (e.usdt, e.coin),
        Side::Sell => (e.coin, e.usdt),
    };
    let order = Order {
        token_in: tin,
        token_out: tout,
        amount_in: amount,
        // Минимум 1 единица — как в обычной пробе (check/probe.rs, шапка: минимум 0 запрещён exec/plan.rs).
        min_out: U256::from(1u8),
    };
    let mut legs = vec![plan::single(e, order)];
    let wrap = native::adapt(ctx, side, &mut legs)?;
    Ok(plan::build(ctx, &legs[0], wallet, now, true)
        .await?
        .with_native(wrap))
}
