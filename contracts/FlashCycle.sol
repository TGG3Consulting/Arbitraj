// SPDX-License-Identifier: MIT
// Файл: contracts/FlashCycle.sol
// Что делает: контракт-заёмщик цикла DEX↔DEX на флеш-займе (проект DEX↔DEX, раздел 4.5; судья С8, К1, К2, К10, К11,
//   Н4; Т1 — прибыль в монете базы кошельку, обмен выручки — снаружи, отдельной сделкой бота). Одна транзакция:
//   займ базы у кредитора → в колбэке — цикл через СВОЙ исполнитель ArbExecutor (владелец исполнителя — этот контракт;
//   вход — заёмные деньги, выход — сюда) → возврат займа с комиссией кредитору → остатки ВСЕХ токенов шагов и весь натив
//   — кошельку → прирост базы у кошелька ≥ minProfit, иначе откат всего (И1, И2, И7).
// Кто вызывает: только кошелёк бота (владелец) — flash; кредиторы — свой колбэк; исполнитель — receive (натив при
//   выметании _sweepBnb). Бот: src/venues/bsc_dex/exec/flash/* (этап 6).
// От чего зависит: contracts/IFlashLenders.sol; код исполнителя v5/v6 (contracts/out/ArbExecutor.bin,
//   contracts/out/v6/ArbExecutor.bin + адрес обёртки) — передаётся в конструктор и создаётся здесь CREATE без изменений.
// Настройки: адрес — запись кошелька (этап 6); кредиторы — dex_dex.lenders (бот); в контракте нет ни одного адреса.
//
// Безопасность: owner (слот 0) и executor (слот 1) задаются один раз в конструкторе, сеттеров нет, immutable нет — код
// в сети одинаков у всех развёртываний и сверяется побайтно (build-flash.mjs проверяет пустые immutableReferences и
// раскладку). Нет delegatecall, selfdestruct, произвольных вызовов: исполнителю уходит только execute(...) с базой
// займа на входе и выходе (разбирается здесь же). Колбэк принимается только от кредитора, записанного flash в transient
// (флаг «займ начал я»), только с хешем данных этого займа и один раз (флаг гасится первой строкой); у Aave ещё
// initiator == этот контракт. receive() открыт всегда (исполнитель откатывается, если натив не принят) — натив уходит
// кошельку в конце той же транзакции flash; вне flash натива здесь не бывает, кроме присланного в обход (selfdestruct) —
// он уходит кошельку следующим flash.
pragma solidity 0.8.37;

import "./IFlashLenders.sol";

contract FlashCycle {
    // Вид кредитора (Loan.kind) — тот же порядок, что виды настройки dex_dex.lenders (раздел 4.4 проекта).
    uint8 internal constant AAVE_V3 = 0;
    uint8 internal constant BALANCER_V2 = 1;
    uint8 internal constant BALANCER_V3 = 2;
    uint8 internal constant UNISWAP_V4 = 3;
    uint8 internal constant MORPHO_BLUE = 4;
    uint8 internal constant PANCAKE_INFINITY = 5;

    // Займ: вид и адрес кредитора, токен базы и сумма, предел комиссии (И5), срок (время блока).
    struct Loan {
        uint8 kind;
        address lender;
        address token;
        uint256 amount;
        uint256 maxFee;
        uint256 deadline;
    }

    // Кошелёк бота — слот 0 (раскладку проверяет build-flash.mjs; бот сверяет eth_getStorageAt).
    address public owner;
    // Свой исполнитель — слот 1 = address(this).create(1) (EIP-161: первый CREATE контракта — nonce 1).
    address public executor;

    bool transient locked;
    // Флаг «займ начал я»: кредитор и хеш данных текущего займа (ставит flash, гасит колбэк).
    address transient pendingLender;
    bytes32 transient pendingHash;
    // Баланс базы на заёмщике до займа (пыль) и комиссия займа — для проверок колбэка и события.
    uint256 transient baseBefore;
    uint256 transient loanFee;

    event CycleDone(address indexed lender, address indexed token, uint256 amount, uint256 fee, uint256 profit);

    // Принимает: код создания исполнителя (артефакт v5 или v6 + abi.encode(обёртка натива)) — создаётся как есть.
    // Ошибки: «executor» — создание откатилось или кода нет.
    constructor(bytes memory executorCreation) {
        owner = msg.sender;
        address e;
        assembly ("memory-safe") { e := create(0, add(executorCreation, 32), mload(executorCreation)) }
        require(e != address(0) && e.code.length > 0, "executor");
        executor = e;
    }

    // Натив: от исполнителя (_sweepBnb) и любой посторонний — всегда принимается, уходит кошельку в конце flash (К2).
    receive() external payable {}

    // Цикл на займе. Принимает: займ l, execCall — вызов execute(...) исполнителя (вход и выход — l.token, вход = l.amount),
    // minProfit — минимум прироста l.token у кошелька, tipTo / tipWei — чаевые канала через executeWithTip исполнителя v6
    // (tipWei = 0 — без чаевых; msg.value == tipWei). Возвращает: прибыль (прирост базы у кошелька).
    // Ошибки: «owner», «lock», «deadline», «value», «call», «callback» (кредитор не позвал колбэк), «profit», ошибки
    // колбэка, исполнителя и кредитора — откат всего.
    function flash(Loan calldata l, bytes calldata execCall, uint256 minProfit, address tipTo, uint256 tipWei)
        external payable returns (uint256 profit)
    {
        require(msg.sender == owner, "owner");
        require(!locked, "lock");
        locked = true;
        require(block.timestamp <= l.deadline, "deadline");
        require(msg.value == tipWei, "value");
        ExecStep[] memory steps = _route(l, execCall);
        address base = l.token;
        uint256 ownerBefore = IERC20(base).balanceOf(msg.sender);
        bytes memory data = abi.encode(l, execCall, tipTo, tipWei);
        pendingLender = l.lender;
        pendingHash = keccak256(data);
        baseBefore = IERC20(base).balanceOf(address(this));
        _borrow(l, data);
        require(pendingLender == address(0), "callback");
        // К1, Н4: все токены шагов — из самого execCall (как _sweepAll исполнителя), затем весь натив (К2).
        _sweep(base);
        for (uint256 i = 0; i < steps.length; ++i) {
            _sweep(steps[i].tokenIn);
            _sweep(steps[i].tokenOut);
        }
        uint256 nat = address(this).balance;
        if (nat > 0) {
            (bool ok,) = owner.call{value: nat}("");
            require(ok, "native");
        }
        profit = IERC20(base).balanceOf(msg.sender) - ownerBefore;
        require(profit >= minProfit, "profit");
        emit CycleDone(l.lender, base, l.amount, loanFee, profit);
        locked = false;
    }

    // Aave V3: Pool перевёл amount, зовёт колбэк, затем забирает amount + premium (разрешение — здесь).
    function executeOperation(address asset, uint256 amount, uint256 premium, address initiator, bytes calldata params)
        external returns (bool)
    {
        Loan memory l = _enter(params, AAVE_V3);
        require(initiator == address(this) && asset == l.token && amount == l.amount, "loan");
        _received(l);
        _run(l, premium, params);
        _approve(l.token, msg.sender, amount + premium);
        return true;
    }

    // Balancer V2: Vault перевёл суммы, зовёт колбэк, после — баланс Vault ≥ прежний + комиссия (возврат переводом).
    function receiveFlashLoan(address[] calldata tokens, uint256[] calldata amounts, uint256[] calldata fees,
        bytes calldata userData) external
    {
        Loan memory l = _enter(userData, BALANCER_V2);
        require(tokens.length == 1 && amounts.length == 1 && fees.length == 1 && tokens[0] == l.token
            && amounts[0] == l.amount, "loan");
        _received(l);
        _run(l, fees[0], userData);
        _transfer(l.token, msg.sender, l.amount + fees[0]);
    }

    // Balancer V3 (К11): flash зовёт Vault.unlock(abi.encodeCall(balancerV3Flash, (inner))), Vault зовёт это у
    // заёмщика; sendTo — долг, возврат — перевод + settle (дельты сведены, иначе Vault откатывает unlock).
    function balancerV3Flash(bytes calldata inner) external returns (bytes memory) {
        Loan memory l = _enter(inner, BALANCER_V3);
        IBalancerV3Vault(msg.sender).sendTo(l.token, address(this), l.amount);
        _received(l);
        _run(l, 0, inner);
        _transfer(l.token, msg.sender, l.amount);
        IBalancerV3Vault(msg.sender).settle(l.token, l.amount);
        return "";
    }

    // Uniswap V4: PoolManager.unlock → unlockCallback; take — долг; sync → перевод → settle (NonzeroDeltaCount == 0).
    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        _singleton(data, UNISWAP_V4);
        return "";
    }

    // PancakeSwap Infinity: Vault.lock → lockAcquired; те же take / sync / settle (getUnsettledDeltasCount == 0).
    function lockAcquired(bytes calldata data) external returns (bytes memory) {
        _singleton(data, PANCAKE_INFINITY);
        return "";
    }

    // Morpho Blue: Morpho перевёл assets, зовёт колбэк, затем забирает assets transferFrom (разрешение — здесь).
    function onMorphoFlashLoan(uint256 assets, bytes calldata data) external {
        Loan memory l = _enter(data, MORPHO_BLUE);
        require(assets == l.amount, "loan");
        _received(l);
        _run(l, 0, data);
        _approve(l.token, msg.sender, assets);
    }

    // Колбэк Uniswap V4 / Infinity (одинаковые take / sync / settle). Ошибки: как у _enter, _received, _run.
    function _singleton(bytes calldata data, uint8 kind) internal {
        Loan memory l = _enter(data, kind);
        ISingletonLender(msg.sender).take(l.token, address(this), l.amount);
        _received(l);
        _run(l, 0, data);
        ISingletonLender(msg.sender).sync(l.token);
        _transfer(l.token, msg.sender, l.amount);
        ISingletonLender(msg.sender).settle();
    }

    // Вход в колбэк (И3): только ожидаемый кредитор, только данные этого займа, один раз, только колбэк вида займа.
    // Принимает: данные, вид кредитора этого колбэка. Возвращает: займ из данных. Ошибки: «callback».
    function _enter(bytes calldata data, uint8 kind) internal returns (Loan memory l) {
        require(msg.sender == pendingLender && pendingLender != address(0) && keccak256(data) == pendingHash, "callback");
        pendingLender = address(0);
        pendingHash = bytes32(0);
        l = abi.decode(data, (Loan));
        require(l.kind == kind, "callback");
    }

    // Получено ровно l.amount (налог перевода базы — откат, как AntfarmOutputWallet.sol). Ошибки: «received».
    function _received(Loan memory l) internal view {
        require(IERC20(l.token).balanceOf(address(this)) == baseBefore + l.amount, "received");
    }

    // Цикл через исполнитель (И5: fee ≤ maxFee) и проверка, что на возврат хватает. Принимает: займ, комиссию кредитора
    // (с контракта кредитора — premium Aave, feeAmounts Balancer V2; у прочих 0), данные займа. Ошибки: «fee», «repay»,
    // откат исполнителя (его причина пробрасывается).
    function _run(Loan memory l, uint256 fee, bytes calldata data) internal {
        require(fee <= l.maxFee, "fee");
        loanFee = fee;
        (, bytes memory execCall, address tipTo, uint256 tipWei) = abi.decode(data, (Loan, bytes, address, uint256));
        address ex = executor;
        _approve(l.token, ex, l.amount);
        bytes memory c = tipWei == 0 ? execCall
            : abi.encodeWithSelector(IArbExecutor.executeWithTip.selector, execCall, tipTo, tipWei);
        (bool ok, bytes memory ret) = ex.call{value: tipWei}(c);
        if (!ok) assembly ("memory-safe") { revert(add(ret, 32), mload(ret)) }
        _approve(l.token, ex, 0);
        require(IERC20(l.token).balanceOf(address(this)) >= l.amount + fee, "repay");
    }

    // Разбор execCall: только execute(...) исполнителя, вход и выход — l.token, вход = l.amount. Возвращает: шаги.
    // Ошибки: «call».
    function _route(Loan calldata l, bytes calldata execCall) internal pure returns (ExecStep[] memory steps) {
        require(execCall.length >= 4 && bytes4(execCall[:4]) == IArbExecutor.execute.selector, "call");
        address tin;
        uint256 amountIn;
        address tout;
        (tin, amountIn, tout,,, steps) =
            abi.decode(execCall[4:], (address, uint256, address, uint256, uint256, ExecStep[]));
        require(l.amount > 0 && tin == l.token && tout == l.token && amountIn == l.amount, "call");
    }

    // Займ у кредитора по виду. Ошибки: «kind», откаты кредитора.
    function _borrow(Loan calldata l, bytes memory data) internal {
        uint8 k = l.kind;
        if (k == AAVE_V3) {
            IAaveV3Pool(l.lender).flashLoanSimple(address(this), l.token, l.amount, data, 0);
        } else if (k == BALANCER_V2) {
            address[] memory t = new address[](1);
            uint256[] memory a = new uint256[](1);
            t[0] = l.token;
            a[0] = l.amount;
            IBalancerV2Vault(l.lender).flashLoan(address(this), t, a, data);
        } else if (k == BALANCER_V3) {
            IBalancerV3Vault(l.lender).unlock(abi.encodeWithSelector(this.balancerV3Flash.selector, data));
        } else if (k == UNISWAP_V4) {
            ISingletonLender(l.lender).unlock(data);
        } else if (k == MORPHO_BLUE) {
            IMorphoBlue(l.lender).flashLoan(l.token, l.amount, data);
        } else if (k == PANCAKE_INFINITY) {
            ISingletonLender(l.lender).lock(data);
        } else {
            revert("kind");
        }
    }

    // Весь баланс токена с заёмщика — кошельку.
    function _sweep(address token) internal {
        uint256 b = IERC20(token).balanceOf(address(this));
        if (b > 0) _transfer(token, owner, b);
    }

    function _transfer(address token, address to, uint256 v) internal {
        _call(token, abi.encodeCall(IERC20.transfer, (to, v)));
    }

    function _approve(address token, address spender, uint256 v) internal {
        _call(token, abi.encodeCall(IERC20.approve, (spender, v)));
    }

    // Вызов токена без обязательного bool (USDT Ethereum), как ArbExecutor._call. Ошибки: «token».
    function _call(address token, bytes memory data) internal {
        require(token.code.length > 0, "token");
        (bool ok, bytes memory ret) = token.call(data);
        require(ok && (ret.length == 0 || abi.decode(ret, (bool))), "token");
    }
}
