#!/usr/bin/env python3
"""Файл: tools/native_record/replay.py
Что делает: повтор записи на ВТОРОМ узле: те же запросы raw_rpc.json(.gz) папки записи на том же закреплённом блоке — все
  eth_simulateV1 и каждый N-й eth_call / eth_getCode (--every) — и сравнение ответов (кроме хешей и корней самого симулированного блока — VIRTUAL). Только чтение.
  Узел может отдавать не все методы (публичные часто без eth_simulateV1 или без eth_call): --methods и --name — два узла, два файла.
  Пишет replay.json (--name) в папку: узел, сколько запросов сверено и совпало по методам, расхождения (номер, метод, оба ответа);
  дописывает SHA256SUMS (если он есть).
Кто вызывает: разработчик: python3 tools/native_record/replay.py ПАПКА --rpc URL [--rps 4] [--every 10] [--methods eth_simulateV1] [--name replay.json] [--pin].
От чего зависит: nnode.py (Node: темп, закрытый список методов, повтор узла без состояния на том же блоке).
Ошибки: код выхода 1 — есть расхождение; сетевые и StaleState — наружу.
"""

import argparse
import gzip
import hashlib
import json
import sys
from pathlib import Path

import nnode
from stdhttp import NodeRefused

VIRTUAL = ("hash", "stateRoot", "blockHash", "transactions", "transactionHash", "transactionsRoot", "size")


def outcome(v):
    """Итог eth_simulateV1 без полей VIRTUAL — хешей, корней и размера несуществующего симулированного блока и его
    неподписанных транзакций (факт 23.12.2026: у разных узлов они свои при тех же итогах вызовов); статусы, ответы, газ,
    адреса, темы и данные логов сверяются. Ошибок нет."""
    if isinstance(v, dict):
        return {k: outcome(x) for k, x in v.items() if k not in VIRTUAL}
    return [outcome(x) for x in v] if isinstance(v, list) else v


def answer(x, clean=True):
    """Ответ для сравнения: result или текст и данные ошибки (код и слова у версий узла могут отличаться — сверяются данные)."""
    if "result" in x:
        return outcome(x["result"]) if clean else x["result"]
    e = x.get("error") or {}
    return {"error": e.get("data") or e.get("message")}


def pinned(params, record):
    """--pin: те же вызовы, но время каждого симулированного блока — из записи (blockOverrides.time): клиенты ставят его сами
    по-разному (reth +1 с, geth +12 с — факт 24.12.2026, BSC). Ошибок нет."""
    first = json.loads(json.dumps(params[0]))
    for b, r in zip(first["blockStateCalls"], record):
        b.setdefault("blockOverrides", {}).setdefault("time", r["timestamp"])
    return [first, *params[1:]]


def essence(result):
    """--pin: суть итогов — по вызовам: статус, газ, ответ или данные отката (geth кладёт их в error.data, reth — и в
    returnData, часть узлов — только в текст), адреса, темы и данные логов; шапка блока и номера логов у клиентов свои."""
    out = []
    for b in result:
        for c in b["calls"]:
            e, back = c.get("error") or {}, c.get("returnData") or "0x"
            text = e.get("message", "").rpartition("0x")
            data = back if back != "0x" else e.get("data") or ("0x" + text[2] if text[1] else "0x")
            logs = [[x["address"], x["topics"], x["data"]] for x in c.get("logs", [])]
            out.append([c["status"], c["gasUsed"], data, logs])
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("folder", type=Path)
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--rps", type=float, default=4.0)
    ap.add_argument("--every", type=int, default=10, help="каждый N-й eth_call / eth_getCode")
    ap.add_argument("--methods", default="eth_simulateV1,eth_call,eth_getCode", help="что повторять, через запятую")
    ap.add_argument("--pin", action="store_true", help="eth_simulateV1: время блока — из записи, сверяется суть вызовов")
    ap.add_argument("--name", default="replay.json", help="имя файла итога")
    a = ap.parse_args()
    methods = a.methods.split(",")
    packed = a.folder / "raw_rpc.json.gz"
    raw = gzip.decompress(packed.read_bytes()) if packed.exists() else (a.folder / "raw_rpc.json").read_bytes()
    node, seen, bad = nnode.Node(a.rpc, a.rps, stale_tries=60), {}, []
    try:
        client = node.ok("web3_clientVersion", [])
    except NodeRefused:
        client = None  # узел этот метод не отдаёт
    calls, other = 0, []
    for i, q in enumerate(json.loads(raw)):
        m = q["method"]
        if m not in methods:
            continue
        if m in ("eth_call", "eth_getCode"):
            calls += 1
            if calls % a.every:
                continue
        pin = a.pin and m == "eth_simulateV1" and "result" in q
        got = node.rpc(m, pinned(q["params"], q["result"]) if pin else q["params"])
        n = seen.setdefault(m, {"checked": 0, "equal": 0, "equal_with_virtual_header": 0})
        n["checked"] += 1
        n["equal_with_virtual_header"] += answer(got, False) == answer(q, False)
        same = pin and "result" in got and essence(got["result"]) == essence(q["result"])
        for _ in range(8 if pin and not same else 0):
            # Балансировщик отдаёт то reth, то geth; у geth в симуляции свои difficulty и предел газа — крючок может ответить иначе.
            again = node.rpc(m, pinned(q["params"], q["result"]))
            if "result" in again and essence(again["result"]) == essence(q["result"]):
                other.append(i)
                got, same = again, True
                break
        if same or answer(got) == answer(q):
            n["equal"] += 1
        else:
            bad.append({"index": i, "method": m, "record": answer(q), "second": answer(got)})
    doc = {"node": a.rpc, "client": client, "every": a.every, "asked": methods, "methods": seen, "different": bad, "fields_not_compared": list(VIRTUAL),
           "pinned_time": a.pin, "equal_after_other_client": other,
           "stale_replicas_skipped": node.stale_seen}
    (a.folder / a.name).write_text(json.dumps(doc, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    sums = a.folder / "SHA256SUMS"
    if sums.exists():
        lines = [x for x in sums.read_text("utf-8").splitlines() if not x.endswith("  " + a.name)]
        lines.append(f"{hashlib.sha256((a.folder / a.name).read_bytes()).hexdigest()}  {a.name}")
        sums.write_text("\n".join(sorted(lines, key=lambda x: x.split("  ")[1])) + "\n", encoding="utf-8")
    print(json.dumps({"methods": seen, "different": len(bad), "other_client": len(other), "stale": node.stale_seen}))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
