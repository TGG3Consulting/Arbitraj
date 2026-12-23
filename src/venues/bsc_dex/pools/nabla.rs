//! Файл: venues/bsc_dex/pools/nabla.rs
//! Что делает: решение 585 ч. 4 (проект newfam §5, суд: Nabla — вариант А) — Nabla (docs.nabla.fi, Arbitrum One):
//! общий контракт NablaPortal (dex.factory) и единственный NablaRouter (dex.pmm_pool); пара = два актива роутера
//! (Portal.getRouterAssets) — ссылка PoolRef::Multi { роутер, токены }.
//! • ask / listed — вопрос поиска пары (factory_ask.rs Q::Nabla): getRouterAssets(router) у Portal содержит оба токена;
//! • verify — то же на блоке + код Portal = dex.factory_runtime_hash + Router.oracleAdapter() = dex.oracle (суд, п. 3) +
//!   Router.poolByAsset(актив) ≠ 0 у обоих (факт 23.12.2026: WETH и USDC в списке Portal есть, а пулов у роутера нет —
//!   обмен откатывается ASSET_NOT_REGISTERED);
//! • load — свежесть цены у адаптера роутера (nabla_fresh.rs), затем лесенка ответов Portal.quoteSwapExactTokensForTokens
//!   (amountIn, [in, out], [router], [цена in, цена out]) — подпись развёрнутого Portal, 0x20995e88 (в docs — без цен,
//!   такой функции в коде нет); цены — getAssetPrice того же адаптера на том же блоке. Откат квотера — точки нет (пустая
//!   лесенка = «пустой пул», отлично от «цена устарела»). Обмен — модуль contracts/NablaModule.sol
//!   (Portal.swapExactTokensForTokens с пустым price update data: внешний API Nabla не делается — ответ владельца А).
//! Кто вызывает: factory_ask.rs (listed), verify_stable_u.rs (verify), load.rs (load).
//! От чего зависит: nami_batch.rs, node/rpc.rs, nabla_fresh.rs, oracle_fresh.rs (header), ladder_counter.rs, load_metric.rs, verify_woo.rs.
//! Настройки: dex.factory, dex.factory_runtime_hash, dex.pmm_pool, dex.oracle, dex.pmm_ladder_usd [DEX];
//! dex.oracle_fresh_margin_s [DEX].

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::Value;

use crate::core::types::{LadderPoint, PoolRef, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::{ctx::Ctx, node::rpc};
use super::super::tokens::Tokens;
use super::families::Family;
use super::nami_batch as batch;
use super::registry::Registry;
use super::verify::{Candidate, Verdict};
use super::{ladder_counter, load_metric};

alloy::sol! {
    interface INabla {
        function getRouterAssets(address router) external view returns (address[] memory);
        function quoteSwapExactTokensForTokens(uint256 amountIn, address[] calldata tokenPath, address[] calldata routerPath, uint256[] calldata tokenPrices) external view returns (uint256);
        function poolByAsset(address asset) external view returns (address);
        function oracleAdapter() external view returns (address);
    }
}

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
async fn market(ctx: &Ctx, f: &Family, router: Address, tokens: (Address, Address), at: &Value) -> GatewayResult<()> {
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
            let why = format!("Nabla: у роутера нет пула актива {asset:#x} (poolByAsset = 0) — обмен откатится ASSET_NOT_REGISTERED");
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
        Err(e) if e.code == ErrorCode::NotApplicable => Verdict::Rejected(e.message),
        Err(e) => Verdict::Failed(e.message),
    }
}

/// Что делает: состояние пары на блоке: проверка, свежесть, лесенка квотера Portal (см. шапку). Принимает: окружение,
/// монеты, реестр, вид, роутер, токены (по возрастанию), встречный, блок. Возвращает: OraclePmm. Ошибки: узел,
/// NotApplicable, NotConfigured, StaleData.
#[allow(clippy::too_many_arguments)]
pub(super) async fn load(
    ctx: &Ctx,
    tokens: &Tokens,
    reg: &Registry,
    f: &Family,
    router: Address,
    pool: (Address, Address),
    counter: Address,
    block: u64,
) -> GatewayResult<PoolState> {
    let generation = ctx.settings.generation();
    let (at, time) = super::oracle_fresh::header(ctx, &super::super::node::call::block_tag(block)).await?;
    market(ctx, f, router, pool, &at).await?;
    let coin = if counter == pool.0 { pool.1 } else { pool.0 };
    if let Some(stale) = super::nabla_fresh::check(ctx, f.id, pool, &at, time).await? {
        let mut state = load_metric::state(pool, coin, pool.0, None, Vec::new(), Vec::new());
        if let PoolState::OraclePmm(d) = &mut state {
            d.stale = Some(stale);
        }
        return Ok(state);
    }
    let (portal, price) = (ctx.dex_addr("dex.factory", f.id)?, super::nabla_fresh::prices(ctx, f.id, (counter, coin), &at).await?);
    let (buys, mut sells) = tokio::try_join!(
        ladder_counter::amounts(ctx, tokens, reg, f.id, counter),
        ladder_counter::amounts(ctx, tokens, reg, f.id, coin)
    )?;
    let bought = side(ctx, portal, router, [(counter, price.0), (coin, price.1)], &buys, &at).await?;
    sells.extend(bought.iter().map(|p| p.amount_out));
    sells.sort_unstable();
    sells.dedup();
    let sold = side(ctx, portal, router, [(coin, price.1), (counter, price.0)], &sells, &at).await?;
    if generation != ctx.settings.generation() {
        return Err(super::super::settings_epoch::moved(ctx));
    }
    let feasible = (!bought.is_empty() || !sold.is_empty()).then_some(0);
    Ok(load_metric::state(pool, coin, pool.0, feasible, bought, sold))
}

/// Что делает: точки одной стороны (path — вход и выход с ценами) — ответы квотера Portal пачкой; откат — точки нет.
/// Ошибки: узел, ответ не 32 байта.
async fn side(
    ctx: &Ctx,
    portal: Address,
    router: Address,
    path: [(Address, U256); 2],
    sizes: &[U256],
    at: &Value,
) -> GatewayResult<Vec<LadderPoint>> {
    if sizes.is_empty() { return Ok(Vec::new()); }
    let calls: Vec<_> = sizes
        .iter()
        .map(|&amount| {
            let q = INabla::quoteSwapExactTokensForTokensCall {
                amountIn: amount,
                tokenPath: path.map(|x| x.0).to_vec(),
                routerPath: vec![router],
                tokenPrices: path.map(|x| x.1).to_vec(),
            };
            batch::view(at, portal, q)
        })
        .collect();
    let mut out = Vec::new();
    for (&amount_in, row) in sizes.iter().zip(rpc::batch(ctx, &calls).await?) {
        let raw = match row {
            Ok(x) => x,
            Err(e) if e.code == ErrorCode::SwapReverted => continue,
            Err(e) => return Err(e),
        };
        let raw: Bytes = serde_json::from_str(raw.get())
            .map_err(|e| ctx.err(ErrorCode::BadResponse, e.to_string()))?;
        let amount_out = INabla::quoteSwapExactTokensForTokensCall::abi_decode_returns(&raw)
            .map_err(|e| ctx.err(ErrorCode::BadResponse, e.to_string()))?;
        if !amount_out.is_zero() {
            out.push(LadderPoint { amount_in, amount_out });
        }
    }
    Ok(out)
}
