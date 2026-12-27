// SPDX-License-Identifier: MIT
// Решение 705. Модуль Ring Exchange для шага BASIN штатного ArbExecutor V5 и новее: swapFrom(tokenIn, tokenOut, amount,
// minimum, recipient, deadline). Пара Ring держит обёртки Few (fwTokenIn / fwTokenOut), а маршрут идёт исходными монетами,
// поэтому одна транзакция: вход плательщика → обёртка сразу в пару (FewWrappedToken.wrapTo) → обмен пары → разворачивание
// выхода получателю (unwrapTo). Обёртка — один к одному, своей цены у неё нет (Sourcify 1/0x7d86394139bf1122e82fdf45bb4e3b038a4464dd,
// FewWrappedToken.sol L165-L186); swap пары доступен любому вызывающему, комиссия 0,3 % (Sourcify 1/0xeb2a625b704d73e82946d8d026e1f588eed06416,
// SwapV2Pair.sol L159-L190).
// Адреса пары и обёрток берутся только у закреплённых фабрик. Модуль тратит монеты только msg.sender, своих не хранит:
// остатки входа и обёртки выхода после обмена — прежние, разрешение обёртке — ноль. Владельца, настроек и обновления нет.
pragma solidity 0.8.37;

interface IRingFactory {
    function getPair(address a, address b) external view returns (address);
}

interface IFewFactory {
    function getWrappedToken(address original) external view returns (address);
}

interface IRingToken {
    function balanceOf(address who) external view returns (uint256);
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
    function approve(address spender, uint256 amount) external returns (bool);
}

interface IFewToken is IRingToken {
    function token() external view returns (address);
    function wrapTo(uint256 amount, address to) external returns (uint256);
    function unwrapTo(uint256 amount, address to) external returns (uint256);
}

interface IRingPair {
    function factory() external view returns (address);
    function getReserves() external view returns (uint112 reserve0, uint112 reserve1, uint32 stamp);
    function swap(uint256 amount0Out, uint256 amount1Out, address to, bytes calldata data) external;
}

contract RingAdapter {
    IRingFactory public immutable factory;
    IFewFactory public immutable few;
    bool transient private entered;

    constructor(IRingFactory pairs, IFewFactory wrappers) {
        require(address(pairs).code.length > 0 && address(wrappers).code.length > 0, "factories");
        factory = pairs;
        few = wrappers;
    }

    function swapFrom(address tokenIn, address tokenOut, uint256 amount, uint256 minimum,
                      address recipient, uint256 deadline) external returns (uint256 received) {
        require(!entered && block.timestamp <= deadline && tokenIn != tokenOut && amount > 0, "order");
        entered = true;
        IFewToken wrappedIn = _wrapper(tokenIn);
        IFewToken wrappedOut = _wrapper(tokenOut);
        address pair = factory.getPair(address(wrappedIn), address(wrappedOut));
        require(pair != address(0) && IRingPair(pair).factory() == address(factory), "market");
        require(recipient != address(0) && recipient != address(this) && recipient != pair &&
                recipient != address(wrappedIn) && recipient != address(wrappedOut), "recipient");

        IRingToken input = IRingToken(tokenIn);
        IRingToken output = IRingToken(tokenOut);
        uint256 held = input.balanceOf(address(this));
        uint256 payer = input.balanceOf(msg.sender);
        uint256 before = output.balanceOf(recipient);
        _call(tokenIn, abi.encodeCall(input.transferFrom, (msg.sender, address(this), amount)));
        require(payer - input.balanceOf(msg.sender) == amount, "spent");
        uint256 actual = input.balanceOf(address(this)) - held;
        require(actual > 0, "input");

        _call(tokenIn, abi.encodeCall(input.approve, (address(wrappedIn), actual)));
        wrappedIn.wrapTo(actual, pair);
        uint256 out = _swap(pair, wrappedIn, wrappedOut);
        wrappedOut.unwrapTo(out, recipient);
        // Обёртка списывает ровно actual; монета с иным учётом разрешения — снять остаток.
        _call(tokenIn, abi.encodeCall(input.approve, (address(wrappedIn), 0)));

        require(input.balanceOf(address(this)) == held, "rest");
        received = output.balanceOf(recipient) - before;
        require(received > 0 && received >= minimum, "payout");
        entered = false;
    }

    // Обмен пары по её же правилу: вход — баланс обёртки сверх резерва, комиссия 3/1000. Обёртка выхода приходит модулю.
    function _swap(address pair, IFewToken wrappedIn, IFewToken wrappedOut) private returns (uint256 out) {
        bool zeroIn = address(wrappedIn) < address(wrappedOut);
        (uint256 r0, uint256 r1,) = IRingPair(pair).getReserves();
        (uint256 rIn, uint256 rOut) = zeroIn ? (r0, r1) : (r1, r0);
        uint256 paid = (wrappedIn.balanceOf(pair) - rIn) * 997;
        out = paid * rOut / (rIn * 1000 + paid);
        require(out > 0, "empty");
        uint256 mine = wrappedOut.balanceOf(address(this));
        IRingPair(pair).swap(zeroIn ? 0 : out, zeroIn ? out : 0, address(this), "");
        require(wrappedOut.balanceOf(address(this)) == mine + out, "wrapped");
    }

    // Каноническая обёртка исходной монеты: из фабрики Few, и сама называет эту монету.
    function _wrapper(address original) private view returns (IFewToken wrapped) {
        wrapped = IFewToken(few.getWrappedToken(original));
        require(address(wrapped) != address(0) && wrapped.token() == original, "wrapper");
    }

    // Вызов монеты, допускающий ERC-20 без возвращаемого значения (USDT).
    function _call(address token, bytes memory data) private {
        (bool ok, bytes memory ret) = token.call(data);
        require(ok && (ret.length == 0 || abi.decode(ret, (bool))), "erc20");
    }
}
