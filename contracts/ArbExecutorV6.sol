// SPDX-License-Identifier: MIT
pragma solidity 0.8.37;

import "./ArbExecutorV6Engine.sol";

/// The engine shares these first two slots with V5. Its swap and callback code
/// runs here, so the spender, payer, recipient and pool callback address stay
/// identical for plain and tipped variants. There is no upgrade entry point.
contract ArbExecutorV6 {
    address public owner;
    address public wnative;
    address public engine;

    address private constant BLOXROUTE = 0x6374Ca2da5646C73Eb444aB99780495d61035f9b;
    bytes32 private constant BLOXROUTE_PROXY_HASH = 0x864cc9ad53b338b82da1f7cab85ab0b3d5c8861acb422b6fec63cf36234f36a6;
    // The engine uses Solidity's compiler-assigned transient slots for pool callbacks.
    bytes32 private constant PAYING = keccak256("arb.executor.v6.channel-tip-paying");
    function _paymentLock() private view returns (bool inProgress) {
        bytes32 slot = PAYING;
        assembly ("memory-safe") { inProgress := tload(slot) }
    }

    event ChannelTipPaid(address indexed recipient, uint256 amountWei);

    constructor(address wrappedNative) {
        owner = msg.sender;
        wnative = wrappedNative;
        engine = address(new ArbExecutorV6Engine(wrappedNative));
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
        received = abi.decode(_delegate(swapCall), (uint256));
        emit ChannelTipPaid(recipient, tipWei);
    }

    function _nativeInput(bytes calldata callData) private pure returns (uint256) {
        bytes4 selector = bytes4(callData[:4]);
        if (selector == ArbExecutorV6Engine.execute.selector) return 0;
        require(selector == ArbExecutorV6Engine.executeNative.selector);
        (bool wrapIn,, uint256 amountIn) = abi.decode(callData[4:], (bool, address, uint256));
        return wrapIn ? amountIn : 0;
    }

    function _delegate(bytes calldata data) private returns (bytes memory result) {
        bool ok;
        (ok, result) = engine.delegatecall(data);
        if (!ok) assembly ("memory-safe") { revert(add(result, 32), mload(result)) }
    }

    fallback(bytes calldata data) external payable returns (bytes memory) {
        require(!_paymentLock());
        if (msg.sig == ArbExecutorV6Engine.execute.selector || msg.sig == ArbExecutorV6Engine.executeNative.selector) {
            require(msg.value == _nativeInput(data));
        }
        return _delegate(data);
    }
}
