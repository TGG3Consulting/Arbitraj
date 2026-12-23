// SPDX-License-Identifier: MIT
pragma solidity 0.8.37;

import {IBalancerVault} from "./IPools.sol";

// Решение 585 ч. 4 (группа 1). Модуль шага BALANCER для книги Mangrove v2 (mangrove-core v2.0.1 MgvOfferTaking.sol
// marketOrderByTick L80-L86, flashloan L612-L631, payTakerMinusFees L811-L823; ядро Arbitrum 0x109d…3f61 —
// @mangrovedao/mangrove-deployments 2.2.4-6). poolId — tickSpacing рынка (монеты — assetIn / assetOut шага, ядро —
// неизменяемое поле). Обмен: marketOrderByTick(OLKey(выход, вход, tickSpacing), MAX_TICK, вход, fillWants = false) —
// ядро берёт вход transferFrom у модуля (approve ядру ровно на вход). Мейкер может откатить свой оффер — выход
// меньше, проверка выхода ≥ minimum откатывает всю транзакцию. Неистраченный вход — назад плательщику; награда за
// сбойные офферы (натив от ядра) — tx.origin (кошелёк сделки), на модуле ничего не остаётся.
// Развёртывание — владелец; адрес — dex.router, keccak кода — dex.module_runtime_hashes.

struct OLKey { address outbound_tkn; address inbound_tkn; uint256 tickSpacing; }

interface IMangroveCore {
    function marketOrderByTick(OLKey memory olKey, int256 maxTick, uint256 fillVolume, bool fillWants)
        external returns (uint256 takerGot, uint256 takerGave, uint256 bounty, uint256 feePaid);
}
interface IMangroveToken {
    function balanceOf(address owner) external view returns (uint256);
    function allowance(address owner, address spender) external view returns (uint256);
    function approve(address spender, uint256 amount) external returns (bool);
    function transfer(address to, uint256 amount) external returns (bool);
    function transferFrom(address from, address to, uint256 amount) external returns (bool);
}

contract MangroveModule {
    // Constants.sol: MAX_TICK = 887272 (предел цены протокола — «любая цена», минимум выхода проверяет модуль).
    int256 private constant MAX_TICK = 887272;
    IMangroveCore public immutable mangrove;
    bool transient private entered;

    event Paid(address indexed payer, address indexed recipient, uint256 indexed tickSpacing, address assetIn,
               address assetOut, uint256 spent, uint256 received);

    constructor(IMangroveCore core) {
        require(address(core).code.length > 0, "mangrove");
        mangrove = core;
    }

    // Награда за сбойные офферы (MgvOfferTaking.sol sendPenalty) — только от ядра во время шага.
    receive() external payable {
        require(entered && msg.sender == address(mangrove), "native");
    }

    function swap(IBalancerVault.SingleSwap calldata route, IBalancerVault.FundManagement calldata funds,
                  uint256 minimum, uint256 deadline) external returns (uint256 received) {
        uint256 spacing = uint256(route.poolId);
        require(!entered && route.kind == 0 && route.userData.length == 0 && funds.sender == msg.sender &&
                !funds.fromInternalBalance && !funds.toInternalBalance && block.timestamp <= deadline &&
                route.amount > 0 && funds.recipient != address(0) && spacing > 0 && spacing <= type(uint32).max &&
                route.assetIn != route.assetOut && route.assetIn != address(0) && route.assetOut != address(0), "step");
        entered = true;
        uint256 eth0 = address(this).balance;
        uint256 had = IMangroveToken(route.assetIn).balanceOf(address(this));
        uint256 out0 = IMangroveToken(route.assetOut).balanceOf(address(this));
        call(route.assetIn, abi.encodeCall(IMangroveToken.transferFrom, (msg.sender, address(this), route.amount)));
        require(IMangroveToken(route.assetIn).balanceOf(address(this)) == had + route.amount, "input");
        call(route.assetIn, abi.encodeCall(IMangroveToken.approve, (address(mangrove), route.amount)));
        mangrove.marketOrderByTick(OLKey(route.assetOut, route.assetIn, spacing), MAX_TICK, route.amount, false);
        if (IMangroveToken(route.assetIn).allowance(address(this), address(mangrove)) != 0) {
            call(route.assetIn, abi.encodeCall(IMangroveToken.approve, (address(mangrove), 0)));
        }
        uint256 left = IMangroveToken(route.assetIn).balanceOf(address(this)) - had;
        if (left > 0) call(route.assetIn, abi.encodeCall(IMangroveToken.transfer, (msg.sender, left)));
        received = IMangroveToken(route.assetOut).balanceOf(address(this)) - out0;
        require(received >= minimum && received > 0, "output");
        call(route.assetOut, abi.encodeCall(IMangroveToken.transfer, (funds.recipient, received)));
        uint256 bounty = address(this).balance - eth0;
        if (bounty > 0) {
            (bool ok,) = tx.origin.call{value: bounty}("");
            require(ok, "bounty");
        }
        emit Paid(msg.sender, funds.recipient, spacing, route.assetIn, route.assetOut, route.amount - left, received);
        entered = false;
    }

    function call(address token, bytes memory data) private {
        (bool ok, bytes memory result) = token.call(data);
        require(ok && (result.length == 0 || abi.decode(result, (bool))), "token");
    }
}
