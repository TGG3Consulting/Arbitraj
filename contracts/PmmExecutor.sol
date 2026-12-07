// SPDX-License-Identifier: MIT
// Файл: contracts/PmmExecutor.sol.
// Что делает: исполняет один обмен ElfomoFi или LunarBase в любой EVM-сети (первая — BSC, решение 504), проверяя
//   полный вход и зачисление на кошелёк. Сеть, адреса рынков, хранилище ElfomoFi, встречная монета, обёртка нативной
//   монеты и список монет ElfomoFi задаются один раз в конструкторе (immutable / хранилище без сеттеров, владельца нет).
// Кто вызывает: кошелёк через штатный прямой путь исполнения (exec/bundle.rs: execute(market, a, b, amount, minimum,
//   deadline) на адрес dex.router); проверки исполнения — scripts/record_pmm_executor_bsc.py в GitHub Actions.
// От чего зависит: ABI рынков — contracts/IBasePmm.sol (ElfomoFi Router, LunarBase pool, WETH9-совместимая обёртка).
//   Селекторы сверены по runtime BSC: ElfomoFi router 0xf0f0…5f73 (getAmountOut 4aa06652, swap 598edcad), LunarBase
//   реализация 0x68f8…3cb5 (X c1599bd9, Y 45b3fe42, quoteExactIn 12be4fe0, swapExactIn 25d2e751, swapExactInNative
//   611b1c30) — docs/notes/bsc-pmm-executors-2026-12-07.md.
// Настройки бота: dex.router (адрес этого модуля), dex.kind (elfomofi_module / lunarbase_module), dex.deadline_s,
//   dex.module_runtime_hashes и dex.pmm_module_bindings (PC инструкций PUSH32 immutable ELFOMO/VAULT/LUNAR).
pragma solidity 0.8.37;

import {IElfomoRouter, IElfomoToken, ILunarPool, IBaseWrappedEther} from "./IBasePmm.sol";

/// Роли пула LunarBase, читаемые при размещении: X — нативная монета (адрес 0), Y — встречная монета.
interface ILunarRoles {
    function X() external view returns (address);
    function Y() external view returns (address);
}

contract PmmExecutor {
    uint256 private immutable CHAIN;
    address private immutable ELFOMO;
    address private immutable VAULT;
    address private immutable LUNAR;
    address private immutable COUNTER;
    address private immutable WRAPPED;
    /// Монеты ElfomoFi против COUNTER — задаются только конструктором (getSupportedPairs роутера на блоке размещения).
    mapping(address => bool) private elfomoBase;
    bool private trading;

    error InvalidOrder();
    error UnsupportedToken();
    error InsufficientOutput();
    error ExhaustedVault();
    error PartialFill();
    error ClosedMarket();
    error InvalidSetup();

    /// Принимает: ожидаемый chainId сети размещения, роутер и хранилище ElfomoFi, монеты ElfomoFi, пул LunarBase,
    /// встречную монету обоих рынков, обёртку нативной монеты. Ошибки: InvalidSetup — другая сеть, пустой адрес или
    /// адрес без кода, повтор монеты, монета = встречная, у LunarBase X() не нативная монета или Y() не встречная.
    constructor(uint256 chain, address elfomo, address vault, address[] memory bases, address lunar,
                address counter, address wrapped) {
        if (chain != block.chainid || bases.length == 0) revert InvalidSetup();
        address[5] memory roles = [elfomo, vault, lunar, counter, wrapped];
        for (uint256 i; i < roles.length; ++i) {
            if (roles[i].code.length == 0) revert InvalidSetup();
            for (uint256 j; j < i; ++j) if (roles[i] == roles[j]) revert InvalidSetup();
        }
        for (uint256 i; i < bases.length; ++i) {
            address base = bases[i];
            if (base == counter || base.code.length == 0 || elfomoBase[base]) revert InvalidSetup();
            elfomoBase[base] = true;
        }
        if (ILunarRoles(lunar).X() != address(0) || ILunarRoles(lunar).Y() != counter) revert InvalidSetup();
        CHAIN = chain;
        ELFOMO = elfomo;
        VAULT = vault;
        LUNAR = lunar;
        COUNTER = counter;
        WRAPPED = wrapped;
    }

    /// Нативную монету присылают только обёртка (withdraw) и LunarBase (выплата X) во время своего обмена.
    receive() external payable {
        if (!trading || (msg.sender != WRAPPED && msg.sender != LUNAR)) revert InvalidOrder();
    }

    /// Пара рынка: одна сторона — COUNTER, другая — монета из списка ElfomoFi или обёртка (LunarBase: X нативная).
    function supported(address market, address a, address b) private view returns (bool) {
        address other = a == COUNTER ? b : (b == COUNTER ? a : address(0));
        if (other == address(0) || other == COUNTER) return false;
        return market == ELFOMO ? elfomoBase[other] : (market == LUNAR && other == WRAPPED);
    }

    /// Котировка ElfomoFi от адреса модуля (taker = модуль). Ошибки: UnsupportedToken, ExhaustedVault.
    function getAmountOut(address a, address b, uint256 amount) public view returns (uint256 out) {
        if (block.chainid != CHAIN || !supported(ELFOMO, a, b)) revert UnsupportedToken();
        out = IElfomoRouter(ELFOMO).getAmountOut(a, b, amount);
        if (out >= IElfomoToken(b).balanceOf(VAULT) || out >= IElfomoToken(b).allowance(VAULT, ELFOMO)) revert ExhaustedVault();
    }

    /// Котировка LunarBase: обёртка подменяется нативным адресом 0. Ошибки: UnsupportedToken, ClosedMarket.
    function quoteLunar(address a, address b, uint256 amount) public view returns (uint256) {
        if (block.chainid != CHAIN || !supported(LUNAR, a, b)) revert UnsupportedToken();
        ILunarPool pool = ILunarPool(LUNAR);
        if (pool.paused() || !pool.isFresh()) revert ClosedMarket();
        return pool.quoteExactIn(a == WRAPPED ? address(0) : a, b == WRAPPED ? address(0) : b, amount);
    }

    /// Принимает рынок (ELFOMO или LUNAR), вход a, выход b, объём, минимум, срок. Списывает ровно amount с вызывающего,
    /// зачисляет выход вызывающему; у модуля не остаётся ни монет, ни нативной монеты, ни разрешений. Возвращает
    /// фактический прирост b у вызывающего. Ошибки: InvalidOrder, UnsupportedToken, InsufficientOutput, PartialFill.
    function execute(address market, address a, address b, uint256 amount, uint256 minimum,
                     uint256 deadline) external returns (uint256 received) {
        if (block.chainid != CHAIN || trading || deadline < block.timestamp ||
            minimum == 0 || amount == 0 || amount > uint256(type(int256).max)) revert InvalidOrder();
        if (market != ELFOMO && market != LUNAR) revert InvalidOrder();
        if (!supported(market, a, b)) revert UnsupportedToken();
        trading = true;
        IElfomoToken input = IElfomoToken(a);
        IElfomoToken output = IElfomoToken(b);
        uint256 beforeIn = input.balanceOf(msg.sender);
        uint256 beforeOut = output.balanceOf(msg.sender);
        uint256 heldIn = input.balanceOf(address(this));
        uint256 heldOut = output.balanceOf(address(this));
        uint256 nativeBefore = address(this).balance;
        if (input.allowance(address(this), market) != 0) revert UnsupportedToken();
        checked(a, abi.encodeCall(input.transferFrom, (msg.sender, address(this), amount)));
        if (input.balanceOf(address(this)) != heldIn + amount) revert PartialFill();
        bool approve = market == ELFOMO || a != WRAPPED;
        if (approve) checked(a, abi.encodeCall(input.approve, (market, amount)));
        uint256 promised;
        if (market == ELFOMO) {
            if (getAmountOut(a, b, amount) < minimum) revert InsufficientOutput();
            IElfomoRouter(ELFOMO).swap(a, b, int256(amount), minimum, msg.sender, 0);
        } else {
            if (quoteLunar(a, b, amount) < minimum) revert InsufficientOutput();
            promised = lunarSwap(a, amount, minimum, deadline, nativeBefore);
        }
        if (approve) checked(a, abi.encodeCall(input.approve, (market, 0)));
        if (input.allowance(address(this), market) != 0) revert UnsupportedToken();
        if (input.balanceOf(address(this)) != heldIn || output.balanceOf(address(this)) != heldOut ||
            address(this).balance != nativeBefore || beforeIn - input.balanceOf(msg.sender) != amount) revert PartialFill();
        received = output.balanceOf(msg.sender) - beforeOut;
        if (received < minimum || (market == LUNAR && received != promised)) revert InsufficientOutput();
        trading = false;
    }

    /// LunarBase: обёртка → нативная монета → пул (вход X), либо пул платит нативной монетой модулю → обёртка → кошелёк.
    function lunarSwap(address a, uint256 amount, uint256 minimum, uint256 deadline,
                       uint256 nativeBefore) private returns (uint256 out) {
        IBaseWrappedEther wrapped = IBaseWrappedEther(WRAPPED);
        ILunarPool pool = ILunarPool(LUNAR);
        if (a == WRAPPED) {
            wrapped.withdraw(amount);
            return pool.swapExactInNative{value: amount}(COUNTER, msg.sender, minimum, deadline);
        }
        out = pool.swapExactIn(ILunarPool.Order(COUNTER, address(0), address(this), amount, minimum, deadline));
        uint256 paid = address(this).balance - nativeBefore;
        if (paid != out || paid < minimum) revert InsufficientOutput();
        wrapped.deposit{value: paid}();
        checked(WRAPPED, abi.encodeCall(wrapped.transfer, (msg.sender, paid)));
    }

    function checked(address token, bytes memory data) private {
        (bool ok, bytes memory result) = token.call(data);
        if (!ok || (result.length != 0 && !abi.decode(result, (bool)))) revert UnsupportedToken();
    }
}
