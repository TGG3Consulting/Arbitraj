//! Файл: venues/bsc_dex/quote/quoter_calls.rs
//! Что делает: данные вызова квотера своей DEX на точный вход и разбор ответа — одна точка для eth_call
//! (quote/quoter.rs) и для пробного обмена в симуляции (check/probe.rs).
//! V2 — Router.getAmountsOut; V3 — QuoterV2.quoteExactInputSingle; Infinity CL/Bin — CLQuoter/BinQuoter;
//! Uniswap V4 — V4Quoter (ключ пула, направление, сумма, hookData пустые); KyberSwap Elastic — свой QuoterV2
//! (tokenIn, tokenOut, amountIn, feeUnits, limitSqrtP; решение 81); Maverick V2 — MaverickV2Quoter.calculateSwap
//! (quote/quoter_maverick.rs, решение 122 F). V3 с dex.v3_registry_fee_method (решение 281) — fee квотера = ключ реестра.
//! Кто вызывает: quote/quoter.rs, quote/v2_pair_probe.rs (проба check/probe.rs через quote/probe_quote.rs), check/hooks_probe.rs.
//! От чего зависит: node/abi_dex.rs, pools/key.rs, pools/registry.rs, pools/registry_key.rs, ctx.rs, quote/virtual_quoter.rs (on —
//! текст ошибки видов «только виртуальный квотер», решение 388).
//! Настройки: dex.router (V2), dex.quoter (V3, V4), dex.v3_registry_fee_method (V3) [вид пула], dex.quoter_virtual [DEX].
//!
//! Сигнатуры — шапка node/abi_dex.rs (официальные интерфейсы Uniswap v2/v3, pancake-v3, infinity-periphery, v4-periphery).

use alloy::sol_types::SolCall;
use alloy_primitives::aliases::{I24, U24, U160};
use alloy_primitives::{Address, Bytes, U256};

use crate::core::types::{PoolKind, PoolRef, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::abi_dex::{
    IAeroMetaquoter, IAlgebraQuoterV2, IElasticQuoterV2, IInfinityQuoter, IQuoterV2,
    ISlipstreamQuoterV2, IV2Router, IV4Quoter,
};
use super::super::pools::abi_curve::IStableSwapV1;
use super::super::pools::abi_dodo::IDodoPool;
use super::super::pools::abi_nomi::INomiStablePair;
use super::super::pools::abi_saddle::ISaddleSwap;
use super::super::pools::abi_solidly::ISolidlyPool;
use super::super::pools::abi_stable_u::IPancakeStable;
use super::super::pools::abi_woo::IWooPP;
use super::super::pools::families::Proto;
use super::super::pools::key::PoolKey;
use super::super::pools::load_dodo::FEE_TRADER;
use super::super::pools::registry::Entry;
use super::super::pools::registry_key;

/// Адрес и данные вызова квотера. Ошибки: NotConfigured (адрес), NoRoute (сумма больше uint128 у V4), Internal (нет ключа).
pub fn request(
    ctx: &Ctx,
    e: &Entry,
    token_in: Address,
    amount: U256,
) -> GatewayResult<(Address, Bytes)> {
    if e.family.variant == super::super::pools::family_variant::Variant::BancorLegacy {
        return super::super::exec::bancor_legacy_plan::request(ctx, e, token_in, amount);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::YieldBasis {
        return super::super::pools::yield_basis_quotes::request(ctx, e, token_in, amount);
    }
    if let PoolState::BalancerV1(s) = &e.pool.state {
        let output = if token_in == e.pool.token0 {
            e.pool.token1
        } else {
            e.pool.token0
        };
        return super::super::pools::balancer_v1::request(ctx, s, token_in, output, amount, true);
    }
    if let PoolState::BancorV3(s) = &e.pool.state {
        return super::super::pools::bancor_v3::request(ctx, s, token_in, true, amount);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::UniswapV1 {
        return super::super::pools::uniswap_v1_quotes::request(ctx, e, token_in, amount);
    }
    if let Some(quoter) = super::market_selection::wallet_quoter(e.family.variant) {
        return (quoter.request)(ctx, e, token_in, amount);
    }
    if e.family.variant.umbrae() {
        return super::super::pools::umbrae_quotes::request(ctx, e, token_in, amount);
    }
    if let PoolState::DefiPlaza(s) = &e.pool.state {
        return super::super::pools::defiplaza::request(ctx, s, token_in, amount);
    }
    if let PoolState::Dagrow(s) = &e.pool.state {
        let output = if token_in == s.stable {
            s.dagr
        } else if token_in == s.dagr {
            s.stable
        } else {
            return Err(ctx.err(ErrorCode::NoRoute, "DAGrow: неизвестная валюта"));
        };
        return Ok((
            s.pool,
            super::super::pools::dagrow::ISsp::getAmountsOutCall {
                n: amount,
                path: vec![token_in, output],
                payer: s.payer,
            }
            .abi_encode()
            .into(),
        ));
    }
    if let PoolState::Bundles(book) = &e.pool.state {
        return super::super::pools::bundles::quote_request(ctx, e, book, token_in, amount);
    }
    if matches!(e.pool.state, PoolState::Antfarm(_)) {
        return super::super::pools::antfarm_probe::request(ctx, e);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::Temple {
        return super::super::pools::temple::request(ctx, e, token_in, amount);
    }
    if let Some(book) = super::market_selection::order_book_quoter(e.family.variant) {
        return (book.request)(ctx, e, token_in, amount);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::MintClub {
        return super::super::pools::mint_club::quote(ctx, e, token_in, amount);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::Virtuals {
        return super::super::pools::virtuals::quote(ctx, e, token_in, amount);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::BunnySwap {
        return super::super::pools::bunnyswap::quote(ctx, e, token_in, amount);
    }
    let token_out = if token_in == e.pool.token0 {
        e.pool.token1
    } else {
        e.pool.token0
    };
    if e.family.variant == super::super::pools::family_variant::Variant::Memebox
        || (e.family.variant == super::super::pools::family_variant::Variant::CandySwap
            && e.family.tradable)
    {
        if token_in != e.pool.token0 && token_in != e.pool.token1 {
            return Err(ctx.err(
                ErrorCode::InvalidAddress,
                "Вход в модуль отсутствует в паре",
            ));
        }
        return Ok((
            ctx.dex_addr("dex.router", e.family.id)?,
            super::super::pools::memebox::calldata(token_in, token_out, amount),
        ));
    }
    if matches!(
        e.family.variant,
        super::super::pools::family_variant::Variant::SupernovaIntegral
            | super::super::pools::family_variant::Variant::CypherIntegral
            | super::super::pools::family_variant::Variant::TheoremIntegral
    ) {
        return Err(ctx.err(
            ErrorCode::NotApplicable,
            "Supernova: требуется канонический customDeployer и отправитель котировки",
        ));
    }
    if e.family.variant.external_algebra_swap() {
        if token_in != e.pool.token0 && token_in != e.pool.token1 {
            return Err(ctx.err(ErrorCode::InvalidAddress, "Вход не входит в пару Nami"));
        }
        return Ok((
            ctx.dex_addr("dex.quoter", e.family.id)?,
            super::super::pools::nami::calldata(token_in, token_out, amount),
        ));
    }
    let zero_for_one = token_in == e.pool.token0;
    if let PoolState::EtherVista(state) = &e.pool.state {
        let debit = super::super::math::ethervista::credited(state, token_in, zero_for_one, amount)
            .ok_or_else(|| {
                ctx.err(
                    ErrorCode::NoRoute,
                    "EtherVista: вход не покрывает плату покупки",
                )
            })?;
        let quote = IV2Router::getAmountsOutCall {
            amountIn: debit,
            path: vec![token_in, token_out],
        };
        let pair = super::super::pools::abi_v2v3::IV2Factory::getPairCall {
            tokenA: e.pool.token0,
            tokenB: e.pool.token1,
        };
        return super::super::pools::base_native_v3::bound(
            ctx,
            e,
            ctx.dex_addr("dex.quoter", e.family.id)?,
            pair.abi_encode().into(),
            quote.abi_encode().into(),
        );
    }
    if super::oasis_pricing::is_oasis(e) {
        use super::super::exec::oasis_direct::{IOasisRouter, chosen};
        let (user, rebate, _) = chosen(e).unwrap_or((Address::ZERO, false, false));
        let call = IOasisRouter::getAmountsOutCall {
            amountIn: amount,
            path: vec![token_in, token_out],
            useRebate: rebate,
            user,
        };
        let registry = super::super::pools::abi_v2v3::IV2Factory::getPairCall {
            tokenA: e.pool.token0,
            tokenB: e.pool.token1,
        };
        return super::super::pools::base_native_v3::bound(
            ctx,
            e,
            ctx.dex_addr("dex.quoter", e.family.id)?,
            registry.abi_encode().into(),
            call.abi_encode().into(),
        );
    }
    if e.family.variant.frax_twamm() {
        let q = super::super::pools::fraxswap::IFrax::getAmountsOutWithTwammCall {
            amountIn: amount,
            path: vec![token_in, token_out],
        };
        return Ok((
            ctx.dex_addr("dex.quoter", e.family.id)?,
            Bytes::from(q.abi_encode()),
        ));
    }
    if e.family.variant == super::super::pools::family_variant::Variant::SolidlyCl {
        let pool = e
            .pool
            .reference
            .own_contract()
            .ok_or_else(|| ctx.err(ErrorCode::Internal, "Solidly V3: нет адреса пула"))?;
        let data = super::super::pools::solidly_v3::quote_data(zero_for_one, amount)
            .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "Solidly V3: сумма вне диапазона int256"))?;
        return Ok((pool, data));
    }
    // Maverick V2 (решение 122 F): MaverickV2Quoter.calculateSwap (quote/quoter_maverick.rs).
    if e.family.proto == Proto::Maverick {
        return super::quoter_maverick::request(ctx, e, token_in, amount);
    }
    // Только виртуальный квотер (решения 188, 285, 286, 288): Algebra Integral (официальный квотер Integral в код не
    // подключён), Metric OMM (квотера в SDK для BSC нет — quoteMetric), iZiSwap / Biswap V3 (официальный квотер не
    // подключён — quoteIzi), SmarDex (квотера пары нет — quoteSmardex). Вызывающие при dex.quoter_virtual = да идут в
    // quote/virtual_quoter.rs (quoter.rs out_at) или quote/probe_quote.rs (проба налогов, решение 388) — сюда не доходят.
    if let Some(what) = virtual_only(e.family.proto) {
        return Err(virtual_missing(ctx, e, what));
    }
    // Решение 484: Wombat — сам пул quotePotentialSwap (quoter_wombat.rs).
    if e.family.proto == Proto::Wombat {
        return super::quoter_wombat::request(ctx, e, token_in, amount);
    }
    // KyberSwap Classic DMM (решение 287): квотер — DMMRouter02.getAmountsOut по пути из одного пула (quoter_dmm.rs).
    if e.family.proto == Proto::KyberDmm {
        return super::quoter_dmm::request(ctx, e, token_in, amount);
    }
    // Balancer V2 (решение 289): квотер — само хранилище, Vault.queryBatchSwap через eth_call (quoter_balancer.rs).
    if e.family.proto == Proto::BalancerV2 {
        return super::quoter_balancer::request(ctx, e, token_in, amount);
    }
    // Balancer V3 (решение 441): квотер — Router V3 querySwapSingleTokenExactIn (quoter_balancer_v3.rs).
    if e.family.proto == Proto::BalancerV3 {
        return super::quoter_balancer_v3::request(ctx, e, token_in, amount);
    }
    // Liquidity Book V2.1 (решение 290): квотер — сам пул, getSwapOut через eth_call (quoter_lb.rs).
    if matches!(e.family.proto, Proto::LbV21 | Proto::LbV22) {
        return super::quoter_lb::request(ctx, e, token_in, amount);
    }
    // Fluid DEX T1 (решение 440): квотер — резолвер FluidDexReservesResolver.estimateSwapIn (quoter_fluid.rs).
    if e.family.proto == Proto::FluidT1 {
        return super::quoter_fluid::request(ctx, e, token_in, amount);
    }
    // Скважина Basin (решение 485): квотер — сама скважина, getSwapOut (quoter_basin.rs).
    if e.family.proto == Proto::BasinWell {
        return super::quoter_basin::request(ctx, e, token_in, amount);
    }
    // Shell Protocol Proteus (решение 486): квотер — реализация пула swapGivenInputAmount + decimals выхода пачкой
    // Multicall3 (quoter_shell.rs).
    if e.family.proto == Proto::ShellProteus {
        return super::quoter_shell::request(ctx, e, token_in, amount);
    }
    // Crypto-пулы Curve (решения 442, 453; NG и v1): квотер — сам пул, get_dy(uint256, …) (quoter_crypto.rs).
    if e.family.proto.is_curve_crypto() {
        return super::quoter_crypto::request(ctx, e, token_in, amount);
    }
    // Liquidity Book v2.0 (решение 445): квотер — LBRouter v2.0 getSwapOut(пара, вход, swapForY) (quoter_lb20.rs).
    if e.family.proto == Proto::LbV20 {
        return super::quoter_lb20::request(ctx, e, token_in, amount);
    }
    // Ekubo (решение 447): квотер — Router.quote MEVCaptureRouter (dex.quoter), quoter_ekubo.rs.
    if e.family.variant == super::super::pools::family_variant::Variant::EkuboV2 {
        let order = super::super::pools::ekubo_v2::order(e, token_in, amount)
            .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "Неполный ключ или размер Ekubo V2"))?;
        return Ok((ctx.dex_addr("dex.quoter", e.family.id)?, order.quote()));
    }
    if e.family.proto == Proto::Ekubo {
        return super::quoter_ekubo::request(ctx, e, token_in, amount);
    }
    let big = || ctx.err(ErrorCode::NoRoute, "сумма больше uint128");
    // DODO PMM (решение 86b): квотер — сам пул (querySellBase/querySellQuote; отдельного квотера нет). Сверка
    // идёт тем же трейдером FEE_TRADER, что и чтение комиссии getUserFeeRate (load_dodo.rs) — выход включает
    // те же lp/mt комиссии, что и наш локальный net_after_fees. Направление: отдаём базовую монету →
    // querySellBase, иначе querySellQuote. DVMTrader/DPPTrader/DSPTrader (DODOEX/contractV2, решение 23).
    if e.family.proto.is_dodo() {
        let PoolRef::Contract(pool) = e.pool.reference else {
            return Err(ctx.err(ErrorCode::Internal, "ссылка на пул DODO не того вида"));
        };
        let PoolState::Pmm(d) = &e.pool.state else {
            return Err(ctx.err(ErrorCode::Internal, "состояние пула DODO не Pmm"));
        };
        let base = if d.base_is_token0 {
            e.pool.token0
        } else {
            e.pool.token1
        };
        let data = if token_in == base {
            IDodoPool::querySellBaseCall {
                trader: FEE_TRADER,
                payBaseAmount: amount,
            }
            .abi_encode()
        } else {
            IDodoPool::querySellQuoteCall {
                trader: FEE_TRADER,
                payQuoteAmount: amount,
            }
            .abi_encode()
        };
        return Ok((pool, Bytes::from(data)));
    }
    // StableSwap (Ellipsis; решение 122 F): квотер — сам пул get_dy(i, j, dx) (StableSwap.vy L405-L416; индексы
    // монет пары — из состояния). При rates ≠ 1e18 get_dy округляет комиссию иначе, чем exchange (math/stableswap_v1).
    // Infinity Stable (решение «122 (Infinity Stable, ответы)»): ОСНОВНОЙ квотер — CLQuoter Infinity (dex.quoter) с ключом
    // пула (ветка PoolKey::Infinity ниже: настоящий swap с крючком); get_dy крючка — дополнительный (quote/quoter_extra.rs).
    // Curve StableSwap-NG (решение 275): тоже сам пул get_dy(int128, int128, dx) (CurveStableSwapNG.vy L1702).
    if matches!(e.family.proto, Proto::CurveStable | Proto::CurveNg) {
        // Решение 295: и пара многомонетного пула (PoolRef::Multi) — квотер тот же контракт, индексы — из состояния пары.
        let Some(pool) = e.pool.reference.own_contract() else {
            return Err(ctx.err(ErrorCode::Internal, "ссылка на пул StableSwap не того вида"));
        };
        let PoolState::StableSwap(d) = &e.pool.state else {
            return Err(ctx.err(
                ErrorCode::Internal,
                "состояние пула StableSwap не того вида",
            ));
        };
        let (i, j) = if zero_for_one {
            (d.i0, d.i1)
        } else {
            (d.i1, d.i0)
        };
        let data = IStableSwapV1::get_dyCall {
            i: i as i128,
            j: j as i128,
            dx: amount,
        }
        .abi_encode();
        return Ok((pool, Bytes::from(data)));
    }
    // Nomiswap Stable (решение 284): квотер — сама пара getAmountOut(address tokenIn, uint256 amountIn)
    // (NomiswapStablePair.sol L251, Sourcify 56/0x1e40…60f1; ответ — одно слово, разбор decode — как у StableSwap).
    if e.family.proto == Proto::NomiStable {
        let PoolRef::Contract(pool) = e.pool.reference else {
            return Err(ctx.err(
                ErrorCode::Internal,
                "ссылка на пару Nomiswap Stable не того вида",
            ));
        };
        let data = INomiStablePair::getAmountOutCall {
            tokenIn: token_in,
            amountIn: amount,
        }
        .abi_encode();
        return Ok((pool, Bytes::from(data)));
    }
    // Решение 122 F, 3: PancakeSwap / Lista StableSwap — сам пул get_dy(uint256 i, uint256 j, dx) (Lista — с комиссией,
    // без проверки цены: её делает exchange); Saddle — сам пул calculateSwap(uint8, uint8, dx); WooFi — общий
    // контракт query(fromToken, toToken, amount) (IWooPPV2.sol L91). Ссылки — abi_stable_u.rs, abi_saddle.rs, abi_woo.rs.
    if matches!(
        e.family.proto,
        Proto::PancakeStable | Proto::ListaStable | Proto::SaddleStable
    ) {
        // Решение 295: и пара многомонетного пула (PoolRef::Multi; у Lista её не бывает — вид не многомонетный).
        let Some(pool) = e.pool.reference.own_contract() else {
            return Err(ctx.err(ErrorCode::Internal, "ссылка на пул StableSwap не того вида"));
        };
        let PoolState::StableSwap(d) = &e.pool.state else {
            return Err(ctx.err(
                ErrorCode::Internal,
                "состояние пула StableSwap не того вида",
            ));
        };
        let (i, j) = if zero_for_one {
            (d.i0, d.i1)
        } else {
            (d.i1, d.i0)
        };
        let data = if e.family.proto == Proto::SaddleStable {
            ISaddleSwap::calculateSwapCall {
                tokenIndexFrom: i,
                tokenIndexTo: j,
                dx: amount,
            }
            .abi_encode()
        } else {
            IPancakeStable::get_dyCall {
                i: U256::from(i),
                j: U256::from(j),
                dx: amount,
            }
            .abi_encode()
        };
        return Ok((pool, Bytes::from(data)));
    }
    if e.family.proto == Proto::WooPP {
        let PoolRef::Member { contract, .. } = e.pool.reference else {
            return Err(ctx.err(ErrorCode::Internal, "ссылка на пару WooFi не того вида"));
        };
        let (from, to) = if zero_for_one {
            (e.pool.token0, e.pool.token1)
        } else {
            (e.pool.token1, e.pool.token0)
        };
        let data = IWooPP::queryCall {
            fromToken: from,
            toToken: to,
            fromAmount: amount,
        }
        .abi_encode();
        return Ok((contract, Bytes::from(data)));
    }
    // KyberSwap Elastic (решение 81): свой QuoterV2.quoteExactInputSingle(tokenIn, tokenOut, amountIn, feeUnits,
    // limitSqrtP) — вид ядра Cl без ключа, отдельная ветка по протоколу.
    if e.family.proto == Proto::KyberElastic {
        let fee = U24::from(
            e.pool
                .fee_pips
                .ok_or_else(|| ctx.err(ErrorCode::Internal, "у пула Elastic нет feeUnits"))?,
        );
        let p = IElasticQuoterV2::QuoteExactInputSingleParams {
            tokenIn: token_in,
            tokenOut: token_out,
            amountIn: amount,
            feeUnits: fee,
            limitSqrtP: U160::ZERO,
        };
        return Ok((
            ctx.dex_addr("dex.quoter", e.family.id)?,
            Bytes::from(IElasticQuoterV2::quoteExactInputSingleCall { params: p }.abi_encode()),
        ));
    }
    // Algebra (THENA Fusion, решения 80, 81): свой QuoterV2.quoteExactInputSingle(tokenIn, tokenOut, amountIn,
    // limitSqrtPrice) БЕЗ параметра fee — комиссия у Algebra динамическая (globalState.fee). Вид ядра Cl без ключа,
    // отдельная ветка по протоколу (@cryptoalgebra/v1.9-periphery, решение 23).
    if e.family.proto == Proto::Algebra {
        let p = IAlgebraQuoterV2::QuoteExactInputSingleParams {
            tokenIn: token_in,
            tokenOut: token_out,
            amountIn: amount,
            limitSqrtPrice: U160::ZERO,
        };
        return Ok((
            ctx.dex_addr("dex.quoter", e.family.id)?,
            Bytes::from(IAlgebraQuoterV2::quoteExactInputSingleCall { params: p }.abi_encode()),
        ));
    }
    // Solidly (Topaz v2, THENA V1; решения 80, 85): квотер — сам пул (getAmountOut(amountIn, tokenIn); отдельного
    // квотера нет). Пул применяет комиссию getFee(pool, stable) внутри — тот же fee, что наш локальный расчёт берёт из
    // состояния. Pool.getAmountOut (velodrome-finance Pool.sol, решение 23). Решение 443: пара Camelot V2 — тот же
    // getAmountOut(uint256, address) (CamelotPair Pair.sol L372, abi_camelot.rs), комиссия — входа этого направления.
    if e.family.proto.is_solidly() || matches!(e.family.proto, Proto::CamelotV2 | Proto::AeroBasic)
    {
        let PoolRef::Contract(pool) = e.pool.reference else {
            return Err(ctx.err(ErrorCode::Internal, "ссылка на пул Solidly не того вида"));
        };
        let data = ISolidlyPool::getAmountOutCall {
            amountIn: amount,
            tokenIn: token_in,
        }
        .abi_encode();
        return Ok((pool, Bytes::from(data)));
    }
    // Slipstream (Topaz v3; решения 80, 85): свой QuoterV2.quoteExactInputSingle(tokenIn, tokenOut, amountIn,
    // int24 tickSpacing, sqrtPriceLimitX96) — ключ пула tickSpacing (а не uint24 fee как у Uniswap V3 QuoterV2); сам
    // квотер читает комиссию fee() пула (решение 73; velodrome-finance/slipstream). Вид ядра — V3, ветка по протоколу.
    if e.family.variant == super::super::pools::family_variant::Variant::SlipstreamAeroMetaquoter {
        let PoolRef::Contract(pool) = e.pool.reference else {
            return Err(ctx.err(ErrorCode::Internal, "У пула Aero Slipstream нет адреса"));
        };
        let query = IAeroMetaquoter::quoteExactInputSingleV3Call {
            pool,
            tokenIn: token_in,
            amountIn: amount,
            sqrtPriceLimitX96: U160::ZERO,
        };
        return Ok((
            ctx.dex_addr("dex.quoter", e.family.id)?,
            Bytes::from(query.abi_encode()),
        ));
    }
    if e.family.proto == Proto::Slipstream {
        let spacing = e
            .pool
            .tick_spacing
            .ok_or_else(|| ctx.err(ErrorCode::Internal, "у пула Slipstream нет tickSpacing"))?;
        let p = ISlipstreamQuoterV2::QuoteExactInputSingleParams {
            tokenIn: token_in,
            tokenOut: token_out,
            amountIn: amount,
            tickSpacing: I24::try_from(spacing)
                .map_err(|_| ctx.err(ErrorCode::Internal, "tickSpacing вне int24"))?,
            sqrtPriceLimitX96: U160::ZERO,
        };
        return Ok((
            ctx.dex_addr("dex.quoter", e.family.id)?,
            Bytes::from(ISlipstreamQuoterV2::quoteExactInputSingleCall { params: p }.abi_encode()),
        ));
    }
    let data = match (e.pool.kind, &e.key) {
        (PoolKind::V2, _) => {
            let path = if e.family.variant == super::super::pools::family_variant::Variant::RingFew
            {
                super::super::pools::ring::active(ctx, e.family.id)?
                    .path(token_in, token_out)
                    .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "Ring: отсутствует путь Few"))?
                    .to_vec()
            } else {
                vec![token_in, token_out]
            };
            let priced = if let PoolState::Empire(state) = &e.pool.state {
                state
                    .credit(token_in == e.pool.token0, amount)
                    .filter(|v| !v.is_zero())
                    .ok_or_else(|| {
                        ctx.err(
                            ErrorCode::NoRoute,
                            "Empire: собственный вход не покрывает дефицит",
                        )
                    })?
            } else {
                amount
            };
            let c = IV2Router::getAmountsOutCall {
                amountIn: priced,
                path,
            };
            let router = super::super::pools::deltaswap::router(ctx, e)?;
            if e.family.variant.registered_v2_router() {
                let registry = super::super::pools::abi_v2v3::IV2Factory::getPairCall {
                    tokenA: e.pool.token0,
                    tokenB: e.pool.token1,
                };
                return super::super::pools::base_native_v3::bound(
                    ctx,
                    e,
                    router,
                    registry.abi_encode().into(),
                    c.abi_encode().into(),
                );
            }
            return Ok((router, c.abi_encode().into()));
        }
        (PoolKind::V3, _) => {
            // QuoterV2 ищет пул через фабрику по параметру fee: обычно это fee_pips пула; у DEX с
            // dex.v3_registry_fee_method (решение 281, SquadSwap V3) — ключ реестра (defaultFee), иначе квотер откатится.
            let set = registry_key::method(ctx, e.family).is_some();
            let key = match e.pool.reference {
                PoolRef::Contract(a) => registry_key::get(ctx.place.id, a),
                _ => None,
            };
            let fee = U24::from(
                registry_key::quoter_fee(set, key, e.pool.fee_pips)
                    .map_err(|w| ctx.err(ErrorCode::Internal, w))?,
            );
            let p = IQuoterV2::QuoteExactInputSingleParams {
                tokenIn: token_in,
                tokenOut: token_out,
                amountIn: amount,
                fee,
                sqrtPriceLimitX96: U160::ZERO,
            };
            if e.family.variant.factory_quoter() {
                let (target, mixed) =
                    super::super::pools::base_native_v3::mixed_quoter(ctx, e.family)?;
                let call = if e.family.variant.shiba_v2() {
                    super::super::node::abi_dex::IQuoterV1::quoteExactInputSingleCall {
                        tokenIn: token_in,
                        tokenOut: token_out,
                        fee,
                        amountIn: amount,
                        sqrtPriceLimitX96: U160::ZERO,
                    }
                    .abi_encode()
                } else if mixed {
                    super::super::node::abi_dex::IThroneQuoter::quoteExactInputSingleV3Call {
                        params: p,
                    }
                    .abi_encode()
                } else {
                    IQuoterV2::quoteExactInputSingleCall { params: p }.abi_encode()
                };
                return super::super::pools::base_native_v3::request(
                    ctx,
                    e,
                    target,
                    fee,
                    Bytes::from(call),
                );
            }
            IQuoterV2::quoteExactInputSingleCall { params: p }.abi_encode()
        }
        (_, Some(PoolKey::Infinity(k))) => {
            let key = IInfinityQuoter::PoolKey {
                currency0: k.currency0,
                currency1: k.currency1,
                hooks: k.hooks,
                poolManager: k.manager,
                fee: U24::from(k.fee),
                parameters: k.parameters,
            };
            let p = IInfinityQuoter::QuoteExactSingleParams {
                poolKey: key,
                zeroForOne: zero_for_one,
                exactAmount: amount.try_into().map_err(|_| big())?,
                hookData: Bytes::new(),
            };
            IInfinityQuoter::quoteExactInputSingleCall { params: p }.abi_encode()
        }
        (_, Some(PoolKey::Uniswap(k))) => {
            let spacing = k.tick_spacing;
            let key = IV4Quoter::PoolKey {
                currency0: k.currency0,
                currency1: k.currency1,
                fee: U24::from(k.fee),
                tickSpacing: spacing,
                hooks: k.hooks,
            };
            let p = IV4Quoter::QuoteExactSingleParams {
                poolKey: key,
                zeroForOne: zero_for_one,
                exactAmount: amount.try_into().map_err(|_| big())?,
                hookData: Bytes::new(),
            };
            IV4Quoter::quoteExactInputSingleCall { params: p }.abi_encode()
        }
        _ => {
            return Err(ctx.err(
                ErrorCode::Internal,
                format!("{}: у пула V4 нет ключа", e.family.title),
            ));
        }
    };
    Ok((ctx.dex_addr("dex.quoter", e.family.id)?, Bytes::from(data)))
}

/// Выход из ответа квотера. None — ответ не по ABI.
pub fn decode_input(e: &Entry, out: &[u8], token_in: Address, amount: U256) -> Option<U256> {
    if e.family.variant == super::super::pools::family_variant::Variant::MaverickTwoRouter {
        return super::quoter_maverick::full(out, amount);
    }
    if matches!(
        e.family.variant,
        super::super::pools::family_variant::Variant::BancorLegacy
            | super::super::pools::family_variant::Variant::YieldBasis
    ) {
        return (out.len() == 32)
            .then(|| U256::from_be_slice(out))
            .filter(|q| !q.is_zero());
    }
    if let PoolState::BalancerV1(s) = &e.pool.state {
        let output = if token_in == e.pool.token0 {
            e.pool.token1
        } else {
            e.pool.token0
        };
        return super::super::pools::balancer_v1::checked_quote(
            s,
            [token_in, output],
            amount,
            true,
            out,
        );
    }
    if matches!(e.pool.state, PoolState::BancorV3(_)) {
        return super::super::pools::bancor_v3::decode(out);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::UniswapV1 {
        return super::super::pools::uniswap_v1_quotes::decode(e, out, token_in, amount);
    }
    if e.family.variant.umbrae() {
        return super::super::pools::umbrae_quotes::payout(e.family.variant, out, amount);
    }
    if let PoolState::DefiPlaza(s) = &e.pool.state {
        return (out.len() == 32)
            .then(|| U256::from_be_slice(out))
            .filter(|q| {
                s.swap(token_in, true, amount)
                    .is_some_and(|v| v.amount_out == *q)
            });
    }
    if let PoolState::Dagrow(_) = &e.pool.state {
        let values =
            super::super::pools::dagrow::ISsp::getAmountsOutCall::abi_decode_returns(out).ok()?;
        let [paid, got] = values.as_slice() else {
            return None;
        };
        return (*paid == amount && !got.is_zero()).then_some(*got);
    }
    if let PoolState::Bundles(book) = &e.pool.state {
        return super::super::pools::bundles::quote_result(book, out, amount);
    }
    if let PoolState::Antfarm(book) = &e.pool.state {
        return super::super::pools::antfarm_probe::expected(book, out, token_in, amount);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::Temple {
        return super::super::pools::temple::payout(e, token_in, amount, out);
    }
    if let Some(book) = super::market_selection::order_book_quoter(e.family.variant) {
        return (book.payout)(e, token_in, amount, out);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::MintClub {
        return super::super::pools::mint_club::payout(e, token_in, amount, out);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::Virtuals {
        return super::super::pools::virtuals::decode(e, out, token_in);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::EkuboV2 {
        return super::super::pools::ekubo_v2::order(e, token_in, amount)?.payout(out);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::ElasticV5 {
        let r = IElasticQuoterV2::quoteExactInputSingleCall::abi_decode_returns(out).ok()?;
        return (r.usedAmount == amount).then_some(r.returnedAmount);
    }
    if matches!(
        e.family.variant,
        super::super::pools::family_variant::Variant::KewlV2
            | super::super::pools::family_variant::Variant::Gemswap
    ) {
        let values = IV2Router::getAmountsOutCall::abi_decode_returns(out).ok()?;
        return match values.as_slice() {
            [input, output] if *input == amount => Some(*output),
            _ => None,
        };
    }
    if let PoolState::EtherVista(state) = &e.pool.state {
        let expected_input = super::super::math::ethervista::credited(
            state,
            token_in,
            token_in == e.pool.token0,
            amount,
        )?;
        let data = super::super::pools::base_native_v3::checked_data(
            e.pool.reference.own_contract()?,
            out,
        )
        .ok()?;
        let amounts = IV2Router::getAmountsOutCall::abi_decode_returns(&data).ok()?;
        return match amounts.as_slice() {
            [input, gross] if *input == expected_input => {
                super::super::math::ethervista::wallet_output(state, token_in, *gross)
            }
            _ => None,
        };
    }
    if e.family.variant.registered_v2_router() || super::oasis_pricing::is_oasis(e) {
        let PoolRef::Contract(pool) = e.pool.reference else {
            return None;
        };
        let data = super::super::pools::base_native_v3::checked_data(pool, out).ok()?;
        let amounts = IV2Router::getAmountsOutCall::abi_decode_returns(&data).ok()?;
        let priced = if let PoolState::Empire(state) = &e.pool.state {
            state.credit(token_in == e.pool.token0, amount)?
        } else {
            amount
        };
        return match amounts.as_slice() {
            [input, output] if *input == priced => Some(*output),
            _ => None,
        };
    }
    if e.family.variant == super::super::pools::family_variant::Variant::SolidlyCl {
        return super::super::pools::solidly_v3::quote_output(
            out,
            token_in == e.pool.token0,
            amount,
        );
    }
    decode(e, out)
}

pub fn decode(e: &Entry, out: &[u8]) -> Option<U256> {
    if let Some(quoter) = super::market_selection::wallet_quoter(e.family.variant) {
        return (quoter.payout)(out);
    }
    if e.family.variant.umbrae() {
        return None;
    }
    if e.family.variant == super::super::pools::family_variant::Variant::BunnySwap {
        return super::super::pools::bunnyswap::decode(e, out);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::Memebox
        || (e.family.variant == super::super::pools::family_variant::Variant::CandySwap
            && e.family.tradable)
    {
        return super::super::pools::memebox::decode(out);
    }
    if matches!(&e.pool.state, PoolState::EtherVista(_)) {
        // Без направления нельзя определить, с какой стороны фиксированная плата в ETH.
        return None;
    }
    if e.family.variant.registered_v2_router() || super::oasis_pricing::is_oasis(e) {
        let PoolRef::Contract(pool) = e.pool.reference else {
            return None;
        };
        let data = super::super::pools::base_native_v3::checked_data(pool, out).ok()?;
        let amounts = IV2Router::getAmountsOutCall::abi_decode_returns(&data).ok()?;
        return match amounts.as_slice() {
            [_, output] => Some(*output),
            _ => None,
        };
    }
    if e.family.variant.external_algebra_swap() {
        return super::super::pools::nami::decoded(out);
    }
    if e.family.variant.factory_quoter() {
        let PoolRef::Contract(pool) = e.pool.reference else {
            return None;
        };
        if e.family.variant.shiba_v2() {
            let answer = super::super::pools::base_native_v3::checked_data(pool, out).ok()?;
            if answer.len() != 32 {
                return None;
            }
            return super::super::node::abi_dex::IQuoterV1::quoteExactInputSingleCall::abi_decode_returns(&answer).ok();
        }
        return super::super::pools::base_native_v3::checked(pool, out).ok();
    }
    if e.family.variant == super::super::pools::family_variant::Variant::SolidlyCl {
        // Для quoteSwap обязательны направление и заявленный вход. См. decode_input.
        return None;
    }
    // DODO PMM (решение 86b): querySellBase/querySellQuote возвращают первым словом выход после комиссий
    // (DVM — 2 значения, DPP/DSP — 4; первое всегда receive*Amount). Читаем первое слово, число значений не важно.
    if e.family.proto.is_dodo() {
        return (out.len() >= 32).then(|| U256::from_be_slice(&out[..32]));
    }
    if e.family.proto == Proto::KyberElastic {
        return IElasticQuoterV2::quoteExactInputSingleCall::abi_decode_returns(out)
            .ok()
            .map(|r| r.returnedAmount);
    }
    // Algebra (THENA Fusion): первое возвращаемое значение — amountOut.
    if e.family.proto == Proto::Algebra {
        return IAlgebraQuoterV2::quoteExactInputSingleCall::abi_decode_returns(out)
            .ok()
            .map(|r| r.amountOut);
    }
    // Solidly (Topaz v2, THENA V1) и Camelot V2 (решение 443): getAmountOut — один uint256, выход после комиссии пары.
    if e.family.proto.is_solidly() || matches!(e.family.proto, Proto::CamelotV2 | Proto::AeroBasic)
    {
        return ISolidlyPool::getAmountOutCall::abi_decode_returns(out).ok();
    }
    if e.family.proto == Proto::Maverick {
        return super::quoter_maverick::decode(out);
    }
    if e.family.proto == Proto::KyberDmm {
        return super::quoter_dmm::decode(out);
    }
    if e.family.proto == Proto::Wombat {
        return super::quoter_wombat::decode(out);
    }
    if e.family.proto == Proto::BalancerV2 {
        return super::quoter_balancer::decode(out);
    }
    if e.family.proto == Proto::BalancerV3 {
        return super::quoter_balancer_v3::decode(e, out);
    }
    if matches!(e.family.proto, Proto::LbV21 | Proto::LbV22) {
        return super::quoter_lb::decode(out);
    }
    if e.family.proto == Proto::FluidT1 {
        return super::quoter_fluid::decode(out);
    }
    if e.family.proto == Proto::BasinWell {
        return super::quoter_basin::decode(out);
    }
    if e.family.proto == Proto::ShellProteus {
        return super::quoter_shell::decode(e, out);
    }
    if e.family.proto.is_curve_crypto() {
        return super::quoter_crypto::decode(out);
    }
    if e.family.proto == Proto::LbV20 {
        return super::quoter_lb20::decode(out);
    }
    if e.family.variant == super::super::pools::family_variant::Variant::EkuboV2 {
        return None;
    }
    if e.family.proto == Proto::Ekubo {
        return super::quoter_ekubo::decode(out);
    }
    // Infinity Stable: основной квотер — CLQuoter (amountOut, gasEstimate), как у Infinity CL (ветка PoolKey ниже).
    // StableSwap (остальные шаблоны) и WooFi query: один uint256 — выход после комиссии (одно слово — разбор одинаков).
    if (e.family.proto.is_stable() && e.family.proto != Proto::InfinityStable)
        || e.family.proto == Proto::WooPP
    {
        return IStableSwapV1::get_dyCall::abi_decode_returns(out).ok();
    }
    // Slipstream (Topaz v3): первое возвращаемое значение — amountOut (как Uni V3 QuoterV2).
    if e.family.variant == super::super::pools::family_variant::Variant::SlipstreamAeroMetaquoter {
        return IAeroMetaquoter::quoteExactInputSingleV3Call::abi_decode_returns(out)
            .ok()
            .map(|r| r.amountOut);
    }
    if e.family.proto == Proto::Slipstream {
        return ISlipstreamQuoterV2::quoteExactInputSingleCall::abi_decode_returns(out)
            .ok()
            .map(|r| r.amountOut);
    }
    match (e.pool.kind, &e.key) {
        (PoolKind::V2, _) => IV2Router::getAmountsOutCall::abi_decode_returns(out)
            .ok()?
            .last()
            .copied(),
        (PoolKind::V3, _) => IQuoterV2::quoteExactInputSingleCall::abi_decode_returns(out)
            .ok()
            .map(|r| r.amountOut),
        (_, Some(PoolKey::Infinity(_))) => {
            IInfinityQuoter::quoteExactInputSingleCall::abi_decode_returns(out)
                .ok()
                .map(|r| r.amountOut)
        }
        (_, Some(PoolKey::Uniswap(_))) => {
            IV4Quoter::quoteExactInputSingleCall::abi_decode_returns(out)
                .ok()
                .map(|r| r.amountOut)
        }
        _ => None,
    }
}

/// Вид «только виртуальный квотер» (своего квотера в коде нет): название для текста ошибки. None — у вида свой
/// квотер. Ошибок нет.
fn virtual_only(p: Proto) -> Option<&'static str> {
    match p {
        Proto::AlgebraIntegral => Some("Algebra Integral"),
        Proto::AlgebraDirFee => Some("Algebra V1.9 с направленными комиссиями"),
        Proto::MetricOmm => Some("Metric"),
        // Proto::is_izi (pools/families.rs) — ровно IziSwap и BiswapV3.
        p if p.is_izi() => Some("iZiSwap / Biswap V3"),
        Proto::Smardex => Some("SmarDex"),
        _ => None,
    }
}

/// Ошибка «квотера вида нет»: dex.quoter_virtual у DEX не «да» — «не задана настройка» с её именем (как раньше);
/// уже «да» — Internal без совета задать заданное (решение 388: вызывающий прошёл мимо виртуального квотера — ошибка
/// кода, её место — в тексте). Принимает: окружение, пул, название вида. Возвращает: ошибку. Ошибок иных нет.
fn virtual_missing(ctx: &Ctx, e: &Entry, what: &str) -> GatewayError {
    let t = e.family.title;
    if super::virtual_quoter::on(ctx, e.family.id, e.family.proto) {
        return ctx.err(
            ErrorCode::Internal,
            format!(
                "{t}: {what} сверяется только виртуальным квотером; dex.quoter_virtual = да уже задан, но этот вызов \
                 прошёл мимо него (ошибка кода: нужен quote/virtual_quoter.rs или quote/probe_quote.rs)"
            ),
        );
    }
    ctx.not_set(
        "dex.quoter_virtual",
        format!(
            "{t}: {what} сверяется только виртуальным квотером — задайте dex.quoter_virtual = да"
        ),
    )
}
