// SPDX-License-Identifier: MIT
pragma solidity 0.8.37;

/// Bounded payment from the two admitted BSC Universal Routers to bloXroute's dynamic fee contract.
/// No balances, owners, approvals or mutable configuration are used.
contract BscBloxrouteTipForwarder {
    address private constant PANCAKE = 0xd9C500DfF816a1Da21A48A732d3498Bf09dc9AEB;
    address private constant UNISWAP = 0x1906c1d672b88cD1B9aC7593301cA990F94Eae07;
    address private constant PAYEE = 0x6374Ca2da5646C73Eb444aB99780495d61035f9b;
    bytes32 private constant PANCAKE_HASH = 0x475a0fac42fef6f5939a066498de529e7b79906eccfbb147ace899c8d21a898b;
    bytes32 private constant UNISWAP_HASH = 0x4899c516cf2f0b82251ab88630a9b326d1a2668855c553f9f5a0ea2de993e63b;
    bytes32 private constant PROXY_HASH = 0x864cc9ad53b338b82da1f7cab85ab0b3d5c8861acb422b6fec63cf36234f36a6;

    event ChannelTipPaid(address indexed recipient, uint256 amountWei);

    receive() external payable {
        require(block.chainid == 56 && msg.value != 0 && PAYEE.codehash == PROXY_HASH);
        require(
            (msg.sender == PANCAKE && msg.sender.codehash == PANCAKE_HASH)
            || (msg.sender == UNISWAP && msg.sender.codehash == UNISWAP_HASH)
        );
        (bool paid,) = PAYEE.call{gas: 100_000, value: msg.value}("");
        require(paid);
        emit ChannelTipPaid(PAYEE, msg.value);
    }
}
