//! Файл: venues/bsc_dex/math/yb_virtual.rs
//! Что делает: решение 581 (этап 2) — выход VirtualPool YieldBasis (get_dy) по состоянию того же блока.
//! Источник: yield-basis/yb-core@75f346d contracts/VirtualPool.vy: get_dy :120-132 (вход стейбла — минус
//! ROUNDING_DISCOUNT = 10¹⁸ // 10⁸, :131), _calculate :87-115:
//! - i = 0 (стейбл → актив): r0fee = stables·(10¹⁸ − fee) // supply; b = x0 − debt + in − r0fee·collateral // 10¹⁸;
//!   D = b² + 4·collateral·r0fee // 10¹⁸ · in; flash = (isqrt(D) − b) // 2; выход = flash·cryptos // stables;
//! - i = 1 (актив → стейбл): flash = in·stables // cryptos; lp = supply·in // cryptos; выход = AMM.get_dy(1, 0, lp) − flash
//!   (AMM.get_dy — core/types/yield_basis.rs LevState::amount, AMM.vy:251-277).
//!
//! Vyper uint256: вычитание ниже нуля, деление на 0 и переполнение — откат → None (checked). x0 − debt — LevState::x
//! (get_x0 того же блока). Развёрнутая версия может отличаться — доказательство на блоке (math/ladder_proof.rs).
//! Кто вызывает: pools/yield_basis_virtual.rs, quote/yb_virtual_quote.rs.
//! От чего зависит: core/types/yield_basis.rs, core/types/yield_basis_virtual.rs.
//! Настройки: нет.

use alloy_primitives::U256;

use crate::core::types::yield_basis_virtual::VirtualFacts;

/// 10¹⁸ — единица фикс-точки контракта.
fn e18() -> U256 {
    U256::from(10u64).pow(U256::from(18u8))
}

/// get_dy VirtualPool (см. шапку). Принимает: состояние, сторону входа (0 — стейбл, 1 — актив), сумму. Возвращает:
/// выход; None — контракт откатился бы. Ошибок нет.
pub fn out(v: &VirtualFacts, side: usize, x: U256) -> Option<U256> {
    let one = e18();
    let a = &v.amm;
    match side {
        0 => {
            let discount = one / U256::from(10u64).pow(U256::from(8u8));
            let inn = x.checked_mul(one.checked_sub(discount)?)? / one;
            let r0fee = v.stables.checked_mul(one.checked_sub(a.fee)?)?.checked_div(v.supply)?;
            let b = a.x()?.checked_add(inn)?.checked_sub(r0fee.checked_mul(a.collateral)? / one)?;
            let four = U256::from(4u8).checked_mul(a.collateral)?.checked_mul(r0fee)? / one;
            let d = b.checked_mul(b)?.checked_add(four.checked_mul(inn)?)?;
            let flash = d.root(2).checked_sub(b)? / U256::from(2u8);
            flash.checked_mul(v.cryptos)?.checked_div(v.stables)
        }
        1 => {
            let flash = x.checked_mul(v.stables)?.checked_div(v.cryptos)?;
            let lp = v.supply.checked_mul(x)?.checked_div(v.cryptos)?;
            a.amount(a.lp, lp)?.checked_sub(flash)
        }
        _ => None,
    }
}
