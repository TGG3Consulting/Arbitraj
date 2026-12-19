//! Файл: venues/bsc_dex/exec/swap_v4_native.rs
//! Что делает: решение 584 (A1) — команды Universal Router для шага по пулу Uniswap V4 с нативной currency0 (адрес 0;
//! pools/v4_native.rs): у бота в паре и в обмене — обёртка dex.native_wrapped (WETH / WBNB), в ключе и в SETTLE / TAKE
//! пула — валюта 0x0. ETH кошелька не тратится (value = 0): вход и выручка — в обёртке, разворот и оборот — командами
//! роутера в той же транзакции. Четыре клетки (design.md §3 A1):
//! - платим нативной, первый шаг: PERMIT2_TRANSFER_FROM(обёртка, ADDRESS_THIS, сумма) → UNWRAP_WETH(ADDRESS_THIS, сумма) →
//!   V4_SWAP[SETTLE(0x0, CONTRACT_BALANCE, false), SWAP(OPEN_DELTA, min), TAKE_ALL(выход, min) | TAKE(выход, ADDRESS_THIS,
//!   OPEN_DELTA)];
//! - платим нативной, не первый: UNWRAP_WETH(ADDRESS_THIS, 0) → тот же V4_SWAP (обёртка уже на роутере);
//! - получаем нативную, первый: V4_SWAP[SWAP(сумма, min), SETTLE_ALL(вход, сумма), TAKE(0x0, ADDRESS_THIS, OPEN_DELTA)] →
//!   WRAP_ETH(кошелёк | ADDRESS_THIS, CONTRACT_BALANCE);
//! - получаем нативную, не первый: V4_SWAP[SETTLE(вход, CONTRACT_BALANCE, false), SWAP(OPEN_DELTA, min), TAKE(0x0,
//!   ADDRESS_THIS, OPEN_DELTA)] → WRAP_ETH(…, CONTRACT_BALANCE) — порядок ветки «из роутера» exec/swap_v4.rs (SWAP с
//!   OPEN_DELTA берёт весь кредит, v4-periphery V4Router.sol L86-L89).
//! Минимум шага — amountOutMinimum обмена (и TAKE_ALL у выхода на кошелёк); BALANCE_CHECK_ERC20 последней — как раньше
//! (exec/plan.rs); разрешения Permit2 — на обёртку, как у обычного входа.
//! Источники (только чтение, /home/claude/uniswap): universal-router contracts/libraries/Commands.sol L17
//! (PERMIT2_TRANSFER_FROM = 0x02), base/Dispatcher.sol L102-L112 (abi.decode(address token, address recipient, uint160)),
//! modules/Payments.sol L91-L119 (wrapETH: CONTRACT_BALANCE — весь ETH роутера; unwrapWETH9: весь WETH роутера ≥ минимума);
//! v4-periphery src/base/DeltaResolver.sol _settle (нативная — settle{value}), _mapSettleAmount (CONTRACT_BALANCE — баланс
//! роутера, OPEN_DELTA — весь долг), _mapTakeAmount (OPEN_DELTA — весь кредит); Actions.sol (SWAP_EXACT_IN_SINGLE 0x06,
//! SETTLE 0x0b, SETTLE_ALL 0x0c, TAKE 0x0e, TAKE_ALL 0x0f).
//! Кто вызывает: exec/chain_native.rs (после ворот UR).
//! От чего зависит: exec/{ur, plan}.rs, pools/{key, registry}.rs, ctx.rs.
//! Настройки: нет (формат UR — dex.universal_router_version читает вызывающий).

use alloy::sol_types::SolValue;
use alloy_primitives::aliases::U24;
use alloy_primitives::{Address, Bytes, U256};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::pools::key::PoolKey;
use super::super::pools::registry::Entry;
use super::plan::Order;
use super::ur::{ADDRESS_THIS, CONTRACT_BALANCE, Format, PERMIT2_TRANSFER_FROM, UNWRAP_WETH, V4_SWAP, WRAP_ETH, permit2_transfer};

const SWAP_EXACT_IN_SINGLE: u8 = 0x06;
const SETTLE: u8 = 0x0b;
const SETTLE_ALL: u8 = 0x0c;
const TAKE: u8 = 0x0e;
const TAKE_ALL: u8 = 0x0f;

alloy::sol! {
    struct NUniKey { address currency0; address currency1; uint24 fee; int24 tickSpacing; address hooks; }
    struct NUniSingle20 { NUniKey poolKey; bool zeroForOne; uint128 amountIn; uint128 amountOutMinimum; bytes hookData; }
    struct NUniSingle211 { NUniKey poolKey; bool zeroForOne; uint128 amountIn; uint128 amountOutMinimum; uint256 minHopPriceX36; bytes hookData; }
}

/// Что делает: команды шага (см. шапку). Принимает: окружение, нативный пул, формат UR, обмен (токены пары: обёртка и
/// встречный), (платит кошелёк, получает кошелёк), кошелёк. Возвращает: команды по порядку. Ошибки: NoRoute (формат не
/// Uniswap, ключ не нативный, суммы больше uint128 / uint160, токены не пары), Internal (нет ключа).
pub fn commands(
    ctx: &Ctx,
    e: &Entry,
    f: Format,
    o: &Order,
    (from_wallet, to_wallet): (bool, bool),
    wallet: Address,
) -> GatewayResult<Vec<(u8, Bytes)>> {
    let no = |w: &str| ctx.err(ErrorCode::NoRoute, format!("{}: {w}", e.family.title));
    let Some(PoolKey::Uniswap(k)) = e.key.as_ref() else {
        return Err(ctx.err(ErrorCode::Internal, "у пула V4 нет ключа Uniswap"));
    };
    if !k.currency0.is_zero() || !matches!(f, Format::Uniswap20 | Format::Uniswap211) {
        return Err(no("нативный шаг — только ключ с currency0 = 0 и Universal Router Uniswap 2.0 / 2.1.x"));
    }
    let wrapped = e.pool.token0;
    let pay_native = o.token_in == wrapped;
    if !((pay_native && o.token_out == k.currency1) || (o.token_out == wrapped && o.token_in == k.currency1)) {
        return Err(no("токены шага — не пара нативного пула"));
    }
    let big = || no("сумма больше uint128");
    let a_in: u128 = if from_wallet && !pay_native { o.amount_in.try_into().map_err(|_| big())? } else { 0 };
    let a_min: u128 = o.min_out.try_into().map_err(|_| big())?;
    let pk = NUniKey { currency0: k.currency0, currency1: k.currency1, fee: U24::from(k.fee), tickSpacing: k.tick_spacing, hooks: k.hooks };
    let swap = if f == Format::Uniswap211 {
        NUniSingle211 { poolKey: pk, zeroForOne: pay_native, amountIn: a_in, amountOutMinimum: a_min, minHopPriceX36: U256::ZERO, hookData: Bytes::new() }.abi_encode()
    } else {
        NUniSingle20 { poolKey: pk, zeroForOne: pay_native, amountIn: a_in, amountOutMinimum: a_min, hookData: Bytes::new() }.abi_encode()
    };
    let mut out = Vec::with_capacity(3);
    let (actions, params) = if pay_native {
        if from_wallet {
            out.push((PERMIT2_TRANSFER_FROM, permit2_transfer(ctx, wrapped, ADDRESS_THIS, o.amount_in)?));
            out.push((UNWRAP_WETH, super::ur::native(ADDRESS_THIS, o.amount_in)));
        } else {
            out.push((UNWRAP_WETH, super::ur::native(ADDRESS_THIS, U256::ZERO)));
        }
        let settle = Bytes::from((Address::ZERO, CONTRACT_BALANCE, false).abi_encode_params());
        let take = if to_wallet {
            (TAKE_ALL, Bytes::from((o.token_out, o.min_out).abi_encode_params()))
        } else {
            (TAKE, Bytes::from((o.token_out, ADDRESS_THIS, U256::ZERO).abi_encode_params()))
        };
        (vec![SETTLE, SWAP_EXACT_IN_SINGLE, take.0], vec![settle, Bytes::from(swap), take.1])
    } else {
        let take = Bytes::from((Address::ZERO, ADDRESS_THIS, U256::ZERO).abi_encode_params());
        if from_wallet {
            let settle = Bytes::from((o.token_in, o.amount_in).abi_encode_params());
            (vec![SWAP_EXACT_IN_SINGLE, SETTLE_ALL, TAKE], vec![Bytes::from(swap), settle, take])
        } else {
            let settle = Bytes::from((o.token_in, o.amount_in, false).abi_encode_params());
            (vec![SETTLE, SWAP_EXACT_IN_SINGLE, TAKE], vec![settle, Bytes::from(swap), take])
        }
    };
    out.push((V4_SWAP, Bytes::from((Bytes::from(actions), params).abi_encode_params())));
    if !pay_native {
        let to = if to_wallet { wallet } else { ADDRESS_THIS };
        out.push((WRAP_ETH, super::ur::native(to, CONTRACT_BALANCE)));
    }
    Ok(out)
}
