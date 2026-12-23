"""Файл: tools/flash_record/flash_check.py
Что делает: решение 579, этап 4 (З-2, З-3 критики записей) — признаки ответа узла на пробу займа (flash_sim.py), те же, что
  в тесте бота (venues/bsc_dex/exec/flash/records_tests.rs derive):
  - done — событие CycleDone заёмщика именно этого займа: кредитор и токен — темы, сумма и комиссия — слова данных;
  - foreign_refused — «чужой займ» Aave откатился нашей проверкой: текст отката «callback» (contracts/FlashCycle.sol
    _enter), а не по другой причине;
  - tipped — чаевые внутри займа ушли: событие ChannelTipPaid исполнителя заёмщика (ArbExecutorV6.sol, ArbExecutorV7.sol).
Кто вызывает: tools/flash_record/flash_sim.py.
От чего зависит: tools/arbitrum_record/curve_crypto_rpc.py (keccak256; путь добавляет вызывающий).
Ошибок нет: не то событие или не тот ответ — False.
"""
from curve_crypto_rpc import keccak256

DONE = "0x" + keccak256(b"CycleDone(address,address,uint256,uint256,uint256)").hex()
TIP = "0x" + keccak256(b"ChannelTipPaid(address,uint256)").hex()


def done(log, borrower, lender, token, amount, fee):
    """Лог — CycleDone заёмщика borrower о займе (lender, token, amount, fee)."""
    topics, data = log.get("topics", []), log.get("data", "0x")[2:]
    if log.get("address", "").lower() != borrower.lower() or len(topics) != 3 or len(data) != 3 * 64:
        return False
    same = [topics[0] == DONE, topics[1][-40:].lower() == lender[2:].lower(), topics[2][-40:].lower() == token[2:].lower()]
    return all(same) and (int(data[:64], 16), int(data[64:128], 16)) == (amount, fee)


def foreign_refused(call):
    """Ответ на чужой займ: откат с текстом «callback»."""
    text = (call.get("error") or {}).get("message", "")
    return call.get("status") == "0x0" and text == "execution reverted: callback"


def tipped(log, executor, to, wei):
    """Лог — ChannelTipPaid исполнителя executor получателю to на wei."""
    topics, data = log.get("topics", []), log.get("data", "0x")[2:]
    return (log.get("address", "").lower() == executor.lower() and len(topics) == 2 and topics[0] == TIP
            and topics[1][-40:].lower() == to[2:].lower() and len(data) == 64 and int(data, 16) == wei)
