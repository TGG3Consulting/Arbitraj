// SPDX-License-Identifier: MIT
// ФИКСТУРА (решение 584): поставщик ликвидности пула Uniswap V4 с нативной currency0 (адрес 0) для v4native*.mjs —
// unlock → modifyLiquidity → погашение своих дельт: нативная — sync(0) + settle{value} (v4-core PoolManager.sol L279-L288,
// L349-L365), ERC-20 — sync → перевод → settle; положительная дельта — take. ETH на оплату — value вызова addV4 (остаток
// остаётся у фикстуры). В обменах исполнителя не участвует. Кода такого поставщика в репозитории нет (SingletonLp.sol —
// только ERC-20), поэтому отдельная фикстура; официальные контракты не меняются.
pragma solidity 0.8.37;

struct NlKey {
    address currency0;
    address currency1;
    uint24 fee;
    int24 tickSpacing;
    address hooks;
}

struct NlRange {
    int24 tickLower;
    int24 tickUpper;
    int256 liquidityDelta;
    bytes32 salt;
}

interface INlManager {
    function unlock(bytes calldata data) external returns (bytes memory);
    function modifyLiquidity(NlKey memory key, NlRange memory params, bytes calldata hookData) external returns (int256, int256);
    function exttload(bytes32 slot) external view returns (bytes32);
    function sync(address currency) external;
    function settle() external payable returns (uint256);
    function take(address currency, address to, uint256 amount) external;
}

interface INlErc20 {
    function transfer(address to, uint256 value) external returns (bool);
}

contract NativeLp {
    function addV4(address pm, NlKey calldata key, NlRange calldata r) external payable {
        INlManager(pm).unlock(abi.encode(key, r));
    }

    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        (NlKey memory key, NlRange memory r) = abi.decode(data, (NlKey, NlRange));
        INlManager(msg.sender).modifyLiquidity(key, r, "");
        _square(msg.sender, key.currency0);
        _square(msg.sender, key.currency1);
        return "";
    }

    function _square(address m, address c) internal {
        int256 d = int256(uint256(INlManager(m).exttload(keccak256(abi.encode(address(this), c)))));
        if (d < 0) {
            INlManager(m).sync(c);
            if (c == address(0)) {
                INlManager(m).settle{value: uint256(-d)}();
            } else {
                require(INlErc20(c).transfer(m, uint256(-d)), "lp transfer");
                INlManager(m).settle();
            }
        } else if (d > 0) {
            INlManager(m).take(c, address(this), uint256(d));
        }
    }

    receive() external payable {}
}
