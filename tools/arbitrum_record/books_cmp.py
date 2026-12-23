#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/books_cmp.py
Что делает: решение 585 ч. 4, запись R2 (повтор) — сверка записи книг (books.py) вторым узлом, только чтение: хеш
  закреплённого блока записи у первого узла; на втором узле (публичный узел хранит состояние лишь последних блоков,
  поэтому — его голова «latest»; блоки начала и конца пишутся) — код ролей (eth_getCode фабрик Clober / Lighter, Router Lighter, ядра и
  MgvReader Mangrove), Router.getLimitOrders каждой книги Lighter, MgvReader.offerList каждой стороны Mangrove и
  isEmpty обеих сторон каждого рынка Clober — те же вызовы, что в журнале записи. Пишет
  tests/data/arbitrum_books_cmp_<дата>/cmp.json (ответы обоих узлов) и README.md (блоки, хеши, совпало / нет).
Кто вызывает: вручную после books.py: python3 tools/arbitrum_record/books_cmp.py --rpc URL1 --rpc2 URL2.
От чего зависит: newfam_rec.py, записи books.py (raw_rpc.json с ответами первого узла).
Ошибки: код выхода 0; сбой вызова пишется как {"error"}.
"""

import argparse
import glob
import json
import os

import newfam_rec as r

KEEP = ("getLimitOrders(uint8)", "offerList((address,address,uint256),uint256,uint256)", "isEmpty(bool)")


def raw(which):
    """(запись, журнал запросов) последней записи вида."""
    d = sorted(glob.glob(os.path.join(r.ROOT, "tests", "data", f"arbitrum_books_{which}_2*")))[-1]
    with open(os.path.join(d, "book.json"), encoding="utf-8") as a, open(os.path.join(d, "raw_rpc.json"), encoding="utf-8") as b:
        return json.load(a), json.load(b)


def ask(node, method, params):
    """Ответ узла или {"error"} (HTTP-сбой публичного узла — в запись, не исключение)."""
    try:
        return node.rpc(method, params)
    except Exception as e:  # noqa: BLE001
        return {"error": str(e)[:200]}


def main():
    ap = argparse.ArgumentParser(description="Сверка записи книг вторым узлом (решение 585 ч. 4)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--rpc2", required=True)
    a = ap.parse_args()
    n1, n2 = r.ReadNode(a.rpc, 4), r.ReadNode(a.rpc2, 20)
    recs = {w: raw(w) for w in ("clober", "lighter", "mangrove")}
    b1 = recs["lighter"][0]["block"]
    blk1 = n1.ok("eth_getBlockByNumber", [hex(b1), False])
    head2 = r.head(n2)
    blk2 = n2.ok("eth_getBlockByNumber", [hex(head2), False])
    sels = ["0x" + r.sel(s) for s in KEEP]
    rows = []
    for which, (_, log) in recs.items():
        for q in log:
            p0 = q["params"][0]
            if q["method"] == "eth_getCode":
                ans = ask(n2, "eth_getCode", [p0, "latest"])
            elif q["method"] == "eth_call" and any(p0.get("input", p0.get("data", "")).startswith(s) for s in sels):
                ans = ask(n2, "eth_call", [p0, "latest"])
            else:
                continue
            rows.append({"which": which, "method": q["method"], "params": q["params"], "node1": q.get("result", q.get("error")),
                         "node2": ans.get("result", ans.get("error"))})
    head3 = r.head(n2)
    same = sum(1 for x in rows if x["node1"] == x["node2"])
    d = r.out_dir("books_cmp")
    r.save(d, "cmp.json", {"node1": a.rpc, "block1": b1, "hash1": blk1["hash"], "node2": a.rpc2, "block2": head2, "block2_end": head3,
                           "hash2": blk2["hash"], "rows": rows})
    lines = ["# Сверка записи книг вторым узлом (решение 585 ч. 4, R2) — tools/arbitrum_record/books_cmp.py", "",
             f"- Узел 1: {a.rpc}, закреплённый блок {b1}, хеш {blk1['hash']} (записи books.py, books_sim.py).",
             f"- Узел 2: {a.rpc2}, «latest» блоков {head2}…{head3} (хеш {head2}: {blk2['hash']}); публичный узел хранит",
             "  состояние только последних блоков — повтор на его голове; книги без изменений между блоками (ответы ниже).",
             f"- Вызовов сверено: {len(rows)}, совпало: {same}, разошлось: {len(rows) - same}.", "",
             "| вид | вызов | совпало |", "|---|---|---|"]
    lines += [f"| {x['which']} | {x['method']} {json.dumps(x['params'])[:90]} | {'да' if x['node1'] == x['node2'] else 'нет'} |" for x in rows]
    with open(os.path.join(d, "README.md"), "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines) + "\n")
    r.finish(n2, d, {"block1": b1, "block2": head2, "block2_end": head3, "rows": len(rows), "same": same})


if __name__ == "__main__":
    main()
