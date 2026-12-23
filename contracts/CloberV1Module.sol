// SPDX-License-Identifier: MIT
pragma solidity 0.8.37;

import {IBalancerVault} from "./IPools.sol";

// Решение 585 ч. 4 (группа 1). Модуль шага BALANCER для книги Clober V1 (clober-dex/core v1.1.0, OrderBook.sol
// marketOrder L237-L282, _callback L974-L994; MarketFactory 0x24aC…111D — README, Arbitrum). poolId — адрес рынка
// (младшие 160 бит, старшие — нули); рынок подтверждает неизменяемая фабрика: getMarketInfo(рынок).marketType ≠ NONE.
// Вход котируемой — marketOrder(bid | expendInput, rawAmount = вход / quoteUnit, предел цены 0xFFFF); вход базы —
// marketOrder(ask | expendInput, baseAmount = вход, предел 0). Книга берёт вход через cloberMarketSwapCallback только
// у рынка текущего шага. Неистраченный остаток входа (дробь лота) — назад плательщику, выход ≥ minimum — получателю,
// на модуле ничего не остаётся. Развёртывание — владелец; адрес — dex.router, keccak кода — dex.module_runtime_hashes.

interface ICloberFactory {
    struct MarketInfo { address host; uint8 marketType; uint128 a; uint128 factor; address futureHost; }
    function getMarketInfo(address market) external view returns (MarketInfo memory);
}
interface ICloberBook {
    function quoteToken() external view returns (address);
    function baseToken() external view returns (address);
    function quoteUnit() external view returns (uint256);
    function marketOrder(address user, uint16 limitPriceIndex, uint64 rawAmount, uint256 baseAmount, uint8 options,
                         bytes calldata data) external;
}
interface ICloberToken {
    function balanceOf(address owner) external view returns (uint256);
    function transfer(address to, uint256 amount) external returns (bool);
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
}

contract CloberV1Module {
    ICloberFactory public immutable factory;
    bool transient private entered;
    address transient private active;

    event Paid(address indexed payer, address indexed recipient, address indexed market, address assetIn,
               address assetOut, uint256 spent, uint256 received);

    constructor(ICloberFactory original) {
        require(address(original).code.length > 0, "factory");
        factory = original;
    }

    function swap(IBalancerVault.SingleSwap calldata route, IBalancerVault.FundManagement calldata funds,
                  uint256 minimum, uint256 deadline) external returns (uint256 received) {
        require(!entered && route.kind == 0 && route.userData.length == 0 && funds.sender == msg.sender &&
                !funds.fromInternalBalance && !funds.toInternalBalance && block.timestamp <= deadline &&
                route.amount > 0 && funds.recipient != address(0) && uint256(route.poolId) <= type(uint160).max &&
                route.assetIn != route.assetOut, "step");
        entered = true;
        address market = address(uint160(uint256(route.poolId)));
        require(market != address(0) && factory.getMarketInfo(market).marketType != 0, "market");
        address quote = ICloberBook(market).quoteToken();
        address base = ICloberBook(market).baseToken();
        bool bid = route.assetIn == quote && route.assetOut == base;
        require(bid || (route.assetIn == base && route.assetOut == quote), "pair");
        uint256 had = ICloberToken(route.assetIn).balanceOf(address(this));
        uint256 out0 = ICloberToken(route.assetOut).balanceOf(address(this));
        call(route.assetIn, abi.encodeCall(ICloberToken.transferFrom, (msg.sender, address(this), route.amount)));
        require(ICloberToken(route.assetIn).balanceOf(address(this)) == had + route.amount, "input");
        active = market;
        if (bid) {
            uint256 raw = route.amount / ICloberBook(market).quoteUnit();
            require(raw > 0 && raw <= type(uint64).max, "lot");
            ICloberBook(market).marketOrder(address(this), type(uint16).max, uint64(raw), 0, 3, "");
        } else {
            ICloberBook(market).marketOrder(address(this), 0, 0, route.amount, 2, "");
        }
        active = address(0);
        uint256 left = ICloberToken(route.assetIn).balanceOf(address(this)) - had;
        if (left > 0) call(route.assetIn, abi.encodeCall(ICloberToken.transfer, (msg.sender, left)));
        received = ICloberToken(route.assetOut).balanceOf(address(this)) - out0;
        require(received >= minimum && received > 0, "output");
        call(route.assetOut, abi.encodeCall(ICloberToken.transfer, (funds.recipient, received)));
        emit Paid(msg.sender, funds.recipient, market, route.assetIn, route.assetOut, route.amount - left, received);
        entered = false;
    }

    // CloberMarketSwapCallbackReceiver: книга текущего шага просит ровно inputAmount входа (бонус за заявку у
    // рыночного ордера — 0, OrderBook.sol L281).
    function cloberMarketSwapCallback(address inputToken, address, uint256 inputAmount, uint256, bytes calldata)
        external payable {
        require(entered && msg.sender == active && active != address(0) && msg.value == 0, "callback");
        call(inputToken, abi.encodeCall(ICloberToken.transfer, (msg.sender, inputAmount)));
    }

    function call(address token, bytes memory data) private {
        (bool ok, bytes memory result) = token.call(data);
        require(ok && (result.length == 0 || abi.decode(result, (bool))), "token");
    }
}
