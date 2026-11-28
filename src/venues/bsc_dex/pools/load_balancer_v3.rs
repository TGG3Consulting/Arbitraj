//! Файл: venues/bsc_dex/pools/load_balancer_v3.rs
//! Что делает: решение 441 (T433-F2) — чтение состояния пула Balancer V3 на блоке одной пачкой (Multicall3 / JSON-RPC):
//! у хранилища Vault V3 — getPoolTokenInfo (токены и сырые балансы), getCurrentLiveBalances (живые балансы 18 знаков,
//! как их передаёт пулу Vault.swap), getPoolTokenRates (множители точности и курсы), getPoolConfig (комиссия,
//! инициализирован ли пул), isPoolPaused, isVaultPaused (Vault.swap — _ensureUnpaused); у стейблсвапа ещё
//! getAmplificationParameter (A на блоке с рампой по времени). Неизменяемое — load_balancer_v3_fixed.rs. Собирает
//! PoolState::VaultPool с частью V3. Балансы и курсы меняются без событий пула — вид перечитывается каждым блоком.
//! Решение 452: своё у выпуска и крючка (веса LBP / QuantAMM на блоке, окно LBP, виртуальные балансы ReClamm,
//! параметры StableSurge / MEV Capture, чаевые ArbOS) — load_balancer_v3_kinds.rs, в той же пачке после общих шести.
//! Решение 474: буферы ERC4626 токенов пула (load_balancer_v3_buffer.rs) — в конце той же пачки, если задана
//! dex.bv3_buffer_preview_raw; монета пары может быть базовым токеном обёртки пула (сторона через буфер).
//! Кто вызывает: pools/load.rs и pools/load_site.rs (ветка Proto::BalancerV3).
//! От чего зависит: ctx.rs, node/call.rs, abi_balancer_v3.rs, load_balancer_v3_fixed.rs, load_balancer_v3_kinds.rs,
//! load_balancer_v3_state.rs (сборка и проверка состояния — Parts, state).
//! Настройки: dex.vault, dex.bv3_* [DEX вида balancer_v3]; пулы с MEV Capture — bv3_mev_tips.rs (dex.gas_mode;
//! Arbitrum — dex.arb_sys, dex.arb_owner_public; Ethereum и Base — send.tip_mode и чаевые) [площадка DEX];
//! dex.multicall3 [площадка DEX].
//!
//! Источник — шапка abi_balancer_v3.rs; Vault.sol (20241204-v3-vault) L197-L222 (swap: _ensureUnpaused,
//! withInitializedPool, _loadPoolDataUpdatingBalancesAndYieldFees(ROUND_DOWN) = getCurrentLiveBalances —
//! VaultExtension.sol L551-L555), PoolConfigLib.sol L241-L261 (множитель 10^(18 − decimals)); точность A — AMP_PRECISION
//! = 1e3 (StableMath.sol L38, отдаёт getAmplificationParameter).

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes};

use crate::core::types::pool::PoolState;
use crate::core::types::pool_vault::VaultV3;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::call;
use super::abi_balancer_v3::IBalancerV3Vault as V;
use super::families::Family;
use super::load_balancer_v3_buffer as buffer;
use super::load_balancer_v3_fixed::{Fixed, fixed};
use super::load_balancer_v3_kinds as kinds;

pub use super::load_balancer_v3_state::{Parts, state};

/// Состояние пула на блоке. Принимает: окружение, вид DEX, пул, пару, блок-тег. Ошибки: NotConfigured (dex.vault,
/// dex.bv3_*), узел, ответ не по ABI, пул не принят (крючок обмена, не из фабрик), несогласованное состояние.
pub async fn load(
    ctx: &Ctx,
    f: &Family,
    pool: Address,
    pair: (Address, Address),
    tag: &str,
) -> GatewayResult<PoolState> {
    let (fx, got) = read(ctx, f, pool, tag).await?;
    decode(pool, &fx, &got, pair)
        .map_err(|w| ctx.err(ErrorCode::BadResponse, format!("Balancer V3 {pool}: {w}")))
}

/// Сетевое чтение пула без пары (одно чтение на все пары пула, решение 295). Принимает: окружение, вид, пул, блок-тег.
/// Возвращает: неизменяемое и ответы calls. Ошибки: как load; у пула с крючком MEV Capture — как
/// bv3_mev_tips::prepare (Arbitrum: dex.arb_sys / dex.arb_owner_public; Ethereum и Base: режим чаевых).
pub async fn read(
    ctx: &Ctx,
    f: &Family,
    pool: Address,
    tag: &str,
) -> GatewayResult<(Fixed, Vec<Result<Bytes, String>>)> {
    let vault = ctx.dex_addr("dex.vault", f.id)?;
    let mut fx = fixed(ctx, f, vault, pool, tag).await?;
    fx.buffer = buffer::preview_ref(ctx, f.id)?;
    // Крючок MEV Capture: чаевые по модели газа сети (Arbitrum — ArbOS в пачке; Ethereum и Base — режим чаевых).
    let pre = super::bv3_mev_tips::prepare(ctx, &mut fx)?;
    let got = call::try_many(ctx, &calls(vault, pool, &fx, pre), tag).await?;
    Ok((fx, got))
}

/// Вызовы пачки чтения: шесть общих (порядок — как разбирает decode), затем свои у выпуска и крючка
/// (load_balancer_v3_kinds.rs). Принимает: хранилище, пул, неизменяемое, адреса ArbSys / ArbOwnerPublic (крючок MEV
/// Capture). Ошибок нет.
pub fn calls(
    vault: Address,
    pool: Address,
    fx: &Fixed,
    pre: Option<(Address, Address)>,
) -> Vec<(Address, Bytes)> {
    let mut l: Vec<(Address, Bytes)> = vec![
        (vault, V::getPoolTokenInfoCall { pool }.abi_encode().into()),
        (
            vault,
            V::getCurrentLiveBalancesCall { pool }.abi_encode().into(),
        ),
        (vault, V::getPoolTokenRatesCall { pool }.abi_encode().into()),
        (vault, V::getPoolConfigCall { pool }.abi_encode().into()),
        (vault, V::isPoolPausedCall { pool }.abi_encode().into()),
        (vault, V::isVaultPausedCall {}.abi_encode().into()),
    ];
    l.extend(kinds::calls(pool, fx, pre));
    l.extend(buffer::calls(vault, fx));
    l
}

/// Разбор ответов пачки (без сети; его же зовут тесты на записанных ответах). Принимает: пул, неизменяемое, ответы
/// calls, пару. Возвращает: VaultPool с частью V3; пауза пула / хранилища или пул не инициализирован — paused = true.
/// Ошибки (текст): откат вызова, не по ABI, токены изменились, длины не совпали, монеты пары нет, разбор вида
/// (load_balancer_v3_kinds.rs).
pub fn decode(
    pool: Address,
    fx: &Fixed,
    got: &[Result<Bytes, String>],
    pair: (Address, Address),
) -> Result<PoolState, String> {
    let ok = |i: usize| match got.get(i) {
        Some(Ok(b)) => Ok(b),
        Some(Err(r)) => Err(format!("вызов {i} откатился: {r}")),
        None => Err(format!("нет ответа на вызов {i}")),
    };
    let dec = |e: alloy::sol_types::Error| format!("ответ не по ABI: {e}");
    let info = V::getPoolTokenInfoCall::abi_decode_returns(ok(0)?).map_err(dec)?;
    if info.tokens != fx.tokens {
        return Err("токены пула в хранилище изменились — перезапуск чтения".into());
    }
    let live = V::getCurrentLiveBalancesCall::abi_decode_returns(ok(1)?).map_err(dec)?;
    let rates = V::getPoolTokenRatesCall::abi_decode_returns(ok(2)?).map_err(dec)?;
    let cfg = V::getPoolConfigCall::abi_decode_returns(ok(3)?).map_err(dec)?;
    let pool_paused = V::isPoolPausedCall::abi_decode_returns(ok(4)?).map_err(dec)?;
    let vault_paused = V::isVaultPausedCall::abi_decode_returns(ok(5)?).map_err(dec)?;
    let rest = got.get(6..).unwrap_or_default();
    // Решение 474: ответы буферов — последние buffer::count(fx) (вид их не читает).
    let tail = got
        .len()
        .checked_sub(buffer::count(fx))
        .ok_or("нет ответов буферов")?;
    let buffers = buffer::decode(fx, &got[tail..])?;
    let last = &info.lastBalancesLiveScaled18;
    let (curve, mut rule, hook) = kinds::decode(fx, rest, &live, last, cfg.isPoolInitialized)?;
    if let crate::core::types::pool_vault::VaultV3Rule::PuzzleRanges {sequence_fee,..} = &mut rule
        && info.tokenInfo.len()==info.tokens.len() && info.tokenInfo.iter().all(|t|t.tokenType==0 && !t.paysYieldFees)
    {
        *sequence_fee=Some(cfg.aggregateSwapFeePercentage);
    }
    let v3 = VaultV3 {
        live,
        rates: rates.tokenRates,
        via: Vec::new(),
        min_trade: fx.min_trade,
        rule,
        hook,
        open: fx.release.open(),
    };
    let paused = pool_paused || vault_paused || !cfg.isPoolInitialized;
    let parts = Parts {
        pool,
        tokens: &info.tokens,
        balances: info.balancesRaw,
        scaling: rates.decimalScalingFactors,
        fee: cfg.staticSwapFeePercentage,
        paused,
        curve,
        buffers,
    };
    state(parts, v3, pair)
}
