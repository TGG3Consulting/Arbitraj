//! Файл: venues/bsc_dex/pools/brownfi_ladder.rs
//! Что делает: решение 585 ч. 4 (суд: BrownFi — вариант А) — состояние пары BrownFi V2 / V3 на блоке: проверка пары
//! (brownfi.rs market), свежесть цены оракула (brownfi.rs fresh → OraclePmmData.stale, feasible = false) и лесенка
//! «точный вход → выход». View-квотера у пары нет (swap задаёт выход), поэтому точка лесенки — ответ модуля шага
//! contracts/BrownFiModule.sol `quote(pair, tokenIn, amountIn, steps)` в eth_simulateV1 на следующем за блоком B блоке:
//! модуль бинпоиском (steps шагов, каждый — настоящий swap пары, откатываемый try/revert) находит наибольший выход под
//! точный вход и возвращает фактически пришедшее (с учётом γ-отсечки V3). Вход модулю «рисуется» подменой баланса
//! токена (слот — exec/presell_slot_find.rs, как в симуляции продажи). Тот же бинпоиск делает модуль при исполнении.
//! Кто вызывает: pools/load.rs (виды brownfi_v2_module, brownfi_v3_module).
//! От чего зависит: brownfi.rs, oracle_fresh.rs, ladder_counter.rs, load_metric.rs, check/simulate.rs,
//! exec/presell_slot{,_find}.rs.
//! Настройки: dex.router (модуль), dex.oracle_amm_search_steps, dex.pmm_ladder_usd [DEX]; presell.balance_slot_scan
//! [площадка DEX]; через brownfi.rs — dex.factory, dex.factory_runtime_hash; dex.oracle_fresh_margin_s.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};

use crate::core::types::{LadderPoint, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::check::simulate::{self, Base, Call};
use super::super::ctx::Ctx;
use super::super::exec::{presell_slot, presell_slot_find};
use super::super::tokens::Tokens;
use super::families::Family;
use super::registry::Registry;
use super::{brownfi, ladder_counter, load_metric};

/// Настройка числа шагов бинпоиска выхода (котировка и исполнение модуля).
pub const STEPS: &str = "dex.oracle_amm_search_steps";

alloy::sol! {
    interface IBrownFiModule {
        function quote(address pair, address tokenIn, uint256 amountIn, uint256 steps) external returns (uint256);
    }
}

/// Что делает: состояние пары на блоке (см. шапку). Принимает: окружение, монеты, реестр, вид, пару, токены пары (по
/// возрастанию), встречный токен, блок. Возвращает: OraclePmm (устарела — feasible = false и stale). Ошибки: узел,
/// NotApplicable (пара не подтверждена), NotConfigured (настройка), StaleData (настройки сменились).
#[allow(clippy::too_many_arguments)]
pub(super) async fn load(
    ctx: &Ctx,
    tokens: &Tokens,
    reg: &Registry,
    f: &Family,
    pair: Address,
    pool: (Address, Address),
    counter: Address,
    block: u64,
) -> GatewayResult<PoolState> {
    let generation = ctx.settings.generation();
    let (at, time) = super::oracle_fresh::header(ctx, &super::super::node::call::block_tag(block)).await?;
    brownfi::market(ctx, f, pair, pool, &at).await?;
    let coin = if counter == pool.0 { pool.1 } else { pool.0 };
    if let Some(stale) = brownfi::fresh(ctx, f, pool, &at, time).await? {
        let mut state = load_metric::state(pool, coin, pool.0, None, Vec::new(), Vec::new());
        if let PoolState::OraclePmm(d) = &mut state {
            d.stale = Some(stale);
        }
        return Ok(state);
    }
    let module = ctx.dex_addr("dex.router", f.id)?;
    let steps = ctx.dex_int(STEPS, f.id)?;
    if !(1..=255).contains(&steps) {
        return Err(ctx.err(ErrorCode::NotConfigured, format!("{STEPS}: нужно 1…255, задано {steps}")));
    }
    let base = Base::for_ctx(ctx, block, time)?;
    let (buys, mut sells) = tokio::try_join!(
        ladder_counter::amounts(ctx, tokens, reg, f.id, counter),
        ladder_counter::amounts(ctx, tokens, reg, f.id, coin)
    )?;
    let bought = side(ctx, module, pair, counter, &buys, steps, base).await?;
    sells.extend(bought.iter().map(|p| p.amount_out));
    sells.sort_unstable();
    sells.dedup();
    let sold = side(ctx, module, pair, coin, &sells, steps, base).await?;
    if generation != ctx.settings.generation() {
        return Err(super::super::settings_epoch::moved(ctx));
    }
    let feasible = (!bought.is_empty() || !sold.is_empty()).then_some(0);
    Ok(load_metric::state(pool, coin, pool.0, feasible, bought, sold))
}

/// Что делает: точки одной стороны — ответы quote модуля в одной симуляции (по вызову на сумму). Принимает: окружение,
/// модуль, пару, токен входа, суммы, шаги бинпоиска, базовый блок. Возвращает: точки (откат на сумме — точки нет).
/// Ошибки: узел; NotConfigured — presell.balance_slot_scan не задана; NoRoute — слот баланса токена не найден.
async fn side(
    ctx: &Ctx,
    module: Address,
    pair: Address,
    token_in: Address,
    sizes: &[U256],
    steps: u64,
    base: Base,
) -> GatewayResult<Vec<LadderPoint>> {
    let Some(&most) = sizes.iter().max() else {
        return Ok(Vec::new());
    };
    let n = presell_slot::scan(ctx)?.ok_or_else(|| {
        ctx.err(ErrorCode::NotConfigured, "BrownFi: не задана presell.balance_slot_scan (подмена баланса входа)")
    })?;
    let slot = presell_slot_find::find(ctx, token_in, module, most, base, n)
        .await
        .map_err(|why| ctx.err(ErrorCode::NoRoute, format!("BrownFi: баланс входа не подменить: {why}")))?;
    let credit = presell_slot::credit(token_in, module, slot, most);
    let calls: Vec<Call> = sizes
        .iter()
        .map(|&amount| Call {
            from: Address::ZERO,
            to: module,
            input: IBrownFiModule::quoteCall { pair, tokenIn: token_in, amountIn: amount, steps: U256::from(steps) }
                .abi_encode()
                .into(),
        })
        .collect();
    let rows = simulate::run_with(ctx, &calls, &[], &[credit], base).await?;
    let mut out = Vec::new();
    for (&amount_in, r) in sizes.iter().zip(rows) {
        if r.status.to::<u64>() != 1 || r.return_data.len() != 32 {
            continue;
        }
        let amount_out = U256::from_be_slice(&r.return_data);
        if !amount_out.is_zero() {
            out.push(LadderPoint { amount_in, amount_out });
        }
    }
    Ok(out)
}
