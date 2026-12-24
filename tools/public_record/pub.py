"""Файл: tools/public_record/pub.py
Что делает: общее для записей с ПУБЛИЧНЫХ узлов и публичных REST бирж (ветка rec/623-public): чтение JSON-RPC закрытым списком
  методов с пределом частоты (rps), отказ узла — исключение, а не «пусто»; откат EVM — ответ {"error": …}; закреплённый блок
  (номер + хеш, выбор состояния по blockHash); запись файлов набора с README.md (источник, блок, время, sha256).
Кто вызывает: скрипты tools/public_record/*.py. От чего зависит: стандартная библиотека Python 3.9+. Ключей и транзакций нет.
Ошибки: Refused — отказ узла или HTTP после повторов; файловые — как есть.
"""

import datetime
import gzip
import hashlib
import json
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
METHODS = {"eth_chainId", "eth_blockNumber", "eth_getBlockByNumber", "eth_getBlockByHash", "eth_getCode", "eth_getBalance",
           "eth_call", "eth_getLogs", "eth_getTransactionReceipt", "eth_getTransactionByHash", "eth_getStorageAt",
           "eth_simulateV1", "eth_getTransactionCount", "web3_clientVersion"}
NODES = {56: "https://bsc-rpc.publicnode.com", 8453: "https://base-rpc.publicnode.com",
         1: "https://ethereum-rpc.publicnode.com", 42161: "https://arb1.arbitrum.io/rpc"}
AGENT = {"User-Agent": "curl/8", "Accept": "application/json"}


class Refused(Exception):
    """Узел или площадка не ответили на вопрос: отказ, лимит, нет состояния. Не данные."""


class Pace:
    """Предел частоты: не чаще rps запросов в секунду. Ошибок нет."""

    def __init__(self, rps):
        self.gap, self.next = 1.0 / rps, 0.0

    def wait(self):
        time.sleep(max(0.0, self.next - time.time()))
        self.next = time.time() + self.gap


def fetch(url, pace, body=None, tries=5, timeout=60):
    """GET (body = None) или POST JSON; 429 / 5xx / сеть — повтор с паузой. Возвращает: байты ответа. Ошибки: Refused."""
    head = dict(AGENT, **({"Content-Type": "application/json"} if body is not None else {}))
    for k in range(tries):
        pace.wait()
        try:
            with urllib.request.urlopen(urllib.request.Request(url, body, head), timeout=timeout) as r:
                return r.read()
        except urllib.error.HTTPError as e:
            text = f"HTTP {e.code}: {e.read()[:200]!r}"
            if e.code != 429 and e.code < 500:
                raise Refused(f"{url}: {text}") from e
        except OSError as e:
            text = f"{type(e).__name__}: {e}"
        time.sleep(3 * (k + 1))
    raise Refused(f"{url}: {text}")


def reverted(err):
    """Откат EVM (а не отказ узла)? По коду 3 или тексту узла. Ошибок нет."""
    return err.get("code") == 3 or "revert" in str(err.get("message", "")).lower()


class Rpc:
    """Узел: rpc() → {"result"} либо {"error"} отката; ok() → result или Refused; pin() — закрепить блок."""

    def __init__(self, chain, rps=3.0, url=None):
        self.url, self.pace, self.n, self.block, self.tag = url or NODES[chain], Pace(rps), 0, None, "latest"
        if int(self.ok("eth_chainId", []), 16) != chain:
            raise Refused(f"{self.url}: другая сеть, нужен chainId {chain}")

    def rpc(self, method, params):
        if method not in METHODS:
            raise ValueError(f"{method} — не чтение из списка")
        self.n += 1
        body = json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}).encode()
        for k in range(5):
            got = json.loads(fetch(self.url, self.pace, body))
            if "result" in got or reverted(got.get("error") or {}):
                return {x: got[x] for x in ("result", "error") if x in got}
            time.sleep(1 + k)  # балансировщик: узел без этого блока или лимит — тот же вопрос ещё раз
        raise Refused(f"{method}: {got.get('error')}")

    def ok(self, method, params):
        got = self.rpc(method, params)
        if "error" in got:
            raise Refused(f"{method}: {got['error']}")
        return got["result"]

    def pin(self, back=3):
        """Закрепить блок head − back: номер, хеш, время; дальше call() читает состояние по его хешу. Ошибки: Refused."""
        n = int(self.ok("eth_blockNumber", []), 16) - back
        b = self.ok("eth_getBlockByNumber", [hex(n), False])
        self.block = {"number": n, "hash": b["hash"], "timestamp": int(b["timestamp"], 16)}
        self.tag = {"blockHash": b["hash"], "requireCanonical": True}
        return self.block

    def call(self, to, data, **more):
        """eth_call на закреплённом блоке → {"result"} | {"error"} (откат)."""
        return self.rpc("eth_call", [{"to": to, "data": data, **more}, self.tag])

    def logs(self, address, topics, back, step=5000, want=1, head=None):
        """Последние логи адреса назад от закреплённого блока, окнами step, до want штук или back блоков.
        Возвращает: (логи, нижний просмотренный блок)."""
        hi, out = head or self.block["number"], []
        low = max(0, hi - back)
        while hi > low and len(out) < want:
            lo = max(low, hi - step + 1)
            out = self.ok("eth_getLogs", [{"address": address, "topics": topics, "fromBlock": hex(lo), "toBlock": hex(hi)}]) + out
            hi = lo - 1
        return out, hi + 1


def word(x):
    """Адрес, число (со знаком) или hex → слово ABI без 0x. Ошибок нет."""
    if isinstance(x, int):
        return f"{x % (1 << 256):064x}"
    return x[2:].lower().rjust(64, "0")


def save(folder, docs, title, facts, gz=(), readme="README.md"):
    """Пишет набор tests/data/<folder>/: docs {имя файла: объект JSON | bytes | str}; имена из gz — сжатыми (.gz). readme —
    title, строки facts, время записи и sha256 файлов. Старые файлы с теми же именами заменяются. Ошибки — файловые."""
    d = ROOT / "tests/data" / folder
    d.mkdir(parents=True, exist_ok=True)
    rows = []
    for name, v in docs.items():
        raw = v if isinstance(v, bytes) else (v if isinstance(v, str) else json.dumps(v, ensure_ascii=False, indent=1) + "\n").encode()
        if name in gz:
            name, raw = name + ".gz", gzip.compress(raw, 9, mtime=0)
        (d / name).write_bytes(raw)
        rows.append(f"| {name} | {hashlib.sha256(raw).hexdigest()} |")
    now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")
    (d / readme).write_text(f"# {title}\n\n" + "".join(f"- {x}\n" for x in facts) + f"- Записано: {now}. Только чтение, без "
                                 "ключей и транзакций.\n\n| Файл | SHA-256 |\n| --- | --- |\n" + "\n".join(rows) + "\n", encoding="utf-8")
    return d


def source(node):
    """Строка README об узле и блоке."""
    b = node.block
    when = datetime.datetime.fromtimestamp(b["timestamp"], datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")
    return f"Узел {node.url} (публичный); блок {b['number']}, хеш {b['hash']}, время {b['timestamp']} ({when})."


def day(node):
    """Дата закреплённого блока, ГГГГ-ММ-ДД (UTC) — для имени папки."""
    return datetime.datetime.fromtimestamp(node.block["timestamp"], datetime.timezone.utc).strftime("%Y-%m-%d")


def today():
    """Сегодня, ГГГГ-ММ-ДД (UTC) — имя папки записи старых блоков."""
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
