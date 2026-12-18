"""Файл: tools/flash_record/lender_probe.py
Что делает: суд С-7-2 (review-7, этап 7 DEX ↔ DEX) — записи для «Проверить подключение» кредиторов
  (venues/bsc_dex/venue_lenders.rs), только чтение (eth_call на блоке записи flash_sim.py):
  - probe — вызов-признак вида у видов без чтений книги займа: uniswap_v4 protocolFeeController() (v4-core
    src/interfaces/IProtocolFees.sol:51), morpho_blue feeRecipient() (morpho-blue src/interfaces/IMorpho.sol,
    IMorphoBase), pancake_infinity getUnsettledDeltasCount() (infinity-core src/interfaces/IVault.sol:52); у aave_v3,
    balancer_v2, balancer_v3 признак уже пишется чтениями книги (FLASHLOAN_PREMIUM_TOTAL, getProtocolFeesCollector,
    getReservesOf);
  - negative — один отрицательный ответ на сеть: признак aave_v3 (FLASHLOAN_PREMIUM_TOTAL()) по адресу PoolManager
    Uniswap V4 (строка uniswap_v4 из --lender) — ожидается откат или ответ не по ABI.
Кто вызывает: tools/flash_record/flash_sim.py (main).
От чего зависит: функции call и sel flash_sim.py (передаются аргументами).
Ошибок нет (ответ узла с ошибкой пишется как есть).
"""

PROBES = {"uniswap_v4": "protocolFeeController()", "morpho_blue": "feeRecipient()",
          "pancake_infinity": "getUnsettledDeltasCount()"}


def probe(call, sel, kind, lender, book):
    """Дописать в book ответ на вызов-признак вида kind у адреса lender (только виды PROBES)."""
    if kind in PROBES:
        book[PROBES[kind]] = call(lender, "0x" + sel(PROBES[kind]))


def negative(call, sel, lines):
    """Отрицательный ответ сети: признак aave_v3 по адресу PoolManager V4 из строк --lender."""
    v4 = [ln.split()[1] for ln in lines if ln.split()[0] == "uniswap_v4"]
    if not v4:
        return {"why": "нет строки uniswap_v4 в --lender"}
    return {"lender": f"aave_v3 {v4[0]}", "FLASHLOAN_PREMIUM_TOTAL": call(v4[0], "0x" + sel("FLASHLOAN_PREMIUM_TOTAL()"))}
