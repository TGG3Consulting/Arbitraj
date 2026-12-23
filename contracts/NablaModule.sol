// SPDX-License-Identifier: MIT
pragma solidity 0.8.37;

import {IBalancerVault} from "./IPools.sol";

// Решение 585 ч. 4 (суд: Nabla — вариант А). Модуль шага BALANCER для Nabla (docs.nabla.fi, NablaPortal):
// Portal.swapExactTokensForTokens(amountIn, amountOutMin, [in, out], [router], to, deadline, priceUpdateData) с ПУСТЫМ
// priceUpdateData и value = 0 (внешний API цен Nabla не делается — ответ владельца А: торгуем только при свежей цене
// на цепи). poolId — адрес роутера (младшие 160 бит, старшие — нули). Портал неизменяем (конструктор).
// Вход ровно route.amount (transferFrom у вызывающего), выход ≥ minimum получателю, без остатков на модуле.
// quote(...) — квотер Portal с ценами адаптера роутера на том же блоке (4-й аргумент развёрнутого Portal, 0x20995e88):
// одним чтением для лесенки, сверки и пробы бота. Цена старше предела адаптера — откат.
// Развёртывание — владелец; адрес — dex.router, keccak кода — dex.module_runtime_hashes.

interface INablaPortal {
    function getRouterAssets(address router) external view returns (address[] memory);
    function swapExactTokensForTokens(uint256 amountIn, uint256 amountOutMin, address[] calldata tokenPath,
        address[] calldata routerPath, address to, uint256 deadline, bytes[] calldata priceUpdateData)
        external payable returns (uint256 amountOut);
    function quoteSwapExactTokensForTokens(uint256 amountIn, address[] calldata tokenPath, address[] calldata routerPath,
        uint256[] calldata tokenPrices) external view returns (uint256 amountOut);
}
interface INablaRouter {
    function oracleAdapter() external view returns (address);
}
interface INablaPrices {
    function getAssetPrice(address asset) external view returns (uint256);
}
interface INablaToken {
    function balanceOf(address owner) external view returns (uint256);
    function allowance(address owner, address spender) external view returns (uint256);
    function approve(address spender, uint256 amount) external returns (bool);
    function transfer(address to, uint256 amount) external returns (bool);
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
}

contract NablaModule {
    INablaPortal public immutable portal;
    bool transient private entered;

    event Paid(address indexed payer, address indexed recipient, address indexed router, address assetIn,
               address assetOut, uint256 spent, uint256 received);

    constructor(INablaPortal original) {
        require(address(original).code.length > 0, "portal");
        portal = original;
    }

    function swap(IBalancerVault.SingleSwap calldata route, IBalancerVault.FundManagement calldata funds,
                  uint256 minimum, uint256 deadline) external returns (uint256 received) {
        require(!entered && route.kind == 0 && route.userData.length == 0 && funds.sender == msg.sender &&
                !funds.fromInternalBalance && !funds.toInternalBalance && block.timestamp <= deadline &&
                route.amount > 0 && funds.recipient != address(0) && uint256(route.poolId) <= type(uint160).max &&
                route.assetIn != route.assetOut, "step");
        entered = true;
        address router = address(uint160(uint256(route.poolId)));
        require(router != address(0) && listed(router, route.assetIn, route.assetOut), "market");
        uint256 had = INablaToken(route.assetIn).balanceOf(address(this));
        uint256 out0 = INablaToken(route.assetOut).balanceOf(address(this));
        call(route.assetIn, abi.encodeCall(INablaToken.transferFrom, (msg.sender, address(this), route.amount)));
        require(INablaToken(route.assetIn).balanceOf(address(this)) == had + route.amount, "input");
        call(route.assetIn, abi.encodeCall(INablaToken.approve, (address(portal), route.amount)));
        address[] memory tokens = new address[](2);
        (tokens[0], tokens[1]) = (route.assetIn, route.assetOut);
        address[] memory routers = new address[](1);
        routers[0] = router;
        portal.swapExactTokensForTokens(route.amount, minimum, tokens, routers, address(this), deadline, new bytes[](0));
        if (INablaToken(route.assetIn).allowance(address(this), address(portal)) != 0) {
            call(route.assetIn, abi.encodeCall(INablaToken.approve, (address(portal), 0)));
        }
        require(INablaToken(route.assetIn).balanceOf(address(this)) == had, "input left");
        received = INablaToken(route.assetOut).balanceOf(address(this)) - out0;
        require(received >= minimum && received > 0, "output");
        call(route.assetOut, abi.encodeCall(INablaToken.transfer, (funds.recipient, received)));
        emit Paid(msg.sender, funds.recipient, router, route.assetIn, route.assetOut, route.amount, received);
        entered = false;
    }

    /// Котировка: выход Portal на точный вход по ценам адаптера роутера. Откат — цена устарела, нет пула актива, предел.
    function quote(address router, address tokenIn, address tokenOut, uint256 amountIn) external view returns (uint256) {
        INablaPrices oracle = INablaPrices(INablaRouter(router).oracleAdapter());
        address[] memory tokens = new address[](2);
        (tokens[0], tokens[1]) = (tokenIn, tokenOut);
        address[] memory routers = new address[](1);
        routers[0] = router;
        uint256[] memory prices = new uint256[](2);
        (prices[0], prices[1]) = (oracle.getAssetPrice(tokenIn), oracle.getAssetPrice(tokenOut));
        return portal.quoteSwapExactTokensForTokens(amountIn, tokens, routers, prices);
    }

    function listed(address router, address a, address b) private view returns (bool okA) {
        address[] memory assets = portal.getRouterAssets(router);
        bool okB;
        for (uint256 i = 0; i < assets.length; ++i) {
            if (assets[i] == a) okA = true;
            if (assets[i] == b) okB = true;
        }
        okA = okA && okB;
    }

    function call(address token, bytes memory data) private {
        (bool ok, bytes memory result) = token.call(data);
        require(ok && (result.length == 0 || abi.decode(result, (bool))), "token");
    }
}
