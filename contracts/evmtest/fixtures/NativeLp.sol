// SPDX-License-Identifier: MIT
// ФИКСТУРА (решение 584): поставщик ликвидности пула Uniswap V4 с нативной currency0 (адрес 0) для v4native*.mjs —
// unlock → modifyLiquidity → погашение своих дельт: нативная — sync(0) + settle{value} (v4-core PoolManager.sol L279-L288,
// L349-L365), ERC-20 — sync → перевод → settle; положительная дельта — take. Дополнение И: то же для PancakeSwap Infinity
// CL / Bin — lock → lockAcquired → modifyLiquidity / mint у менеджера ключа → погашение дельт у Vault (infinity-core
// Vault.sol L158-L165, L238-L254; currencyDelta). ETH на оплату — value вызова addV4 (остаток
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

struct NlInfKey {
    address currency0;
    address currency1;
    address hooks;
    address poolManager;
    uint24 fee;
    bytes32 parameters;
}

struct NlBinMint {
    bytes32[] liquidityConfigs;
    bytes32 amountIn;
    bytes32 salt;
}

interface INlVault {
    function lock(bytes calldata data) external returns (bytes memory);
    function currencyDelta(address settler, address currency) external view returns (int256);
    function sync(address currency) external;
    function settle() external payable returns (uint256);
    function take(address currency, address to, uint256 amount) external;
}

interface INlCl {
    function modifyLiquidity(NlInfKey memory key, NlRange memory params, bytes calldata hookData) external returns (int256, int256);
}

interface INlBin {
    function mint(NlInfKey memory key, NlBinMint calldata params, bytes calldata hookData) external returns (int256);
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

    function addCl(address vault, NlInfKey calldata key, NlRange calldata r) external payable {
        INlVault(vault).lock(abi.encode(uint8(1), abi.encode(key, r)));
    }

    function addBin(address vault, NlInfKey calldata key, NlBinMint calldata m) external payable {
        INlVault(vault).lock(abi.encode(uint8(2), abi.encode(key, m)));
    }

    function lockAcquired(bytes calldata data) external returns (bytes memory) {
        (uint8 mode, bytes memory body) = abi.decode(data, (uint8, bytes));
        NlInfKey memory key;
        if (mode == 1) {
            NlRange memory r;
            (key, r) = abi.decode(body, (NlInfKey, NlRange));
            INlCl(key.poolManager).modifyLiquidity(key, r, "");
        } else {
            NlBinMint memory m;
            (key, m) = abi.decode(body, (NlInfKey, NlBinMint));
            INlBin(key.poolManager).mint(key, m, "");
        }
        _square(msg.sender, key.currency0, false);
        _square(msg.sender, key.currency1, false);
        return "";
    }

    function _square(address m, address c) internal {
        _square(m, c, true);
    }

    // Погасить свою дельту у менеджера (uni — PoolManager Uniswap V4, иначе Vault Infinity; методы sync / settle / take
    // у обоих с одной подписью).
    function _square(address m, address c, bool uni) internal {
        int256 d = uni
            ? int256(uint256(INlManager(m).exttload(keccak256(abi.encode(address(this), c)))))
            : INlVault(m).currencyDelta(address(this), c);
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
