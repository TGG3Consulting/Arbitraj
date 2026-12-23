"""Файл: tools/arbitrum_record/verify46_rpc.py
Что делает: решение 585 (проверка 46 строк «требует проверки узлом») — чтение публичного узла Arbitrum на одном
  закреплённом блоке: темп не чаще --rps запросов в секунду, повтор при сбое и 429, пакет чтений Multicall3.aggregate3
  (адрес — config/first_run.toml, dex.multicall3), eth_getCode и eth_getLogs с делением диапазона.
  Состояние — по хешу блока (requireCanonical). Только чтение; ключей и транзакций нет.
Кто вызывает: verify46.py, verify46_facts.py. От чего зависит: stdhttp.py, camelot_v2.py (keccak256).
Ошибки: RuntimeError — ответ-ошибка узла после повторов.
"""

import time

import stdhttp as requests
from camelot_v2 import keccak256


def sel(sig):
    """Селектор функции (0x + 8 знаков)."""
    return "0x" + keccak256(sig.encode()).hex()[:8]


def topic(sig):
    """Подпись события (topic0)."""
    return "0x" + keccak256(sig.encode()).hex()


def word(v):
    """Слово ABI (64 знака) из числа, bool или адреса."""
    return (v[2:].lower() if isinstance(v, str) else format(int(v), "x")).rjust(64, "0")


def addr(ret, i=0):
    """Адрес из i-го слова ответа; None — ответа нет или слово не адрес."""
    w = (ret or "0x")[2 + 64 * i:66 + 64 * i]
    return "0x" + w[24:] if len(w) == 64 and int(w[:24], 16) == 0 else None


def num(ret, i=0):
    """Число из i-го слова ответа; None — слова нет."""
    w = (ret or "0x")[2 + 64 * i:66 + 64 * i]
    return int(w, 16) if len(w) == 64 else None


class Rpc:
    """Узел с темпом. pin — закрепить блок для всех чтений состояния."""

    def __init__(self, url, rps, multicall=None):
        self.url, self.gap, self.multicall = url, 1.0 / rps, multicall
        self.next_at, self.count, self.block, self.hash = 0.0, 0, None, None

    def raw(self, method, params):
        """Один запрос. Возвращает тело ответа (result или error)."""
        last = None
        for attempt in range(6):
            wait = self.next_at - time.monotonic()
            if wait > 0:
                time.sleep(wait)
            self.next_at = time.monotonic() + self.gap
            self.count += 1
            try:
                r = requests.post(self.url, json={"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, timeout=90)
                body = r.json()
                if r.status_code == 200 and ("result" in body or self.final(body["error"])):
                    return body
                last = body
            except (requests.StaleState, OSError, ValueError) as e:
                last = {"error": {"message": repr(e)[:200]}}
            time.sleep(1 + 2 * attempt)
        return last

    @staticmethod
    def final(err):
        """Ошибка самого запроса (не сбой узла) — повтор не нужен."""
        text = str(err.get("message", "")).lower()
        return any(m in text for m in ("revert", "blocks (", "more than", "limit exceeded", "too many results", "out of gas"))

    def ok(self, method, params):
        body = self.raw(method, params)
        if "result" not in body:
            raise RuntimeError(f"{method}: {body.get('error')}")
        return body["result"]

    def pin(self, back):
        """Закрепляет блок «последний − back»."""
        n = int(self.ok("eth_blockNumber", []), 16) - back
        b = self.ok("eth_getBlockByNumber", [hex(n), False])
        self.block, self.hash, self.time = n, b["hash"], int(b["timestamp"], 16)

    def at(self):
        return {"blockHash": self.hash, "requireCanonical": True}

    def bytes(self, a):
        """Код адреса на блоке."""
        return bytes.fromhex(self.ok("eth_getCode", [a, self.at()])[2:])

    def code(self, a):
        """{bytes, keccak256} кода адреса на блоке."""
        c = self.bytes(a)
        return {"bytes": len(c), "keccak256": "0x" + keccak256(c).hex()}

    def many(self, calls, size=150):
        """Пакет чтений [(адрес, данные)] → [ответ hex или None при откате] (aggregate3, allowFailure)."""
        out = []
        for i in range(0, len(calls), size):
            part = calls[i:i + size]
            heads, body, off = [], "", 32 * len(part)
            for to, data in part:
                d = data[2:]
                item = word(to) + word(1) + word(96) + word(len(d) // 2) + d.ljust(-(-len(d) // 64) * 64, "0")
                heads.append(word(off))
                body, off = body + item, off + len(item) // 2
            data = sel("aggregate3((address,bool,bytes)[])") + word(32) + word(len(part)) + "".join(heads) + body
            res = self.ok("eth_call", [{"to": self.multicall, "data": data}, self.at()])[2:]
            base = 128
            for k in range(len(part)):
                p = base + int(res[base + 64 * k:base + 64 * k + 64], 16) * 2
                n = int(res[p + 128:p + 192], 16)
                good = int(res[p:p + 64], 16) == 1 and n > 0
                out.append("0x" + res[p + 192:p + 192 + 2 * n] if good else None)
        return out

    def logs(self, frm, to, address, topics):
        """События диапазона [frm, to]; узел отказал по размеру — диапазон делится пополам."""
        body = self.raw("eth_getLogs", [{"fromBlock": hex(frm), "toBlock": hex(to), "address": address, "topics": topics}])
        if "result" in body:
            return body["result"]
        if to - frm < 1000:
            raise RuntimeError(f"eth_getLogs: {body.get('error')}")
        mid = (frm + to) // 2
        return self.logs(frm, mid, address, topics) + self.logs(mid + 1, to, address, topics)
