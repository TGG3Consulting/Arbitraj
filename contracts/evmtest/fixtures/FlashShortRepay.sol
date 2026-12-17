// SPDX-License-Identifier: MIT
// Файл: contracts/evmtest/fixtures/FlashShortRepay.sol
// Что делает: ФИКСТУРА для EVM-теста заёмщика FlashCycle (проект DEX↔DEX, 14.2; И1): заёмщик, возвращающий займ на
//   `short` wei меньше, у ОФИЦИАЛЬНЫХ кредиторов Balancer V2 (возврат переводом), Balancer V3 (sendTo / перевод /
//   settle), Uniswap V4 PoolManager и PancakeSwap Infinity Vault (take / sync / перевод / settle). short = 0 — контроль
//   (займ проходит), short = 1 — кредитор обязан откатить всё («вернул на 1 wei меньше»). В сети не разворачивается.
// Кто вызывает: contracts/evmtest/flash.mjs.
// От чего зависит: подписи кредиторов — contracts/IFlashLenders.sol (ссылки на официальные исходники там).
// Настройки: нет.
pragma solidity 0.8.37;

interface IShortToken {
    function transfer(address to, uint256 v) external returns (bool);
}

interface IShortLender {
    function flashLoan(address recipient, address[] calldata tokens, uint256[] calldata amounts, bytes calldata data) external;
    function unlock(bytes calldata data) external returns (bytes memory);
    function lock(bytes calldata data) external returns (bytes memory);
    function sendTo(address token, address to, uint256 amount) external;
    function settle(address token, uint256 hint) external returns (uint256);
    function sync(address currency) external;
    function take(address currency, address to, uint256 amount) external;
    function settle() external payable returns (uint256);
}

contract FlashShortRepay {
    uint256 short;

    function bv2(address vault, address token, uint256 amount, uint256 s) external {
        short = s;
        address[] memory t = new address[](1);
        uint256[] memory a = new uint256[](1);
        (t[0], a[0]) = (token, amount);
        IShortLender(vault).flashLoan(address(this), t, a, "");
    }

    function receiveFlashLoan(address[] calldata t, uint256[] calldata a, uint256[] calldata f, bytes calldata) external {
        IShortToken(t[0]).transfer(msg.sender, a[0] + f[0] - short);
    }

    function bv3(address vault, address token, uint256 amount, uint256 s) external {
        short = s;
        IShortLender(vault).unlock(abi.encodeCall(this.bv3cb, (token, amount)));
    }

    function bv3cb(address token, uint256 amount) external {
        IShortLender(msg.sender).sendTo(token, address(this), amount);
        IShortToken(token).transfer(msg.sender, amount - short);
        IShortLender(msg.sender).settle(token, amount);
    }

    function single(address lender, bool uni, address token, uint256 amount, uint256 s) external {
        short = s;
        if (uni) IShortLender(lender).unlock(abi.encode(token, amount));
        else IShortLender(lender).lock(abi.encode(token, amount));
    }

    function unlockCallback(bytes calldata d) external returns (bytes memory) {
        _single(d);
        return "";
    }

    function lockAcquired(bytes calldata d) external returns (bytes memory) {
        _single(d);
        return "";
    }

    function _single(bytes calldata d) internal {
        (address token, uint256 amount) = abi.decode(d, (address, uint256));
        IShortLender(msg.sender).take(token, address(this), amount);
        IShortLender(msg.sender).sync(token);
        IShortToken(token).transfer(msg.sender, amount - short);
        IShortLender(msg.sender).settle();
    }
}
