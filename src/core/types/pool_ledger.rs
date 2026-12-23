//! Файл: core/types/pool_ledger.rs
//! Что делает: решение 580 — состояние пары класса RouterLedger (SashimiSwap и любой V2-форк, где пара денег не
//! держит, а резерв пары — учёт держателя `pair.router()`, и выплату делает держатель из своей кассы). Без названия
//! площадки: учёт (кривая цены), касса держателя на блоке снимка и потолок выплаты хопа — три раздельные величины.
//! Математика — в адаптере (venues/bsc_dex/math/ledger.rs), чтение — pools/ledger_state.rs и pools/per_block_ledger.rs.
//! Кто вызывает: core/types/pool.rs (PoolState::Ledger), адаптер DEX.
//! От чего зависит: alloy-primitives, serde.
//! Настройки: нет.
//!
//! Инварианты проекта 580 (dexdex-notes/sashimi/design.md, п. 6):
//! - I1: выход хопа ≤ cap стороны выхода; ни один потребитель не видит большего;
//! - I2: учёт — только кривая цены; cash и cap — только пороги, min(учёт, касса) резервом не является нигде;
//! - I3: cash ≤ реального остатка держателя на блоке (доля хранилища = 0) — ошибка только в сторону «не взяли».

use alloy_primitives::{Address, U256};
use serde::{Deserialize, Serialize};

/// Пара RouterLedger на блоке снимка. Порядок сторон — token0, token1 пары.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerState {
    /// Учёт держателя по паре (= getReserves = holder.getTokenInPair) — кривая цены V2.
    pub reserves: [U256; 2],
    /// Остаток токенов на счёте держателя на блоке снимка (balanceOf(holder)). Меняется только новым чтением.
    pub cash: [U256; 2],
    /// Потолок выплаты хопа по стороне: при чтении = cash; после обмена в модели — минус выход; предпроход цикла —
    /// плюс вход первой ноги того же держателя (quote/ledger_cash.rs).
    pub cap: [U256; 2],
    /// Держатель учёта и кассы — `pair.router()` (код сверен с dex.router_runtime_hash при чтении).
    pub holder: Address,
}

impl LedgerState {
    /// Снимок чтения: потолок хопа = касса держателя. Блок снимка — Pool.block записи (одна пачка — один тег, I5); в
    /// состояние он не входит, чтобы неизменная пара на новой голове не меняла поколение (state_gen.rs) и
    /// dex.per_block_skip_same её не слал ядру (критика реализации 580, Н1). Принимает: учёт, кассу, держателя.
    pub fn read(reserves: [U256; 2], cash: [U256; 2], holder: Address) -> Self {
        Self { reserves, cash, cap: cash, holder }
    }

    /// Индекс стороны выхода при входе token0 (zero_for_one) или token1. Ошибок нет.
    pub fn out_side(zero_for_one: bool) -> usize {
        usize::from(zero_for_one)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_sets_hop_cap_to_cash_and_keeps_ledger_apart() {
        let s = LedgerState::read(
            [U256::from(9u8), U256::from(32_345u32)],
            [U256::from(13u8), U256::ZERO],
            Address::repeat_byte(1),
        );
        assert_eq!(s.cap, s.cash);
        assert_ne!(s.reserves, s.cash);
        assert_eq!(LedgerState::out_side(true), 1);
        assert_eq!(LedgerState::out_side(false), 0);
    }
}
