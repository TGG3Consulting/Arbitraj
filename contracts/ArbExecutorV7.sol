// SPDX-License-Identifier: MIT
// Решение 584 (Б): исполнитель v7 — фронт v6 (ArbExecutorV6.sol) + модуль нативной валюты Uniswap V4
// (ArbExecutorV7Native.sol). Движок — ArbExecutorV6Engine побайтно (build-v7.mjs сверяет runtime с out/v6/).
// Отличия от фронта v6 — только:
// - слот 3 `native4` — адрес модуля; конструктор: сначала движок (CREATE, nonce 1), потом модуль (CREATE, nonce 2) —
//   этот порядок и имена out/v7/* согласованы с займом (579 эт. 4: tools/flash_record/flash_versions.py,
//   exec/flash/exec_set.rs);
// - fallback ведёт обратный вызов менеджера к модулю, если это unlockCallback(bytes) (Uniswap V4) или — дополнение И —
//   lockAcquired(bytes) (Vault PancakeSwap Infinity; селекторы — из ABI движка), данные не короче 324 байт и слово
//   currency0 ключа (байты [292:324] вызова) = 0. Смещение: 4 (селектор) + 32 (смещение bytes) + 32
//   (длина) + 6 слов головы abi.encode(kind, tokenIn, tokenOut, amount, to, kd) движка (_singleton) + 32 (длина kd) = 292;
//   kd — статичный V4PoolKey / InfPoolKey, их первое слово — currency0. Всё остальное (в том числе ERC-20 шаги UNI_V4, приём ETH
//   от обёртки и менеджера — receive движка) — движку, как у v6.
// Обновления кода нет. Владелец — развёртывающий кошелёк (или заёмщик FlashCycle, который создаёт исполнитель сам).
pragma solidity 0.8.37;

import "./ArbExecutorV6Engine.sol";
import "./ArbExecutorV7Native.sol";

contract ArbExecutorV7 {
    address public owner;
    address public wnative;
    address public engine;
    address public native4;

    address private constant BLOXROUTE = 0x6374Ca2da5646C73Eb444aB99780495d61035f9b;
    bytes32 private constant BLOXROUTE_PROXY_HASH = 0x864cc9ad53b338b82da1f7cab85ab0b3d5c8861acb422b6fec63cf36234f36a6;
    // The engine uses Solidity's compiler-assigned transient slots for pool callbacks.
    bytes32 private constant PAYING = keccak256("arb.executor.v6.channel-tip-paying");
    // Место currency0 ключа в вызове обратного вызова менеджера (см. шапку).
    uint256 private constant KEY_AT = 292;

    function _paymentLock() private view returns (bool inProgress) {
        bytes32 slot = PAYING;
        assembly ("memory-safe") { inProgress := tload(slot) }
    }

    event ChannelTipPaid(address indexed recipient, uint256 amountWei);

    constructor(address wrappedNative) {
        owner = msg.sender;
        wnative = wrappedNative;
        engine = address(new ArbExecutorV6Engine(wrappedNative));
        native4 = address(new ArbExecutorV7Native());
    }

    function executeWithTip(bytes calldata swapCall, address recipient, uint256 tipWei)
        external payable returns (uint256 received)
    {
        require(msg.sender == owner && tipWei != 0 && !_paymentLock());
        // Reserve the low system/precompile range; the stipend cannot execute arbitrary receiver code.
        require(uint160(recipient) > 0xffff && recipient != owner);
        bool dynamicFee = block.chainid == 56 && recipient == BLOXROUTE;
        if (dynamicFee) require(recipient.codehash == BLOXROUTE_PROXY_HASH);
        else require(recipient.code.length == 0);
        require(msg.value == _nativeInput(swapCall) + tipWei);
        // Native routes sweep residual ETH. Pay before the sweep; a failed swap
        // unwinds this transfer, every token movement and the event together.
        bytes32 guard = PAYING;
        if (dynamicFee) assembly ("memory-safe") { tstore(guard, 1) }
        // The only permitted smart recipient has a bounded call and cannot enter any executor callback.
        (bool paid,) = recipient.call{value: tipWei, gas: dynamicFee ? 100_000 : 0}("");
        if (dynamicFee) assembly ("memory-safe") { tstore(guard, 0) }
        require(paid);
        received = abi.decode(_delegate(engine, swapCall), (uint256));
        emit ChannelTipPaid(recipient, tipWei);
    }

    function _nativeInput(bytes calldata callData) private pure returns (uint256) {
        bytes4 selector = bytes4(callData[:4]);
        if (selector == ArbExecutorV6Engine.execute.selector) return 0;
        require(selector == ArbExecutorV6Engine.executeNative.selector);
        (bool wrapIn,, uint256 amountIn) = abi.decode(callData[4:], (bool, address, uint256));
        return wrapIn ? amountIn : 0;
    }

    // Куда вести вызов: обратный вызов менеджера с нативной currency0 — модулю, остальное — движку.
    function _target(bytes calldata data) private view returns (address) {
        bool callback = msg.sig == ArbExecutorV6Engine.unlockCallback.selector || msg.sig == ArbExecutorV6Engine.lockAcquired.selector;
        if (callback && data.length >= KEY_AT + 32 && bytes32(data[KEY_AT:KEY_AT + 32]) == bytes32(0)) {
            return native4;
        }
        return engine;
    }

    function _delegate(address to, bytes calldata data) private returns (bytes memory result) {
        bool ok;
        (ok, result) = to.delegatecall(data);
        if (!ok) assembly ("memory-safe") { revert(add(result, 32), mload(result)) }
    }

    fallback(bytes calldata data) external payable returns (bytes memory) {
        require(!_paymentLock());
        if (msg.sig == ArbExecutorV6Engine.execute.selector || msg.sig == ArbExecutorV6Engine.executeNative.selector) {
            require(msg.value == _nativeInput(data));
        }
        return _delegate(_target(data), data);
    }
}
