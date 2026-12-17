// SPDX-License-Identifier: MIT
// Файл: contracts/evmtest/fixtures/FlashFakeLender.sol
// Что делает: ФИКСТУРА для EVM-теста заёмщика FlashCycle (проект DEX↔DEX, 14.2; И3): поддельный «кредитор» вида
//   uniswap_v4. take переводит свои токены, sync / settle ничего не считают (займ «честный» по деньгам). unlock(data):
//   режим 0 — зовёт unlockCallback дважды с теми же данными («повторный колбэк»), 1 — не зовёт вовсе («кредитор не позвал
//   колбэк»), 2 — с изменёнными данными (хеш не тот), 3 — зовёт другой колбэк (lockAcquired — вид займа не тот).
//   Заёмщик обязан откатить всё во всех режимах. В сети не разворачивается.
// Кто вызывает: contracts/evmtest/flash.mjs.
// От чего зависит: ничего.
// Настройки: нет.
pragma solidity 0.8.37;

interface IFlashCallbacks {
    function unlockCallback(bytes calldata data) external returns (bytes memory);
    function lockAcquired(bytes calldata data) external returns (bytes memory);
}

interface IFakeToken {
    function transfer(address to, uint256 v) external returns (bool);
}

contract FlashFakeLender {
    uint8 public mode;

    constructor(uint8 m) {
        mode = m;
    }

    function take(address token, address to, uint256 amount) external {
        require(IFakeToken(token).transfer(to, amount), "take");
    }

    function sync(address) external {}

    function settle() external payable returns (uint256) {
        return 0;
    }

    function unlock(bytes calldata data) external returns (bytes memory) {
        if (mode == 0) {
            IFlashCallbacks(msg.sender).unlockCallback(data);
            return IFlashCallbacks(msg.sender).unlockCallback(data);
        }
        if (mode == 2) return IFlashCallbacks(msg.sender).unlockCallback(abi.encodePacked(data, uint256(1)));
        if (mode == 3) return IFlashCallbacks(msg.sender).lockAcquired(data);
        return "";
    }
}
