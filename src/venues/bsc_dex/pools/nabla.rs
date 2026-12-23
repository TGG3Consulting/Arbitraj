//! Файл: venues/bsc_dex/pools/nabla.rs
//! Что делает: решение 585 ч. 4 (проект newfam §5, суд: Nabla — вариант А) — Nabla (docs.nabla.fi, Arbitrum One):
//! общий контракт NablaPortal (dex.factory) и единственный NablaRouter (dex.pmm_pool); пара = два актива роутера
//! (Portal.getRouterAssets) — ссылка PoolRef::Multi { роутер, токены }.
//! • ask / listed — вопрос поиска пары (factory_ask.rs Q::Nabla): getRouterAssets(router) у Portal содержит оба токена;
//! • verify — то же на блоке + код Portal = dex.factory_runtime_hash + Router.oracleAdapter() = dex.oracle (суд, п. 3) +
//!   Router.poolByAsset(актив) ≠ 0 у обоих (факт 23.12.2026: WETH и USDC в списке Portal есть, а пулов у роутера нет —
//!   обмен откатывается ASSET_NOT_REGISTERED);
//! Котировка — pools/nabla_load.rs; обмен — модуль contracts/NablaModule.sol (Portal.swapExactTokensForTokens с пустым
//! price update data: внешний API Nabla не делается — ответ владельца А).
//! Кто вызывает: factory_ask.rs (ask, listed), verify_stable_u.rs (verify), nabla_load.rs и oracle_read.rs (market).
//! От чего зависит: nami_batch.rs, solidly_classic_factory.rs (plain), verify_woo.rs (found).
//! Настройки: dex.factory, dex.factory_runtime_hash, dex.pmm_pool, dex.oracle [DEX].

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes};
use serde_json::Value;

use crate::core::types::PoolRef;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::ctx::Ctx;
use super::families::Family;
use super::nami_batch as batch;
use super::verify::{Candidate, Verdict};

alloy::sol! {
    interface INabla {
        function getRouterAssets(address router) external view returns (address[] memory);
        function poolByAsset(address asset) external view returns (address);
        function oracleAdapter() external view returns (address);
    }
}

/// Начало причины «актив без пула у роутера» — по ней DEX целиком получает «торгуемых пар нет» (nabla_idle.rs).
pub(super) const NO_POOL: &str = "Nabla: у роутера нет пула актива";

fn invalid(ctx: &Ctx) -> GatewayError { ctx.err(ErrorCode::NotApplicable, "Nabla: роутер, активы или код Portal не подтверждены на блоке") }

/// Что делает: оба токена — активы роутера в ответе getRouterAssets. Возвращает: да/нет или «ответ не по ABI».
pub(super) fn listed(out: &[u8], a: Address, b: Address) -> Result<bool, String> {
    let assets = INabla::getRouterAssetsCall::abi_decode_returns(out).map_err(|e| e.to_string())?;
    Ok(assets.contains(&a) && assets.contains(&b))
}

/// Данные вопроса Q::Nabla: getRouterAssets(router) у Portal. Ошибок нет.
pub(super) fn ask(router: Address) -> Bytes { INabla::getRouterAssetsCall { router }.abi_encode().into() }

/// Вопрос поиска пар (factory_calls.rs): роутер dex.pmm_pool, токены — по паре. Ошибки: текст заметки.
pub(super) fn question(ctx: &Ctx, f: &Family) -> Result<super::factory_ask::Q, String> {
    let router = ctx.dex_addr("dex.pmm_pool", f.id).map_err(|e| format!("{}: {}", f.id, e.message))?;
    Ok(super::factory_ask::Q::Nabla(router, Address::ZERO, Address::ZERO))
}

/// Ответ вопроса: оба токена — активы роутера → роутер, иначе пусто. Ошибки: ответ не по ABI.
pub(super) fn asked(out: &[u8], router: Address, a: Address, b: Address) -> Result<Vec<Address>, String> {
    Ok(if listed(out, a, b)? { vec![router] } else { Vec::new() })
}

/// Что делает: проверка пары на блоке (см. шапку). Ошибки: NotApplicable, NotConfigured, узел.
pub(super) async fn market(ctx: &Ctx, f: &Family, router: Address, tokens: (Address, Address), at: &Value) -> GatewayResult<()> {
    let portal = ctx.dex_addr("dex.factory", f.id)?;
    let hash = ctx.dex_text("dex.factory_runtime_hash", f.id)?.parse::<B256>().map_err(|_| invalid(ctx))?;
    if ctx.dex_addr("dex.pmm_pool", f.id)? != router {
        return Err(invalid(ctx));
    }
    let (ask, orc) = (INabla::getRouterAssetsCall { router }, INabla::oracleAdapterCall {});
    let (pa, pb) = (INabla::poolByAssetCall { asset: tokens.0 }, INabla::poolByAssetCall { asset: tokens.1 });
    let calls = [batch::view(at, portal, ask), batch::view(at, router, orc.clone()), batch::view(at, router, pa.clone()), batch::view(at, router, pb.clone())];
    let ((), [raw, o, ra, rb]) =
        tokio::try_join!(super::solidly_classic_factory::plain(ctx, portal, hash, at), batch::read(ctx, calls))?;
    if !listed(&raw, tokens.0, tokens.1).map_err(|_| invalid(ctx))? {
        return Err(invalid(ctx));
    }
    // Суд по критике реализации (п. 3): свежесть меряется у dex.oracle — он обязан быть оракулом роутера на том же блоке.
    let (have, want) = (batch::decode(&o, orc)?, ctx.dex_addr("dex.oracle", f.id)?);
    if have != want {
        let why = format!("Nabla: оракул роутера {have:#x} ≠ dex.oracle {want:#x} — свежесть цены не проверить, пул недостоверен");
        return Err(ctx.err(ErrorCode::NotApplicable, why));
    }
    for (asset, pool) in [(tokens.0, batch::decode(&ra, pa)?), (tokens.1, batch::decode(&rb, pb)?)] {
        if pool.is_zero() {
            let why = format!("{NO_POOL} {asset:#x} (poolByAsset = 0) — обмен откатится ASSET_NOT_REGISTERED");
            return Err(ctx.err(ErrorCode::NotApplicable, why));
        }
    }
    Ok(())
}

/// Что делает: проверка кандидата (найденный роутер пары). Возвращает: итог (отказ — с причиной). Ошибок нет.
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    let Ok(router) = c.pool.parse::<Address>() else {
        return Verdict::Rejected("Nabla: нужен адрес роутера".into());
    };
    let (token0, token1) = super::discover::sorted(c.coin, c.quote);
    let found = super::verify_woo::found(c, PoolRef::Multi { contract: router, token0, token1 });
    let result = async {
        let at = super::nami::block(ctx, "latest").await?;
        market(ctx, c.family, router, (token0, token1), &at).await
    }
    .await;
    match result {
        Ok(()) => Verdict::Taken(Box::new(found)),
        Err(e) if e.code == ErrorCode::NotApplicable => {
            if e.message.contains(NO_POOL) {
                super::nabla_idle::note(ctx, c.family.id, (token0, token1), Some(e.message.clone()));
            }
            Verdict::Rejected(e.message)
        }
        Err(e) => Verdict::Failed(e.message),
    }
}
