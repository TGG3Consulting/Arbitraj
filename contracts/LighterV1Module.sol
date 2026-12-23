// SPDX-License-Identifier: MIT
pragma solidity 0.8.37;

import {IBalancerVault} from "./IPools.sol";

// Решение 585 ч. 4 (группа 1). Модуль шага BALANCER для книги Lighter V1 (Sourcify 42161 exact_match: Factory
// 0x3564…8af4, Router 0x033c…1d57 — Router.createMarketOrder L130-L138, subtractSafeBalanceCallback L147-L169;
// OrderBook.createMarketOrder / matchOrder). poolId — адрес книги (младшие 160 бит); книгу подтверждает неизменяемая
// фабрика: getOrderBookFromId(orderBookId()) = книга, factory.router() = роутер модуля. Комиссии у Lighter нет.
// Вход базы (token0 книги) — createMarketOrder(лоты = вход / sizeTick, priceBase = 1, ask). Вход котируемой — лоты и
// цена из plan(): по префиксам asks (цена мейкера p_k в единицах priceBase) — наибольшее min(лоты до k,
// вход / (p_k · priceMultiplier)); залог роутер берёт transferFrom у модуля (approve роутеру ровно на вход).
// Тот же выбор — quote/levels_fill.rs lighter_bid. Остаток входа (дробь лота, возврат книги) — назад плательщику,
// выход ≥ minimum — получателю. Развёртывание — владелец; адрес — dex.router, keccak кода — dex.module_runtime_hashes.

interface ILighterFactory {
    function router() external view returns (address);
    function getOrderBookFromId(uint8 orderBookId) external view returns (address);
}
interface ILighterBook {
    function orderBookId() external view returns (uint8);
    function token0() external view returns (address);
    function token1() external view returns (address);
    function sizeTick() external view returns (uint128);
    function priceMultiplier() external view returns (uint128);
}
interface ILighterRouter {
    function createMarketOrder(uint8 orderBookId, uint64 amount0Base, uint64 priceBase, bool isAsk) external;
    function getLimitOrders(uint8 orderBookId) external view returns (uint32[] memory, address[] memory,
        uint256[] memory, uint256[] memory, bool[] memory);
}
interface ILighterToken {
    function balanceOf(address owner) external view returns (uint256);
    function allowance(address owner, address spender) external view returns (uint256);
    function approve(address spender, uint256 amount) external returns (bool);
    function transfer(address to, uint256 amount) external returns (bool);
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
}

contract LighterV1Module {
    ILighterFactory public immutable factory;
    ILighterRouter public immutable router;
    bool transient private entered;

    event Paid(address indexed payer, address indexed recipient, address indexed book, address assetIn,
               address assetOut, uint256 spent, uint256 received);

    constructor(ILighterFactory original, ILighterRouter lighterRouter) {
        require(address(original).code.length > 0 && original.router() == address(lighterRouter), "roles");
        factory = original;
        router = lighterRouter;
    }

    function swap(IBalancerVault.SingleSwap calldata route, IBalancerVault.FundManagement calldata funds,
                  uint256 minimum, uint256 deadline) external returns (uint256 received) {
        require(!entered && route.kind == 0 && route.userData.length == 0 && funds.sender == msg.sender &&
                !funds.fromInternalBalance && !funds.toInternalBalance && block.timestamp <= deadline &&
                route.amount > 0 && funds.recipient != address(0) && uint256(route.poolId) <= type(uint160).max &&
                route.assetIn != route.assetOut, "step");
        entered = true;
        ILighterBook book = ILighterBook(address(uint160(uint256(route.poolId))));
        uint8 id = book.orderBookId();
        require(address(book) != address(0) && factory.getOrderBookFromId(id) == address(book), "book");
        bool ask = route.assetIn == book.token0() && route.assetOut == book.token1();
        require(ask || (route.assetIn == book.token1() && route.assetOut == book.token0()), "pair");
        uint256 had = ILighterToken(route.assetIn).balanceOf(address(this));
        uint256 out0 = ILighterToken(route.assetOut).balanceOf(address(this));
        call(route.assetIn, abi.encodeCall(ILighterToken.transferFrom, (msg.sender, address(this), route.amount)));
        require(ILighterToken(route.assetIn).balanceOf(address(this)) == had + route.amount, "input");
        call(route.assetIn, abi.encodeCall(ILighterToken.approve, (address(router), route.amount)));
        uint256 st = book.sizeTick();
        if (ask) {
            uint256 lots = route.amount / st;
            require(lots > 0 && lots <= type(uint64).max, "lot");
            router.createMarketOrder(id, uint64(lots), 1, true);
        } else {
            (uint256 n, uint256 p) = plan(id, route.amount, st, book.priceMultiplier());
            require(n > 0 && n <= type(uint64).max && p <= type(uint64).max, "plan");
            router.createMarketOrder(id, uint64(n), uint64(p), false);
        }
        if (ILighterToken(route.assetIn).allowance(address(this), address(router)) != 0) {
            call(route.assetIn, abi.encodeCall(ILighterToken.approve, (address(router), 0)));
        }
        uint256 left = ILighterToken(route.assetIn).balanceOf(address(this)) - had;
        if (left > 0) call(route.assetIn, abi.encodeCall(ILighterToken.transfer, (msg.sender, left)));
        received = ILighterToken(route.assetOut).balanceOf(address(this)) - out0;
        require(received >= minimum && received > 0, "output");
        call(route.assetOut, abi.encodeCall(ILighterToken.transfer, (funds.recipient, received)));
        emit Paid(msg.sender, funds.recipient, address(book), route.assetIn, route.assetOut, route.amount - left, received);
        entered = false;
    }

    // Лоты и цена покупки базы на вход `amount` (см. шапку). asks — в порядке списка книги (лучшая первой).
    function plan(uint8 id, uint256 amount, uint256 st, uint256 pm) public view returns (uint256 n, uint256 p) {
        (, , uint256[] memory a0, uint256[] memory a1, bool[] memory isAsk) = router.getLimitOrders(id);
        uint256 cum;
        uint256 last;
        for (uint256 k = 0; k < a0.length; ++k) {
            if (!isAsk[k] || a0[k] == 0 || a1[k] == 0) continue;
            uint256 den = a0[k] * pm;
            require(den != 0 && (a1[k] * st) % den == 0 && a0[k] % st == 0, "ask");
            uint256 price = a1[k] * st / den;
            require(price > 0 && price >= last, "order");
            last = price;
            uint256 upto = cum + a0[k] / st;
            uint256 cap = amount / (price * pm);
            uint256 lots = upto < cap ? upto : cap;
            if (lots > cum && lots > n) (n, p) = (lots, price);
            cum = upto;
        }
    }

    function call(address token, bytes memory data) private {
        (bool ok, bytes memory result) = token.call(data);
        require(ok && (result.length == 0 || abi.decode(result, (bool))), "token");
    }
}
