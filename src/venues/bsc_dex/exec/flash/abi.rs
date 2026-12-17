//! Файл: venues/bsc_dex/exec/flash/abi.rs
//! Что делает: решение 566 — ABI контракта-заёмщика FlashCycle (alloy `sol!` из артефакта сборки
//! contracts/out/flash/FlashCycle.abi: flash, Loan, событие CycleDone) и чтения кредиторов для книги займа
//! (quote/flash_book.rs): доступно и комиссия по официальным интерфейсам протоколов.
//! Кто вызывает: exec/{cycle_flash, flash_fact, cycle_dry_flash}.rs, exec/flash/deploy.rs, quote/flash_book.rs.
//! От чего зависит: alloy::sol!, contracts/out/flash/FlashCycle.abi.
//! Настройки: нет.
//!
//! Источники функций кредиторов:
//! - Aave V3 IPool: FLASHLOAN_PREMIUM_TOTAL() → uint128, getReserveData(address) → DataTypes.ReserveDataLegacy (15
//!   статических полей: configuration — слово 0 (бит 56 active, 57 frozen, 60 paused, 63 flashloan enabled),
//!   aTokenAddress — слово 8) — https://github.com/aave-dao/aave-v3-origin src/contracts/interfaces/IPool.sol,
//!   src/contracts/protocol/libraries/types/DataTypes.sol;
//! - Balancer V2 Vault.getProtocolFeesCollector() → ProtocolFeesCollector.getFlashLoanFeePercentage() (1e18 = 100 %,
//!   комиссия mulUp — Fees.sol) — balancer-v2-monorepo pkg/vault/contracts;
//! - Balancer V3 Vault.getReservesOf(token) (VaultExtension, вызов по адресу Vault) — balancer-v3-monorepo pkg/vault;
//! - Uniswap V4 PoolManager, Morpho Blue, PancakeSwap Infinity Vault, Balancer V2 Vault — доступно = ERC-20
//!   balanceOf(кредитор) (EIP-20).

alloy::sol!(
    #[derive(Debug, PartialEq, Eq)]
    FlashCycle,
    "contracts/out/flash/FlashCycle.abi"
);

alloy::sol! {
    /// Чтения кредиторов (только view).
    interface ILenderViews {
        function balanceOf(address account) external view returns (uint256);
        function FLASHLOAN_PREMIUM_TOTAL() external view returns (uint128);
        function getReserveData(address asset) external view returns (uint256[15] memory);
        function getProtocolFeesCollector() external view returns (address);
        function getFlashLoanFeePercentage() external view returns (uint256);
        function getReservesOf(address token) external view returns (uint256);
    }
}
