// SPDX-License-Identifier: MIT
// Файл: contracts/IFlashLenders.sol
// Что делает: интерфейсы для контракта-заёмщика FlashCycle.sol (решение 563 и далее, проект DEX↔DEX, раздел 4.4–4.5):
//   токен ERC-20, исполнитель ArbExecutor (v5 execute, v6 executeWithTip — только для селекторов и разбора execCall) и
//   шесть видов кредиторов флеш-займа — только вызываемые функции и колбэки, подписи из официальных исходников (ссылки у
//   каждого интерфейса).
// Кто вызывает: contracts/FlashCycle.sol (import); evmtest — contracts/evmtest/flash*.mjs (ABI заёмщика).
// От чего зависит: ничего.
// Настройки: нет (адреса кредиторов — настройка бота dex_dex.lenders, в контракт не зашиваются).
pragma solidity 0.8.37;

// ERC-20 — https://eips.ethereum.org/EIPS/eip-20. approve/transfer зовутся низкоуровнево (токены без bool, как USDT).
interface IERC20 {
    function balanceOf(address who) external view returns (uint256);
    function transfer(address to, uint256 value) external returns (bool);
    function approve(address spender, uint256 value) external returns (bool);
}

// Шаг маршрута исполнителя — ровно struct Step из contracts/ArbExecutor.sol (Step: kind, pool, tokenIn, tokenOut,
// shareBps, data): заёмщик разбирает execCall той же раскладкой ABI.
struct ExecStep {
    uint8 kind;
    address pool;
    address tokenIn;
    address tokenOut;
    uint16 shareBps;
    bytes data;
}

// Исполнитель: contracts/ArbExecutor.sol execute (v5; у v6 — тот же селектор через fallback оболочки),
// contracts/ArbExecutorV6.sol executeWithTip (v6: чаевые канала атомарно; msg.value == чаевые для execute).
interface IArbExecutor {
    function execute(address tokenIn, uint256 amountIn, address tokenOut, uint256 minOut, uint256 deadline,
        ExecStep[] calldata steps) external returns (uint256 received);
    function executeWithTip(bytes calldata swapCall, address recipient, uint256 tipWei)
        external payable returns (uint256 received);
}

// Aave V3 Pool — aave-dao/aave-v3-origin src/contracts/interfaces/IPool.sol (flashLoanSimple, FLASHLOAN_PREMIUM_TOTAL);
// src/contracts/misc/flashloan/interfaces/IFlashLoanSimpleReceiver.sol (executeOperation → true). Pool переводит amount
// получателю, зовёт колбэк, затем забирает amount + premium через transferFrom (FlashLoanLogic.executeFlashLoanSimple).
interface IAaveV3Pool {
    function flashLoanSimple(address receiverAddress, address asset, uint256 amount, bytes calldata params,
        uint16 referralCode) external;
}

// Balancer V2 Vault — balancer/balancer-v2-monorepo pkg/vault/contracts/FlashLoans.sol (flashLoan: перевод получателю,
// receiveFlashLoan, затем баланс Vault ≥ прежний + комиссия, nonReentrant); pkg/interfaces/contracts/vault/
// IFlashLoanRecipient.sol. Комиссия — ProtocolFeesCollector.getFlashLoanFeePercentage, Vault передаёт её в feeAmounts.
interface IBalancerV2Vault {
    function flashLoan(address recipient, address[] calldata tokens, uint256[] calldata amounts,
        bytes calldata userData) external;
}

// Balancer V3 Vault — balancer/balancer-v3-monorepo pkg/vault/contracts/Vault.sol (unlock: (msg.sender).functionCall(data);
// в конце все дельты нулевые; sendTo — долг + перевод; settle — кредит = прирост баланса, не больше подсказки);
// интерфейс pkg/interfaces/contracts/vault/IVaultMain.sol. Комиссии флеш-займа нет.
interface IBalancerV3Vault {
    function unlock(bytes calldata data) external returns (bytes memory result);
    function sendTo(address token, address to, uint256 amount) external;
    function settle(address token, uint256 amountHint) external returns (uint256 credit);
}

// Uniswap V4 PoolManager — Uniswap/v4-core@bea7f6d1 src/PoolManager.sol L104-L113 (unlock → unlockCallback, затем
// NonzeroDeltaCount == 0), L279-L297 (sync, take), L300 (settle); src/interfaces/callback/IUnlockCallback.sol L9.
// PancakeSwap Infinity Vault — pancakeswap/infinity-core@3c5ef1be src/Vault.sol L74-L86 (lock → lockAcquired, затем
// getUnsettledDeltasCount == 0), L143-L148 (take), L158-L170 (sync, settle); src/interfaces/ILockCallback.sol L9.
// sync / take / settle у обоих одинаковы (Currency = address в ABI); комиссии займа нет.
interface ISingletonLender {
    function unlock(bytes calldata data) external returns (bytes memory);
    function lock(bytes calldata data) external returns (bytes memory);
    function sync(address currency) external;
    function take(address currency, address to, uint256 amount) external;
    function settle() external payable returns (uint256 paid);
}

// Morpho Blue — morpho-org/morpho-blue src/Morpho.sol flashLoan (перевод assets → onMorphoFlashLoan у msg.sender →
// transferFrom assets обратно; комиссии нет); src/interfaces/IMorphoCallbacks.sol IMorphoFlashLoanCallback.
interface IMorphoBlue {
    function flashLoan(address token, uint256 assets, bytes calldata data) external;
}
