"""Файл: tools/native_record/nnode.py
Что делает: решение 584 (З3, ЗИ3, З7, ЗИ7) — чтение узла для записей нативных пулов на ОДНОМ закреплённом блоке:
  - Node (наследник tools/arbitrum_record/v4live_rpc.py: журнал всех запросов и ответов) с пределом частоты запросов (rps)
    и повтором при HTTP 429 / 5xx (тот же запрос на том же блоке);
  - блок — finalized узла; выбор блока во всех чтениях — {"blockHash", "requireCanonical": true} (EIP-1898);
  - публичный узел — балансировщик: ответ «нет блока / нет состояния» — StaleState (stdhttp.py), fresh (recnode.py)
    повторяет ВСЮ фазу на новом блоке, журнал неудачной попытки стирается — склейки из разных блоков нет;
  - только чтение: METHODS — закрытый список, другой метод — исключение; подписей и ключей нет;
  - write — файлы записи и SHA256SUMS (raw_rpc.json.gz — без времени в заголовке gzip).
Кто вызывает: scripts/record_native_ur_cells.py, scripts/record_v7_chain_live.py.
От чего зависит: tools/arbitrum_record/{v4live_rpc, stdhttp, recnode}.py (стандартная библиотека Python 3.9+).
Ошибки: StaleState после трёх блоков — наружу; ответ узла с error у ok() — RuntimeError с текстом узла.
"""

import gzip
import hashlib
import json
import sys
import time
from http.client import HTTPException
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/arbitrum_record"))
import v4live_rpc as base  # noqa: E402
from recnode import fresh  # noqa: E402
from stdhttp import HTTPError, NodeRefused, StaleState  # noqa: E402

METHODS = {"eth_chainId", "eth_getBlockByNumber", "eth_getBlockByHash", "eth_getCode", "eth_getBalance", "eth_call",
           "eth_getStorageAt", "eth_simulateV1", "web3_clientVersion"}
# Тексты узлов (reth, geth, erigon) «этого блока или его состояния здесь нет» — балансировщик попал на другой узел.
STALE = ("header not found", "block not found", "unknown block", "missing trie node", "no state found",
         "not currently canonical", "not canonical", "old data not available", "historical state", "state is not available",
         "state at block", "hash not found", "header for hash not found", "pruned history unavailable", "cannot be served")


class Node(base.Node):
    """Узел с пределом частоты и закрытым списком методов чтения. counts — число запросов по методам."""

    def __init__(self, url, rps=4.0, stale_tries=0):
        """stale_tries — сколько раз повторить тот же запрос на том же блоке, если балансировщик попал на узел без
        состояния (Arbitrum: за адресом узлы с историей и без; блок закреплён хешем — склейки нет)."""
        super().__init__(url)
        self.stale_tries, self.stale_seen = stale_tries, 0
        self.gap, self.next, self.counts = 1.0 / rps, 0.0, {}

    def rpc(self, method, params, timeout=120):
        if method not in METHODS:
            raise ValueError(f"{method} — не чтение из списка")
        attempt = stale = 0
        while True:
            time.sleep(max(0.0, self.next - time.time()))
            self.next = time.time() + self.gap
            self.counts[method] = self.counts.get(method, 0) + 1
            try:
                j = super().rpc(method, params, timeout)
                text = json.dumps(j.get("error") or "").lower()
                if any(m in text for m in STALE):
                    raise StaleState(text[:300])
                return j
            except (StaleState, NodeRefused) as e:
                if isinstance(e, NodeRefused) and not any(m in str(e).lower() for m in STALE):
                    raise
                stale, self.stale_seen = stale + 1, self.stale_seen + 1
                if stale > self.stale_tries:
                    raise
                if self.log and "error" in self.log[-1] and self.log[-1]["params"] == params:
                    self.log.pop()  # ответ узла без состояния — не часть записи
            except (HTTPError, OSError, HTTPException) as e:
                if attempt == 5 or (isinstance(e, HTTPError) and not any(f"HTTP {c}" in str(e) for c in (429, 500, 502, 503, 504))):
                    raise
                time.sleep(3 * (attempt + 1))
                attempt += 1


def pinned(node, chain_id, phase, block=None):
    """Фаза phase(header, tag) на закреплённом блоке: finalized или block (номер — узел с историей, решение 617); нет
    состояния — вся фаза на новом блоке (журнал — с начала). После фазы заголовок того же хеша перечитан. Возвращает (header, результат фазы). Ошибки — см. шапку."""
    if int(node.ok("eth_chainId", []), 16) != chain_id:
        raise ValueError(f"узел другой сети (нужен chainId {chain_id})")
    client = node.ok("web3_clientVersion", [])
    mark = len(node.log)

    def body(header):
        tag = {"blockHash": header["hash"], "requireCanonical": True}
        out = phase(header, tag)
        again = node.ok("eth_getBlockByNumber", [header["number"], False])
        if not again or again["hash"] != header["hash"]:
            raise StaleState("хеш закреплённого блока сменился")
        return header, out

    def head():
        del node.log[mark:]
        return node.ok("eth_getBlockByNumber", [hex(block) if block else "finalized", False])

    header, out = fresh(head, body)
    header["client"] = client
    return header, out


def write(out, docs, readme, log):
    """Пишет записи: docs {имя: JSON}, README.md, raw_rpc.json.gz (журнал узла), SHA256SUMS. Папка — новая. Ошибки —
    файловые как есть."""
    out.mkdir(parents=True, exist_ok=False)
    for name, value in docs.items():
        (out / f"{name}.json").write_text(json.dumps(value, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    (out / "README.md").write_text(readme, encoding="utf-8")
    raw = json.dumps(log, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    (out / "raw_rpc.json.gz").write_bytes(gzip.compress(raw, 9, mtime=0))
    files = sorted(p for p in out.iterdir() if p.name != "SHA256SUMS")
    (out / "SHA256SUMS").write_text(
        "".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in files), encoding="utf-8")
