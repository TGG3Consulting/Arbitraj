"""Файл: tools/arbitrum_record/newfam_rec.py
Что делает: решение 585 ч. 4 (новые семейства DEX Arbitrum, проект newfam §10) — общее для записей alphix.py,
  books.py, oracle_amm.py, rfq_txs.py: узел ТОЛЬКО на чтение (белый список методов: eth_blockNumber, eth_call,
  eth_getCode, eth_getLogs, eth_getBlockByNumber, eth_getTransactionByHash, eth_getTransactionReceipt,
  eth_getStorageAt, eth_simulateV1 — симуляция без отправки; eth_sendRawTransaction и любые иные методы — отказ до сети) с пределом запросов в секунду (--rps),
  папка записи tests/data/arbitrum_<имя>_<дата>, запись JSON, журнал всех запросов (raw_rpc.json).
  Ключей, подписей, транзакций нет; секреты не читаются.
Кто вызывает: tools/arbitrum_record/{alphix, books, oracle_amm, rfq_txs}.py.
От чего зависит: v4live_rpc.py (Node, sel, topic, w, ad, word, adr), recnode.py (logs_split, fresh), curve_crypto_rpc.py.
Ошибки: метод вне белого списка — RuntimeError до запроса; ошибки узла — как у Node.
"""

import datetime
import json
import os
import time


import recnode
from curve_crypto_rpc import keccak256
from v4live_rpc import Node, ad, adr, mapslot, sel, topic, w, word  # noqa: F401 — реэкспорт для скриптов записи

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
# Только чтение: методы, которые скриптам записи разрешено вызывать.
# Факт 23.12.2026, arb1.arbitrum.io: «query spans … blocks, but only 10000000 are allowed for this request».
LOG_SPAN = 10_000_000
READ_ONLY = {"eth_blockNumber", "eth_call", "eth_getCode", "eth_getLogs", "eth_getBlockByNumber",
             "eth_getTransactionByHash", "eth_getTransactionReceipt", "eth_getStorageAt", "eth_chainId",
             "eth_simulateV1"}  # симуляция поверх блока: транзакция в сеть не уходит


class ReadNode(Node):
    """Node с белым списком методов и пределом запросов в секунду. Принимает: адрес узла, rps (> 0)."""

    def __init__(self, url, rps):
        super().__init__(url)
        self.gap = 1.0 / rps
        self.last = 0.0

    def rpc(self, method, params, timeout=120):
        """Ответ узла как есть. Ошибки: метод не из READ_ONLY — RuntimeError (без запроса); сетевые — как есть."""
        if method not in READ_ONLY:
            raise RuntimeError(f"метод {method} запрещён: запись только читает узел")
        wait = self.last + self.gap - time.time()
        if wait > 0:
            time.sleep(wait)
        self.last = time.time()
        last = None
        for k in range(8):  # публичный узел: 429 «Too Many Requests» — пауза и повтор (только чтение)
            try:
                j = super().rpc(method, params, timeout)
                if not (isinstance(j.get("error"), dict) and j["error"].get("code") == 429):
                    return j
                last = j["error"]
            except Exception as e:  # noqa: BLE001 — HTTP 429 (stdhttp.HTTPError), прочее — как было
                if "HTTP 429" not in str(e):
                    raise
                last = e
            time.sleep(2 ** k)
        raise RuntimeError(f"{method}: узел ограничивает частоту: {str(last)[:200]}")



def out_dir(name):
    """Папка записи tests/data/arbitrum_<name>_<дата> (дата — ARB_RECORD_DATE от record_all.py или сегодня UTC);
    создаётся. Ошибок нет."""
    date = os.environ.get("ARB_RECORD_DATE") or datetime.datetime.now(datetime.timezone.utc).date().isoformat()
    d = os.path.join(ROOT, "tests", "data", f"arbitrum_{name}_{date}")
    os.makedirs(d, exist_ok=True)
    return d


def save(d, name, obj):
    """JSON в файл папки записи (отступ 1, UTF-8). Ошибок нет (кроме ошибок диска)."""
    with open(os.path.join(d, name), "w", encoding="utf-8") as fh:
        json.dump(obj, fh, ensure_ascii=False, indent=1)


def head(node):
    """Номер головы узла. Ошибки: ответ узла с ошибкой — RuntimeError."""
    return int(node.ok("eth_blockNumber", []), 16)


def code(node, a, tag):
    """Код адреса на блоке: {bytes, keccak}. Ошибки: ответ узла с ошибкой — RuntimeError."""
    c = node.ok("eth_getCode", [a, tag])
    raw = bytes.fromhex(c[2:])
    return {"bytes": len(raw), "keccak": "0x" + keccak256(raw).hex()}


def call(node, to, sig, args_hex, tag):
    """eth_call функции по подписи: {"result"} или {"error"} (запись, не исключение). args_hex — слова ABI без 0x."""
    res, err = node.call(to, "0x" + sel(sig) + args_hex, tag)
    return {"result": res} if err is None else {"error": err}


def logs(node, address, topics, lo, hi, min_span=1000, deadline=None):
    """Логи адреса окна [lo, hi] (части ≤ LOG_SPAN блоков; деление при таймауте узла — recnode.logs_split). Ошибки: как у logs_split."""
    def fetch(a, b):
        return node.ok("eth_getLogs", [{"address": address, "topics": topics, "fromBlock": hex(a), "toBlock": hex(b)}])
    out = []
    for a in range(lo, hi + 1, LOG_SPAN):
        out += recnode.logs_split(fetch, a, min(hi, a + LOG_SPAN - 1), min_span, deadline=deadline)
    return out


def wait_next(node, after, poll=0.25, limit=60):
    """Ждёт блок новее after (опрос головы, не чаще rps узла). Возвращает: номер. Ошибки: limit секунд прошло — TimeoutError."""
    end = time.time() + limit
    while time.time() < end:
        h = head(node)
        if h > after:
            return h
        time.sleep(poll)
    raise TimeoutError(f"нового блока после {after} нет {limit} с")


def amounts(decimals, human):
    """Суммы в единицах токена: список человеческих сумм (строки «0.01») × 10^decimals. Ошибок нет."""
    out = []
    for h in human:
        whole, _, frac = h.partition(".")
        frac = (frac + "0" * decimals)[:decimals]
        out.append(int(whole or "0") * 10 ** decimals + int(frac or "0"))
    return [a for a in out if a > 0]


def finish(node, d, meta):
    """Журнал запросов и сводка записи (raw_rpc.json, meta.json). Ошибок нет (кроме ошибок диска)."""
    save(d, "raw_rpc.json", node.log)
    meta = dict(meta, requests=node.n)
    save(d, "meta.json", meta)
    print(f"записано: {os.path.relpath(d, ROOT)} (запросов {node.n})", flush=True)
