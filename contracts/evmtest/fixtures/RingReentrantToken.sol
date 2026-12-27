// SPDX-License-Identifier: MIT
// Файл: contracts/evmtest/fixtures/RingReentrantToken.sol
// Что делает: ФИКСТУРА (решение 705) — ReentrantToken с именем, знаком и decimals: их читает конструктор FewWrappedToken. В переводе
//   повторно входит в модуль RingAdapter и запоминает причину отката (lastRet). В сети не разворачивается.
// Кто вызывает: contracts/evmtest/ring.mjs. От чего зависит: fixtures/ReentrantToken.sol.
pragma solidity 0.8.37;

import "./ReentrantToken.sol";

contract RingReentrantToken is ReentrantToken {
    string public constant name = "Reentrant";
    string public constant symbol = "RE";
    uint8 public constant decimals = 18;

    constructor(uint256 supply) ReentrantToken(supply) {}
}
