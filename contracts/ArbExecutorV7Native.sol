// SPDX-License-Identifier: MIT
// Решение 584 (Б, исполнитель v7): модуль нативной валюты шагов UNI_V4 (пул Uniswap V4) и — дополнение И (В1 = А
// владельца) — INF_CL / INF_BIN (PancakeSwap Infinity CL / Bin), у которых currency0 = адрес 0 (ETH в Ethereum / Base, BNB
// в BSC). Вызывается ТОЛЬКО delegatecall из фронта ArbExecutorV7 (fallback: селектор unlockCallback / lockAcquired,
// данные ≥ 324 байт, слово currency0 ключа = 0) — значит, хранилище и transient — фронта, а значит, движка
// v6 (движок тоже работает в контексте фронта). Поэтому:
// - хранилище: owner (слот 0), wnative (слот 1) — те же слоты, что у фронта и движка (build-v7.mjs сверяет раскладку);
// - transient: ровно те же шесть переменных, в том же порядке и тех же типов, что у движка (ArbExecutorV6Engine.sol) —
//   build-v7.mjs сверяет раскладку transient (метка, слот, смещение, тип); `locked` и `bnbFrom` движок и модуль делят.
// Шаг: движок v6 (_singleton) ставит expPool = менеджер шага (Uniswap V4 — PoolManager, Infinity — Vault) и expHash =
// keccak(данных) и зовёт unlock / lock; менеджер зовёт фронт → модуль. Модуль пускает обмен только от expPool и только с этими данными, один раз (оба стираются до обмена —
// повторный вход из крючка откатится «pool»). Токены шага у бота — ERC-20 (обёртка dex.native_wrapped на месте currency0,
// pools/v4_native.rs), в ключе — адрес 0: модуль переводит обёртку в 0 (только для валюты ключа currency0).
// Расчёт (как DeltaResolver периферии v4 — Uniswap/v4-periphery src/base/DeltaResolver.sol _settle / _take):
// - долг в нативной: bnbFrom = обёртка → withdraw(долг) (BNB / ETH приходит во фронт → fallback → receive движка, 2300
//   газа WETH9 — evmtest v4native) → bnbFrom = 0 → sync(0) → settle{value: долг} (v4-core PoolManager.sol L279-L288,
//   L349-L365: sync(0) сбрасывает валюту, settle засчитывает msg.value);
// - кредит в нативной: bnbFrom = менеджер → take(0, фронт, кредит) (PoolManager.sol L291-L296: ETH call'ом) →
//   bnbFrom = 0 → deposit(пришло) → перевод обёртки `to`, если `to` — не сам исполнитель;
// - сторона ERC-20 — как движок: sync → перевод ровно долга → settle; take кредита прямо `to`.
// Infinity: Vault (infinity-core src/Vault.sol L74-L86 lock → lockAcquired; L158-L165 sync(native) — резерв 0; L238-L254
// settle с нативной = msg.value; L143-L148 take — перевод нативной; currencyDelta(settler, валюта)), обмен — у
// key.poolManager (CLPoolManager.swap / BinPoolManager.swap, как _swapInf движка); те же расчёт и проверки.
// Проверки — как у движка (_singletonCb): долг 0 < долг ≤ сумма шага («owed»), кредит > 0 («out»); иначе менеджер откатит
// всё (CurrencyNotSettled). Денег не хранит: остатки ETH / обёртки после шага забирает движок (_sweepBnb, _sweep).
// Кто вызывает: только фронт ArbExecutorV7 (delegatecall). Прямой вызов — откат «pool» (expPool модуля = 0).
// От чего зависит: IPools.sol (IV4PoolManager, IInfVault, IInfClPoolManager, IInfBinPoolManager, ISingletonSettle, IWBNB,
// IERC20).
pragma solidity 0.8.37;

import "./IPools.sol";

contract ArbExecutorV7Native {
    // Слоты фронта (раскладка ArbExecutorV7: owner 0, wnative 1, engine 2, native4 3) — модуль объявляет только первые два.
    address public owner;
    address public wnative;

    // Transient движка v6 (ArbExecutorV6Engine.sol) — то же объявление, тот же порядок (build-v7.mjs сверяет).
    address transient expPool;
    address transient expToken;
    uint256 transient expMax;
    bool transient locked;
    address transient bnbFrom;
    bytes32 transient expHash;

    // Виды шагов (kind.rs бота, движок v6): UNI_V4 = 19, INF_CL = 20, INF_BIN = 21.
    uint8 internal constant UNI_V4 = 19;
    uint8 internal constant INF_CL = 20;
    uint8 internal constant INF_BIN = 21;
    // Пределы цены обмена — те же, что у движка (TickMath MIN_SQRT_PRICE + 1 / MAX_SQRT_PRICE − 1).
    uint160 internal constant MIN_PRICE = 4295128739 + 1;
    uint160 internal constant MAX_PRICE = 1461446703485210103287273052203988822378723970342 - 1;

    // Обратный вызов PoolManager Uniswap V4 (v4-core IUnlockCallback.sol L9) для шага с нативной currency0. Ответ пуст.
    // Ошибки: «pool» (не менеджер шага / не те данные / повтор), «kind», «native», «key», «owed», «out».
    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        (address m, uint8 k, address tIn, address tOut, uint256 amount, address to, bytes memory kd) = _open(data);
        require(k == UNI_V4, "kind");
        V4PoolKey memory key = abi.decode(kd, (V4PoolKey));
        (address cIn, address cOut, bool zf) = _currencies(key.currency0, key.currency1, tIn, tOut);
        IV4PoolManager(m).swap(key, V4SwapParams(zf, -int256(amount), zf ? MIN_PRICE : MAX_PRICE), "");
        _finish(m, true, cIn, cOut, amount, to);
        return "";
    }

    // Дополнение И: обратный вызов Vault PancakeSwap Infinity (infinity-core ILockCallback.sol L9) для шага INF_CL /
    // INF_BIN с нативной currency0. Обмен — у менеджера пула из ключа (как _swapInf движка). Ответ пуст. Ошибки — как
    // unlockCallback.
    function lockAcquired(bytes calldata data) external returns (bytes memory) {
        (address v, uint8 k, address tIn, address tOut, uint256 amount, address to, bytes memory kd) = _open(data);
        require(k == INF_CL || k == INF_BIN, "kind");
        InfPoolKey memory key = abi.decode(kd, (InfPoolKey));
        (address cIn, address cOut, bool zf) = _currencies(key.currency0, key.currency1, tIn, tOut);
        if (k == INF_CL) {
            IInfClPoolManager(key.poolManager).swap(key, InfClSwapParams(zf, -int256(amount), zf ? MIN_PRICE : MAX_PRICE), "");
        } else {
            IInfBinPoolManager(key.poolManager).swap(key, zf, -int128(int256(amount)), "");
        }
        _finish(v, false, cIn, cOut, amount, to);
        return "";
    }

    // Вход в обратный вызов: только менеджер шага (expPool) и только данные шага (expHash), один раз — оба стираются до
    // обмена (повторный вход крючка — «pool»). Возвращает: менеджер и разобранные данные шага движка.
    function _open(bytes calldata data)
        internal
        returns (address m, uint8 k, address tIn, address tOut, uint256 amount, address to, bytes memory kd)
    {
        m = expPool;
        require(m != address(0) && msg.sender == m && keccak256(data) == expHash, "pool");
        expPool = address(0);
        expHash = bytes32(0);
        (k, tIn, tOut, amount, to, kd) = abi.decode(data, (uint8, address, address, uint256, address, bytes));
    }

    // Дельты исполнителя после обмена: долг входа 0 < долг ≤ сумма шага («owed»), кредит выхода > 0 («out»); погасить
    // долг и забрать кредит.
    function _finish(address m, bool uni, address cIn, address cOut, uint256 amount, address to) internal {
        int256 debt = _delta(m, cIn, uni);
        int256 credit = _delta(m, cOut, uni);
        require(debt < 0 && uint256(-debt) <= amount, "owed");
        require(credit > 0, "out");
        _settle(m, cIn, uint256(-debt));
        _take(m, cOut, to, uint256(credit));
    }

    // Валюты ключа для токенов шага: ключ обязан быть нативным (currency0 = 0, «native»), обёртка wnative шага — это
    // currency0; токены шага — ровно валюты ключа в любом порядке («key»). Возвращает: валюта входа, выхода, zeroForOne.
    function _currencies(address c0, address c1, address tIn, address tOut)
        internal
        view
        returns (address cIn, address cOut, bool zf)
    {
        require(c0 == address(0) && c1 != address(0), "native");
        address w = wnative;
        require(c1 != w, "key");
        cIn = tIn == w ? address(0) : tIn;
        cOut = tOut == w ? address(0) : tOut;
        require((cIn == address(0) && cOut == c1) || (cIn == c1 && cOut == address(0)), "key");
        zf = cIn == address(0);
    }

    // Погасить долг входа ровно суммой долга. Нативная: обёртка → withdraw (приём только от обёртки) → settle{value}.
    function _settle(address m, address c, uint256 debt) internal {
        if (c == address(0)) {
            address w = wnative;
            bnbFrom = w;
            IWBNB(w).withdraw(debt);
            bnbFrom = address(0);
            ISingletonSettle(m).sync(address(0));
            ISingletonSettle(m).settle{value: debt}();
        } else {
            ISingletonSettle(m).sync(c);
            _transfer(c, m, debt);
            ISingletonSettle(m).settle();
        }
    }

    // Забрать кредит выхода. Нативная: take исполнителю (приём только от менеджера) → обернуть ровно пришедшее → `to`.
    function _take(address m, address c, address to, uint256 credit) internal {
        if (c != address(0)) {
            ISingletonSettle(m).take(c, to, credit);
            return;
        }
        uint256 had = address(this).balance;
        bnbFrom = m;
        ISingletonSettle(m).take(address(0), address(this), credit);
        bnbFrom = address(0);
        uint256 got = address(this).balance - had;
        address w = wnative;
        IWBNB(w).deposit{value: got}();
        if (to != address(this)) _transfer(w, to, got);
    }

    // Дельта исполнителя у менеджера по валюте (как _delta движка): Uniswap V4 — exttload(keccak256(исполнитель,
    // валюта)) (v4-core TransientStateLibrary.sol L35-L43), Infinity — Vault.currencyDelta(исполнитель, валюта).
    function _delta(address m, address currency, bool uni) internal view returns (int256) {
        if (!uni) return IInfVault(m).currencyDelta(address(this), currency);
        return int256(uint256(IV4PoolManager(m).exttload(keccak256(abi.encode(address(this), currency)))));
    }

    // Перевод ERC-20: контракт есть, вызов прошёл, ответ пуст или true (как _call движка).
    function _transfer(address token, address to, uint256 amount) internal {
        require(token.code.length > 0, "token code");
        (bool ok, bytes memory ret) = token.call(abi.encodeCall(IERC20.transfer, (to, amount)));
        require(ok && (ret.length == 0 || abi.decode(ret, (bool))), "token call");
    }
}
