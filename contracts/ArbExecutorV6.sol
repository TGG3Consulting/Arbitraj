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

    event ChannelTipPaid(address indexed recipient, uint256 amountWei);

    constructor(address wrappedNative) {
        owner = msg.sender;
        wnative = wrappedNative;
        engine = address(new ArbExecutorV6Engine(wrappedNative));
    }

    function executeWithTip(bytes calldata swapCall, address recipient, uint256 tipWei)
        external payable returns (uint256 received)
    {
        require(msg.sender == owner && tipWei != 0);
        // Reserve the low system/precompile range; the stipend cannot execute arbitrary receiver code.
        require(uint160(recipient) > 0xffff && recipient != owner && recipient.code.length == 0);
        require(msg.value == _nativeInput(swapCall) + tipWei);
        // Native routes sweep residual ETH. Pay before the sweep; a failed swap
        // unwinds this transfer, every token movement and the event together.
        (bool paid,) = recipient.call{value: tipWei, gas: 0}("");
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
        if (msg.sig == ArbExecutorV6Engine.execute.selector || msg.sig == ArbExecutorV6Engine.executeNative.selector) {
            require(msg.value == _nativeInput(data));
        }
        return _delegate(data);
    }
}
