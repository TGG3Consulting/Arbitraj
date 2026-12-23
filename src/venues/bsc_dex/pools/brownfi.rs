//! Файл: venues/bsc_dex/pools/brownfi.rs
//! Что делает: решение 585 ч. 4 (проект newfam §5, суд: BrownFi — вариант А) — пары BrownFi V2 / V3 (оракульный AMM:
//! цена Pyth через оракул фабрики, swap(amount0Out, amount1Out, to[, data]) — задаётся ВЫХОД, вход берётся по балансу;
//! у V3 — ещё γ-отсечка). Исходники — Sourcify 42161 exact_match: BrownFiV2Factory 0xD053…592E, BrownFiV3Factory
//! 0xe498…F1F0 (BrownFiV2Pair / BrownFiV3Pair, IPriceOracle, IOracleGateway).
//! • verify — пара подтверждена реестром фабрики (getPair(token0, token1) = пара, factory() пары = dex.factory, код
//!   фабрики = dex.factory_runtime_hash) — ссылка PoolRef::Contract(пара);
//! Котировка (лесенка) — pools/brownfi_ladder.rs, исполнение — модуль contracts/BrownFiModule.sol (шаг BALANCER).
//! Кто вызывает: pools/verify_stable_u.rs (verify), pools/{brownfi_ladder, oracle_read}.rs (market).
//! От чего зависит: nami_batch.rs, solidly_classic_factory.rs (plain), verify_woo.rs (found).
//! Настройки: dex.factory, dex.factory_runtime_hash [DEX].

use alloy_primitives::{Address, B256};
use serde_json::Value;

use crate::core::types::PoolRef;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::ctx::Ctx;
use super::families::Family;
use super::nami_batch as batch;
use super::verify::{Candidate, Verdict};

alloy::sol! {
    interface IBrownFi {
        function getPair(address tokenA, address tokenB) external view returns (address);
        function minPriceAge() external view returns (uint256);
        function priceFeedIds(address token) external view returns (bytes32);
        function priceOracle() external view returns (address);
        function isPaused() external view returns (bool);
        function pythContract() external view returns (address);
        function factory() external view returns (address);
        function token0() external view returns (address);
        function token1() external view returns (address);
    }
}

/// Отказ: пара не подтверждена реестром или условия торговли изменились.
pub(super) fn invalid(ctx: &Ctx) -> GatewayError {
    ctx.err(
        ErrorCode::NotApplicable,
        "BrownFi: пара, фабрика, оракул или торговое состояние не подтверждены на блоке",
    )
}

/// Что делает: проверка пары по реестру фабрики (см. шапку). Принимает: окружение, вид, пару, токены пары (по
/// возрастанию), селектор блока. Возвращает: ничего. Ошибки: NotApplicable — пара не подтверждена или фабрика на паузе;
/// NotConfigured — нет настройки; узел.
pub(super) async fn market(
    ctx: &Ctx,
    f: &Family,
    pair: Address,
    tokens: (Address, Address),
    at: &Value,
) -> GatewayResult<()> {
    let factory = ctx.dex_addr("dex.factory", f.id)?;
    let hash = ctx
        .dex_text("dex.factory_runtime_hash", f.id)?
        .parse::<B256>()
        .map_err(|_| invalid(ctx))?;
    let (get, own, t0, t1, paused) = (
        IBrownFi::getPairCall { tokenA: tokens.0, tokenB: tokens.1 },
        IBrownFi::factoryCall {},
        IBrownFi::token0Call {},
        IBrownFi::token1Call {},
        IBrownFi::isPausedCall {},
    );
    let calls = [
        batch::view(at, factory, get.clone()),
        batch::view(at, pair, own.clone()),
        batch::view(at, pair, t0.clone()),
        batch::view(at, pair, t1.clone()),
        batch::view(at, factory, paused.clone()),
    ];
    let ((), [g, o, a, b, p]) = tokio::try_join!(
        super::solidly_classic_factory::plain(ctx, factory, hash, at),
        batch::read(ctx, calls)
    )?;
    let (a, b) = (batch::decode(&a, t0)?, batch::decode(&b, t1)?);
    if batch::decode(&g, get)? != pair
        || batch::decode(&o, own)? != factory
        || super::discover::sorted(a, b) != tokens
        || batch::decode(&p, paused)?
    {
        return Err(invalid(ctx));
    }
    Ok(())
}

/// Что делает: проверка кандидата (пара из getPair фабрики). Принимает: окружение, кандидата. Возвращает: итог
/// проверки (отказ — с причиной; узел — Failed). Ошибок нет.
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    let Ok(pair) = c.pool.parse::<Address>() else {
        return Verdict::Rejected("BrownFi: нужен адрес пары".into());
    };
    let found = super::verify_woo::found(c, PoolRef::Contract(pair));
    let result = async {
        let at = super::nami::block(ctx, "latest").await?;
        market(ctx, c.family, pair, (found.token0, found.token1), &at).await
    }
    .await;
    match result {
        Ok(()) => Verdict::Taken(Box::new(found)),
        Err(e) if e.code == ErrorCode::NotApplicable => Verdict::Rejected(e.message),
        Err(e) => Verdict::Failed(e.message),
    }
}
