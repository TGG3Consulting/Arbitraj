// SPDX-License-Identifier: MIT
// ФИКСТУРА (решение 584): поддельный «менеджер» шага UNI_V4 с нативным ключом для v4native_cases.mjs — на unlock зовёт
// unlockCallback исполнителя данными шага с одним изменённым байтом в конце (крючок ключа; слово currency0 = 0 остаётся,
// так что фронт v7 ведёт вызов модулю): отправитель — менеджер шага, но хеш данных не тот → модуль обязан откатить «pool».
// Кода такого поддельщика в репозитории нет (FakeManager.sol врёт дельтами, а не данными).
pragma solidity 0.8.37;

contract NativeFakeManager {
    function unlock(bytes calldata data) external returns (bytes memory) {
        bytes memory d = data;
        d[d.length - 1] = d[d.length - 1] ^ 0x01;
        (bool ok, bytes memory r) = msg.sender.call(abi.encodeWithSignature("unlockCallback(bytes)", d));
        if (!ok) {
            assembly {
                revert(add(r, 32), mload(r))
            }
        }
        return r;
    }
}
