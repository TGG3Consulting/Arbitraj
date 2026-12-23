#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/books_sim.py
Что делает: решение 585 ч. 4, запись R2 (вторая часть) — модули шага книг ДО развёртывания (CloberV1Module,
  LighterV1Module, MangroveModule из contracts/out/newfam): тем же ходом, что modules_sim.py case (eth_simulateV1 поверх
  головы: создание модуля, вход кошельку W подменой слота баланса, approve, swap шага BALANCER, балансы после), по
  каждому рынку последней записи books.py (tests/data/arbitrum_books_<вид>_*/book.json) — обе стороны, вход —
  --share-я доля выхода лучшего уровня стороны (в монете входа — по цене уровня). Только чтение, транзакции не уходят.
  Пишет tests/data/arbitrum_books_sim_<дата>/sim.json (по случаю: вид, рынок, poolId, вход, ответ симуляции).
  Тест — tests/arbitrum_books_sim.rs: выход модуля = расчёт бота (quote/levels_pricing.rs) на записанной книге.
Кто вызывает: record_all.py (--only books_sim — после books_clober,books_lighter,books_mangrove) или вручную.
От чего зависит: newfam_rec.py, modules_sim.py (case), записи books.py, contracts/out/newfam/*.json.
Ошибки: записи книг нет — вид пропускается; код выхода 0.
"""

import argparse
import glob
import json
import os

import newfam_rec as r
from modules_sim import Patient, case


def last(which):
    """Последняя запись книги вида или None."""
    ds = sorted(glob.glob(os.path.join(r.ROOT, "tests", "data", f"arbitrum_books_{which}_*", "book.json")))
    if not ds:
        return None
    with open(ds[-1], encoding="utf-8") as fh:
        return json.load(fh)


def sides(which, rec):
    """(имя модуля, аргументы конструктора, poolId, вход, выход, лучший уровень (вход, выход)) по рынкам записи."""
    out = []
    if which == "clober" and rec:
        for m in rec["markets"]:
            dq, db = (18 - (m["decimals"].get(t) or 18) for t in (m["quote"], m["base"]))
            for tin, tout, lv in ((m["quote"], m["base"], m["asks"]), (m["base"], m["quote"], m["bids"])):
                if lv and lv[0][2]:
                    cash = lv[0][1] * m["quote_unit"]  # котируемая уровня (rawToQuote); база — rawToBase
                    size = cash if tin == m["quote"] else cash * 10 ** 18 * 10 ** dq // (10 ** db * lv[0][2])
                    out.append(("CloberV1Module", r.ad(rec["factory"]), "0x" + r.ad(m["market"]), tin, tout, size))
    if which == "lighter" and rec and rec.get("router"):
        for b in rec["books"]:
            for o in b["orders"] if isinstance(b["orders"], list) else []:
                tin, tout = (b["token1"], b["token0"]) if o[4] else (b["token0"], b["token1"])
                cost = o[3] if o[4] else o[2]
                out.append(("LighterV1Module", r.ad(rec["factory"]) + r.ad(rec["router"]), "0x" + r.ad(b["book"]), tin, tout, cost))
                break
    if which == "mangrove" and rec:
        for m in rec["markets"]:
            for s in m["sides"]:
                if s["offers"]:
                    out.append(("MangroveModule", r.ad(rec["core"]), "0x" + r.w(m["tick_spacing"]), s["inbound"], s["outbound"],
                                s["offers"][0][2]))
    return out


def main():
    ap = argparse.ArgumentParser(description="Симуляция модулей книг до развёртывания (решение 585 ч. 4, R2)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--rps", type=float, default=10.0)
    ap.add_argument("--share", type=int, default=2, help="вход = объём лучшего уровня / share")
    ap.add_argument("--block", type=int, help="закреплённый блок (по умолчанию — голова)")
    a = ap.parse_args()
    node = Patient(a.rpc, a.rps)
    d = r.out_dir("books_sim")
    b = a.block or r.head(node)
    tag = hex(b)
    ts = int(node.ok("eth_getBlockByNumber", [tag, False])["timestamp"], 16)
    cases = []
    for which in ("clober", "lighter", "mangrove"):
        rec = last(which)
        for name, ctor, pid, tin, tout, size in sides(which, rec):
            c = case(node, {"tag": tag, "time": ts}, name, ctor, pid, tin, tout, max(size // a.share, 1))
            c.update({"which": which, "book_block": rec.get("block")})
            cases.append(c)
    r.save(d, "sim.json", {"block": b, "time": ts, "cases": cases})
    r.finish(node, d, {"block": b, "cases": len(cases)})


if __name__ == "__main__":
    main()
