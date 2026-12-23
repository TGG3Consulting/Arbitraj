// SPDX-License-Identifier: MIT
pragma solidity 0.8.37;

import {IBalancerVault} from "./IPools.sol";

// Решение 585 ч. 4 (суд: BrownFi — вариант А). Модуль шага BALANCER для пар BrownFi V2 / V3 (Sourcify 42161
// exact_match: BrownFiV2Pair.swap(uint,uint,address,bytes), BrownFiV3Pair.swap(uint,uint,address)). У пары нет
// view-квотера: swap задаёт ВЫХОД, вход берётся по балансу пары (у V3 выход ещё урезает γ-отсечка, излишек входа
// остаётся в паре). Модуль ищет наибольший выход под ТОЧНЫЙ вход бинпоиском пробных swap (каждая проба — вызов
// самого себя, который всегда откатывается с фактом пришедшего), затем делает swap на найденный выход.
// poolId: младшие 160 бит — пара, старшие — шаги бинпоиска (dex.oracle_amm_search_steps, 1…255).
// quote(...) — то же без исполнения: бот зовёт его в eth_simulateV1 (баланс входа модулю — подменой слота).
// Развёртывание — владелец; адрес — dex.router, keccak кода — dex.module_runtime_hashes.

interface IBrownFiFactory {
    function getPair(address tokenA, address tokenB) external view returns (address);
}
interface IBrownFiPair {
    function token0() external view returns (address);
    function token1() external view returns (address);
    function getReserves() external view returns (uint112, uint112, uint32);
}
interface IBrownFiPairV2 {
    function swap(uint256 amount0Out, uint256 amount1Out, address to, bytes calldata data) external;
}
interface IBrownFiPairV3 {
    function swap(uint256 amount0Out, uint256 amount1Out, address to) external;
}
interface IBrownFiToken {
    function balanceOf(address owner) external view returns (uint256);
    function transfer(address to, uint256 amount) external returns (bool);
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
}

contract BrownFiModule {
    IBrownFiFactory public immutable factory;
    bool public immutable v3;
    bool transient private entered;

    /// Итог пробы: столько выхода пришло модулю (проба всегда откатывается).
    error Got(uint256 received);

    event Paid(address indexed payer, address indexed recipient, address indexed pair, address assetIn,
               address assetOut, uint256 spent, uint256 received);

    constructor(IBrownFiFactory original, bool version3) {
        require(address(original).code.length > 0, "factory");
        factory = original;
        v3 = version3;
    }

    /// Шаг исполнителя: вход ровно route.amount (transferFrom у sender), выход ≥ minimum получателю, без остатков.
    function swap(IBalancerVault.SingleSwap calldata route, IBalancerVault.FundManagement calldata funds,
                  uint256 minimum, uint256 deadline) external returns (uint256 received) {
        require(!entered && route.kind == 0 && route.userData.length == 0 && funds.sender == msg.sender &&
                !funds.fromInternalBalance && !funds.toInternalBalance && block.timestamp <= deadline &&
                route.amount > 0 && funds.recipient != address(0), "step");
        entered = true;
        (address pair, uint256 steps) = decode(route.poolId);
        market(pair, route.assetIn, route.assetOut);
        uint256 had = IBrownFiToken(route.assetIn).balanceOf(address(this));
        call(route.assetIn, abi.encodeCall(IBrownFiToken.transferFrom, (msg.sender, address(this), route.amount)));
        require(IBrownFiToken(route.assetIn).balanceOf(address(this)) == had + route.amount, "input");
        (uint256 out, uint256 got) = search(pair, route.assetIn, route.amount, steps);
        require(out > 0 && got >= minimum && got > 0, "output");
        uint256 before = IBrownFiToken(route.assetOut).balanceOf(address(this));
        attempt(pair, route.assetIn, route.amount, out);
        received = IBrownFiToken(route.assetOut).balanceOf(address(this)) - before;
        require(received >= minimum && received > 0, "pool output");
        require(IBrownFiToken(route.assetIn).balanceOf(address(this)) == had, "input left");
        call(route.assetOut, abi.encodeCall(IBrownFiToken.transfer, (funds.recipient, received)));
        emit Paid(msg.sender, funds.recipient, pair, route.assetIn, route.assetOut, route.amount, received);
        entered = false;
    }

    /// Котировка: наибольший выход под точный вход (бинпоиск steps шагов). Вход должен лежать на модуле (в симуляции —
    /// подменой баланса). Возвращает фактически пришедшее на найденный выход (0 — ни одна проба не прошла).
    function quote(address pair, address tokenIn, uint256 amountIn, uint256 steps) external returns (uint256 received) {
        require(!entered && steps > 0 && steps < 256 && amountIn > 0, "quote");
        address other = otherOf(pair, tokenIn);
        market(pair, tokenIn, other);
        (, received) = search(pair, tokenIn, amountIn, steps);
    }

    /// Проба (только сам модуль): перевести вход паре, swap на выход `out`, откат с фактом пришедшего.
    function probe(address pair, address tokenIn, uint256 amountIn, uint256 out) external {
        require(msg.sender == address(this), "self");
        address other = otherOf(pair, tokenIn);
        uint256 before = IBrownFiToken(other).balanceOf(address(this));
        attempt(pair, tokenIn, amountIn, out);
        revert Got(IBrownFiToken(other).balanceOf(address(this)) - before);
    }

    function decode(bytes32 poolId) private pure returns (address pair, uint256 steps) {
        pair = address(uint160(uint256(poolId)));
        steps = uint256(poolId) >> 160;
        require(pair != address(0) && steps > 0 && steps < 256, "pool id");
    }

    function otherOf(address pair, address tokenIn) private view returns (address) {
        address t0 = IBrownFiPair(pair).token0();
        address t1 = IBrownFiPair(pair).token1();
        require(tokenIn == t0 || tokenIn == t1, "token");
        return tokenIn == t0 ? t1 : t0;
    }

    /// Пара зарегистрирована неизменяемой фабрикой и торгует именно этими токенами.
    function market(address pair, address tokenIn, address tokenOut) private view {
        require(tokenIn != tokenOut && factory.getPair(tokenIn, tokenOut) == pair && pair != address(0) &&
                otherOf(pair, tokenIn) == tokenOut, "market");
    }

    /// Бинпоиск наибольшего выхода `out` (младше резерва выхода), при котором проба прошла. Возвращает (out, пришло).
    function search(address pair, address tokenIn, uint256 amountIn, uint256 steps)
        private returns (uint256 best, uint256 got) {
        (uint112 r0, uint112 r1,) = IBrownFiPair(pair).getReserves();
        uint256 hi = tokenIn == IBrownFiPair(pair).token0() ? r1 : r0;
        uint256 lo = 0;
        for (uint256 i = 0; i < steps && lo < hi; ++i) {
            uint256 mid = lo + (hi - lo + 1) / 2;
            try this.probe(pair, tokenIn, amountIn, mid) {
                revert("probe");
            } catch (bytes memory reason) {
                if (reason.length == 36 && bytes4(reason) == Got.selector) {
                    uint256 received = abi.decode(slice(reason), (uint256));
                    lo = mid;
                    best = mid;
                    got = received;
                } else {
                    hi = mid - 1;
                }
            }
        }
    }

    function slice(bytes memory reason) private pure returns (bytes memory out) {
        out = new bytes(32);
        for (uint256 i = 0; i < 32; ++i) out[i] = reason[i + 4];
    }

    function attempt(address pair, address tokenIn, uint256 amountIn, uint256 out) private {
        call(tokenIn, abi.encodeCall(IBrownFiToken.transfer, (pair, amountIn)));
        bool zero = tokenIn == IBrownFiPair(pair).token0();
        (uint256 a0, uint256 a1) = zero ? (uint256(0), out) : (out, uint256(0));
        if (v3) {
            IBrownFiPairV3(pair).swap(a0, a1, address(this));
        } else {
            IBrownFiPairV2(pair).swap(a0, a1, address(this), "");
        }
    }

    function call(address token, bytes memory data) private {
        (bool ok, bytes memory result) = token.call(data);
        require(ok && (result.length == 0 || abi.decode(result, (bool))), "token");
    }
}
