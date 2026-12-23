// SPDX-License-Identifier: MIT
// Решение 580. Адаптер RouterLedger (SashimiSwap и класс «пара без денег») для шага BASIN штатного ArbExecutor V5:
// swapFrom(tokenIn, tokenOut, amount, minimum, recipient, deadline). Пара токенов не держит: её резерв — учёт Router02
// (getTokenInPair), выплату делает касса Router02. Поэтому перевод в пару запрещён: вход принимает адаптер, обмен делает
// сам Router02 вызовом swapExactTokensForTokensSupportingFeeOnTransferTokens (UniswapV2Router02 SashimiSwap, Sourcify
// 1/0xe4fe6a45f354e845f954cddee6084603cedb9410, L792-L805: _transferIn → учёт += прирост, выплата из кассы до pair.swap).
// Неизменяемые: FACTORY, ROUTER, VAULT, ROUTER_HASH (код Router02 закрепляет его factory и WETH — immutable в коде).
// Хеш кода хранилища не нужен (судья 19.12, Н14): хранилище вызывается роутером только при нехватке кассы, такой шаг бот
// не берёт; монеты адаптера хранилищу не разрешаются никогда. Развёртывание выполняет владелец (карточка в интерфейсе).
pragma solidity 0.8.37;

interface ILedgerFactory {
    function getPair(address, address) external view returns (address);
}
interface ILedgerPair {
    function router() external view returns (address);
}
interface ILedgerRouter {
    function vault() external view returns (address);
    function swapExactTokensForTokensSupportingFeeOnTransferTokens(
        uint256 amountIn, uint256 amountOutMin, address[] calldata path, address to, uint256 deadline) external;
}
interface ILedgerToken {
    function balanceOf(address) external view returns (uint256);
    function transferFrom(address, address, uint256) external returns (bool);
    function approve(address, uint256) external returns (bool);
}

contract RouterLedgerAdapter {
    address public immutable FACTORY;
    address public immutable ROUTER;
    address public immutable VAULT;
    bytes32 public immutable ROUTER_HASH;
    bool transient private entered;

    constructor(address factory, address router, address vault, bytes32 routerHash) {
        require(factory.code.length > 0 && router.codehash == routerHash && routerHash != bytes32(0), "roles");
        require(ILedgerRouter(router).vault() == vault, "vault");
        FACTORY = factory;
        ROUTER = router;
        VAULT = vault;
        ROUTER_HASH = routerHash;
    }

    // Вызов токена, допускающий ERC-20 без возвращаемого значения (USDT).
    function _call(address token, bytes memory data, string memory why) private {
        (bool ok, bytes memory ret) = token.call(data);
        require(ok && (ret.length == 0 || abi.decode(ret, (bool))), why);
    }

    function swapFrom(address tokenIn, address tokenOut, uint256 amount, uint256 minimum, address recipient, uint256 deadline)
        external returns (uint256 received)
    {
        require(!entered && block.timestamp <= deadline && amount > 0 && tokenIn != tokenOut, "order");
        entered = true;
        require(ROUTER.codehash == ROUTER_HASH && ILedgerRouter(ROUTER).vault() == VAULT, "router");
        address pair = ILedgerFactory(FACTORY).getPair(tokenIn, tokenOut);
        require(pair != address(0) && ILedgerPair(pair).router() == ROUTER, "market");
        require(recipient != address(0) && recipient != pair && recipient != ROUTER && recipient != VAULT, "recipient");
        ILedgerToken input = ILedgerToken(tokenIn);
        uint256 held = input.balanceOf(address(this));
        _call(tokenIn, abi.encodeCall(input.transferFrom, (msg.sender, address(this), amount)), "transfer");
        uint256 actual = input.balanceOf(address(this)) - held;
        require(actual > 0, "input");
        uint256 before = ILedgerToken(tokenOut).balanceOf(recipient);
        _call(tokenIn, abi.encodeCall(input.approve, (ROUTER, actual)), "approve");
        address[] memory path = new address[](2);
        path[0] = tokenIn;
        path[1] = tokenOut;
        ILedgerRouter(ROUTER).swapExactTokensForTokensSupportingFeeOnTransferTokens(actual, minimum, path, recipient, deadline);
        _call(tokenIn, abi.encodeCall(input.approve, (ROUTER, 0)), "reset");
        received = ILedgerToken(tokenOut).balanceOf(recipient) - before;
        require(received > 0 && received >= minimum, "payout");
        require(input.balanceOf(address(this)) == held, "rest");
        entered = false;
    }
}
