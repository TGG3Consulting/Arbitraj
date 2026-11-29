// SPDX-License-Identifier: MIT
// Файл: contracts/evmtest/fixtures/BalancerV3Buf.sol
// Что делает: ФИКСТУРА для EVM-теста шага BALANCER_V3_BUF (T488-03). Хранилище — официальный код (vendor/balancer-deployments,
//   артефакты развёрнутого Vault V3 20241204), обёртка — официальный ERC4626 OpenZeppelin 5.0.2 (vendor/openzeppelin-contracts-5.0.2);
//   здесь только:
//   1) Erc4626Fixture — конкретный токен-обёртка поверх абстрактного ERC4626 OZ (конструктор: базовый токен, имя «W»);
//   2) BalancerV3BufLp.initBuffer — первая ликвидность буфера: unlock → initializeBuffer(обёртка, базовый, обёртка, 0, себе)
//      (VaultAdmin, через fallback Vault) → перевод обеих сумм хранилищу + settle (как BufferRouter.initializeBufferHook
//      официальной периферии: _takeTokenIn — перевод и settle);
//   3) quoteBuf — котировка точного входа официальным путём хранилища: quote(данные) (VaultExtension, только при
//      tx.origin = 0) → bHook: WRAP в буфере wIn (если задан) → swap(EXACT_IN, пул, сумма, предел 0) → UNWRAP в буфере
//      wOut (если задан) — тот же порядок, что у шага BALANCER_V3_BUF исполнителя и BatchRouter (шаги-буферы); состояние
//      не меняется (тест вызывает в checkpoint и откатывает).
// Кто вызывает: contracts/evmtest/balancerv3_buf.mjs.
// От чего зависит: подписи @balancer-labs/v3-interfaces IVaultMain (unlock, settle, swap, erc4626BufferWrapOrUnwrap),
//   IVaultAdmin (initializeBuffer), IVaultExtension (quote) — build-info 20241204-v3-vault (balancer-deployments@b55dc2b8);
//   OpenZeppelin ERC4626 5.0.2.
// Настройки: нет.
pragma solidity 0.8.37;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {ERC4626} from "@openzeppelin/contracts/token/ERC20/extensions/ERC4626.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";

contract Erc4626Fixture is ERC4626 {
    constructor(IERC20 asset_) ERC20("W", "W") ERC4626(asset_) {}
}

struct BufSwapParams {
    uint8 kind;
    address pool;
    address tokenIn;
    address tokenOut;
    uint256 amountGivenRaw;
    uint256 limitRaw;
    bytes userData;
}

struct BufParams {
    uint8 kind;
    uint8 direction;
    address wrappedToken;
    uint256 amountGivenRaw;
    uint256 limitRaw;
}

interface IBufVault {
    function unlock(bytes calldata data) external returns (bytes memory);
    function initializeBuffer(address wrapped, uint256 underlying, uint256 wrappedAmt, uint256 minShares, address owner)
        external
        returns (uint256);
    function settle(address token, uint256 amountHint) external returns (uint256);
    function swap(BufSwapParams memory p) external returns (uint256, uint256, uint256);
    function erc4626BufferWrapOrUnwrap(BufParams memory p) external returns (uint256, uint256, uint256);
    function quote(bytes calldata data) external returns (bytes memory);
}

interface IBufToken {
    function transfer(address to, uint256 amount) external returns (bool);
    function asset() external view returns (address);
}

contract BalancerV3BufLp {
    // Первая ликвидность буфера обёртки w: u базового и wa обёртки — на балансе этого контракта. Ошибки: откат хранилища.
    function initBuffer(address vault, address w, uint256 u, uint256 wa) external {
        IBufVault(vault).unlock(abi.encodeCall(this.initHook, (vault, w, u, wa)));
    }

    function initHook(address vault, address w, uint256 u, uint256 wa) external {
        require(msg.sender == vault, "vault");
        IBufVault(vault).initializeBuffer(w, u, wa, 0, address(this));
        address a = IBufToken(w).asset();
        require(IBufToken(a).transfer(vault, u) && IBufToken(w).transfer(vault, wa), "transfer");
        IBufVault(vault).settle(a, u);
        IBufVault(vault).settle(w, wa);
    }

    // Котировка точного входа: (WRAP) → swap → (UNWRAP). tIn / tOut — токены пула; wIn / wOut — обёртки (0 — нет).
    function quoteBuf(address vault, address pool, address tIn, address tOut, address wIn, address wOut, uint256 amount)
        external
        returns (uint256)
    {
        bytes memory r =
            IBufVault(vault).quote(abi.encodeCall(this.bHook, (vault, pool, tIn, tOut, wIn, wOut, amount)));
        return abi.decode(r, (uint256));
    }

    function bHook(address vault, address pool, address tIn, address tOut, address wIn, address wOut, uint256 amount)
        external
        returns (uint256 out)
    {
        require(msg.sender == vault, "vault");
        if (wIn != address(0)) (,, amount) = IBufVault(vault).erc4626BufferWrapOrUnwrap(BufParams(0, 0, wIn, amount, 0));
        (,, out) = IBufVault(vault).swap(BufSwapParams(0, pool, tIn, tOut, amount, 0, ""));
        if (wOut != address(0)) (,, out) = IBufVault(vault).erc4626BufferWrapOrUnwrap(BufParams(0, 1, wOut, out, 0));
    }
}
