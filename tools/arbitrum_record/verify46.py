#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/verify46.py
Что делает: решение 585 — факты сети о строках 42161 справочника config/first_run_dex.json с пометкой «требует
  проверки узлом»: на одном закреплённом блоке публичного узла (хеш блока сверяется на втором узле) — код фабрики
  и пар (байт, keccak256), сколько пар отдаёт фабрика, сходятся ли связи пара → factory() → фабрика и
  getPair / getPool → пара, обмены за --days суток (число, последний, кто отправитель), роутеры — отправители
  обменов, чей factory() равен фабрике. Наличие кода и связей НЕ доказывает, что адрес — протокола: источник
  адреса судит человек (docs/notes/arbitrum/verify46.md).
  Пишет --out (JSON): chain_id, block, block_hash, second_node, rows {id: факты}. Только чтение, не чаще --rps.
Кто вызывает: вручную: python3 tools/arbitrum_record/verify46.py --rpc URL --rpc2 URL --multicall 0x… --out ФАЙЛ
От чего зависит: verify46_rpc.py, verify46_facts.py, verify46_create2.py, config/first_run_dex.json.
Ошибки: узел другой сети, хеш блока на втором узле другой — выход с кодом 1.
"""

import argparse
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import verify46_facts as facts  # noqa: E402
from verify46_rpc import Rpc  # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
CHAIN = 42161
UNVERIFIED = "требует проверки узлом"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rpc", required=True, help="узел записи (публичный)")
    ap.add_argument("--rpc2", required=True, help="второй узел — сверка хеша блока")
    ap.add_argument("--multicall", required=True, help="адрес Multicall3 сети")
    ap.add_argument("--rps", type=float, default=4.0)
    ap.add_argument("--days", type=int, default=28, help="глубина поиска обменов, суток")
    ap.add_argument("--pools", help="JSON {id: [адрес пула]} — пулы индексатора для видов без перечисления")
    ap.add_argument("--sources", help="JSON {rows: {id: {router}}} — роутеры со страниц самих протоколов")
    ap.add_argument("--only", help="id через запятую")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    node, other = Rpc(a.rpc, a.rps, a.multicall), Rpc(a.rpc2, 1)
    for n in (node, other):
        if int(n.ok("eth_chainId", []), 16) != CHAIN:
            sys.exit(f"{n.url}: не сеть {CHAIN}")
    rows = json.load(open(os.path.join(ROOT, "config", "first_run_dex.json"), encoding="utf-8"))
    only = set(a.only.split(",")) if a.only else None
    known = {}
    for r in rows:
        for h in r["settings"].get("dex.pool_code_hashes", []):
            known.setdefault(r["settings"].get("dex.kind"), {})[h] = True
    rows = [r for r in rows if r["chain_id"] == CHAIN and (r["id"] in only if only else UNVERIFIED in r["source"])]
    pools = json.load(open(a.pools, encoding="utf-8")) if a.pools else {}
    pages = json.load(open(a.sources, encoding="utf-8"))["rows"] if a.sources else {}
    node.pin(40)  # события создания — до закрепления блока состояния: узел хранит только недавние состояния
    made = {r["id"]: facts.created(node, r["settings"]["dex.factory"].lower(), r["settings"]["dex.kind"])
            for r in rows if r["settings"]["dex.kind"] in facts.CREATED}
    node.pin(40)
    second = other.ok("eth_getBlockByNumber", [hex(node.block), False])
    if second["hash"] != node.hash:
        sys.exit(f"хеш блока {node.block}: {node.hash} ≠ {second['hash']} ({a.rpc2})")
    older = node.ok("eth_getBlockByNumber", [hex(node.block - 1_000_000), False])
    per_day = 86400 * 1_000_000 // (node.time - int(older["timestamp"], 16))
    start = node.block - a.days * per_day
    out = {"chain_id": CHAIN, "block": node.block, "block_hash": node.hash, "timestamp": node.time, "endpoint": a.rpc,
           "second_node": {"endpoint": a.rpc2, "block_hash": second["hash"]}, "multicall3": a.multicall.lower(),
           "swaps_from_block": start, "swaps_days": a.days, "rows": {}}
    # Состояние — сразу для всех строк (узел хранит недавние блоки), события — потом: они от состояния не зависят.
    for r in rows:
        out["rows"][r["id"]] = facts.state(node, r, pools.get(r["id"], []), made.get(r["id"]),
                                            known.get(r["settings"]["dex.kind"], {}))
        if pages.get(r["id"], {}).get("router"):
            facts.router(node, out["rows"][r["id"]], r["settings"]["dex.factory"].lower(), pages[r["id"]]["router"])
        print(r["id"], "состояние", out["rows"][r["id"]].get("pairs"), file=sys.stderr, flush=True)
    for r in rows:
        f = out["rows"][r["id"]]
        facts.swaps(node, f, start, r["settings"].get("dex.factory"))
        print(r["id"], "обменов", f["swaps"]["count"], file=sys.stderr, flush=True)
        f.pop("all_pools", None)
    out["requests"] = node.count
    with open(a.out, "w", encoding="utf-8") as fh:
        json.dump(out, fh, ensure_ascii=False, indent=1)
        fh.write("\n")
    print("записано:", a.out, "запросов", node.count, file=sys.stderr)


if __name__ == "__main__":
    main()
