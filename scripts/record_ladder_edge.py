#!/usr/bin/env python3
"""Решение 620 (К19): край лесенки цен пула — ответы виртуального квотера на суммах, которые спрашивает бот.

Запуск: python3 scripts/record_ladder_edge.py --net base|bsc --rpc URL --rpc2 URL --out ПАПКА
Только чтение (eth_call с подменой кода contracts/out/VirtualQuoter). Повторяет ход pools/load_metric_ladder.rs и ladder_refine.rs:
ступени → точка края (сколько пул взял и отдал) → круги середин отрезков (предел точек, допуск LIMIT; непроверенное за последней
ступенью — вон) → другая сторона на выходах
первой. Затем — те же входы обеих сторон (чтение перед сделкой), вход «сколько взял» ± 1 и три суммы между последней ступенью и краем.
Все ответы — на одном блоке и сразу повторены на втором узле; расхождение — запись не пишется.
"""
import argparse
import hashlib
import json
import pathlib
import sys

from eth_utils import keccak

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "tools/arbitrum_record"), str(ROOT / "scripts")]
from record_exec_deadline import ask, block_hash  # noqa: E402
from v4live_rpc import ad, sel, w  # noqa: E402

AT = "0x" + keccak(text="arb.virtual_quoter")[12:].hex()
LIMIT = 0.11
# Пул, функция квотера, сторона котируемой = token0, decimals котируемой, ступени в котируемой, пределы уплотнения.
POOLS = {"base": [("0xeb9a78e4e9e5752c9a896ea43da1ac31c20c10da", "quoteIzi", False, 6, [10, 50, 100, 200, 500, 1000, 2000, 5000], [8])],
         "bsc": [("0xf3eb104c0773d79f69cabf1da938153ce0efafd6", "quoteMetric", False, 18, [1000, 10000, 100000, 500000], [8])]}

# Пулы для проверки «ответ края — точный ответ на вход, который пул взял»: сумма заведомо больше ликвидности.
EDGES = {"base": [("0xeb9a78e4e9e5752c9a896ea43da1ac31c20c10da", "quoteIzi")],
         "bsc": [("0x1ce3082de766ebfe1b4db39f616426631bbb29ac", "quoteIzi"), ("0x76008e4007ab26142dbeafee24d6113de47eb76b", "quoteIzi"),
                 ("0xd647583eadc9d6bdffb88be8f47d8f858fc2a61c", "quoteIzi"), ("0xf3eb104c0773d79f69cabf1da938153ce0efafd6", "quoteMetric"),
                 ("0x720117a6d678ef37cf9792df051da87f5809d117", "quoteMetric"), ("0xb3adeb4a72948f68ccdc8c958a0be4bcea3c0677", "quoteMetric")]}
HUGE = 10 ** 38


class Quoter:
    def __init__(self, url, tag, pool, fn):
        code = (ROOT / "contracts/out/VirtualQuoter.bin-runtime").read_text().strip().removeprefix("0x")
        self.url, self.tag, self.pool, self.fn, self.over, self.seen = url, tag, pool, fn, {AT: dict(code="0x" + code)}, {}

    def raw(self, zero, amount, url=None):
        data = "0x" + sel(self.fn + "(address,bool,uint256)") + ad(self.pool) + w(int(zero)) + w(amount)
        return ask(url or self.url, "eth_call", [dict(to=AT, data=data), self.tag, self.over])

    def ask(self, zero, amount):
        key = (zero, amount)
        if key not in self.seen:
            self.seen[key] = self.raw(zero, amount)
        r = self.seen[key]
        return int(r[2:66], 16), int(r[66:130], 16)


def rate_out(a, b, x):
    ra, rb = (p[1] * 10 ** 36 // p[0] for p in (a, b))
    t, span = x - a[0], b[0] - a[0]
    r = ra + (rb - ra) * t // span if rb >= ra else ra - (ra - rb) * t // span
    return x * r // 10 ** 36


def side(q, zero, amounts, left):
    """Ход бота по одной стороне → точки [(вход, выход)]."""
    pts = []
    for a in amounts:
        used, out = q.ask(zero, a)
        if used < a or not out:
            if pts and used > pts[-1][0] and out > pts[-1][1]:
                pts.append((used, out))
            break
        pts.append((a, out))
    for a in amounts[1:]:  # вторая пачка бота — все суммы сразу
        q.ask(zero, a)
    tail = pts[-2][0] if len(pts) > 1 and pts[-1][0] not in amounts else None
    segs, bad = [(a[0], b[0]) for a, b in zip(pts, pts[1:])], []
    while left and segs:
        mids = [a + (b - a) // 2 for a, b in segs if b - a >= 2][:left]
        if not mids:
            break
        bad += [a for a, b in segs if b - a >= 2 and a + (b - a) // 2 not in mids]
        segs = []
        for m in mids:
            used, out = q.ask(zero, m)
            i = next(k for k, p in enumerate(pts) if p[0] >= m)
            if used < m:
                bad.append(pts[i - 1][0])
                continue
            if abs(rate_out(pts[i - 1], pts[i], m) - out) / out * 100 <= LIMIT:
                continue
            segs += [(pts[i - 1][0], m), (m, pts[i][0])]
            pts.insert(i, (m, out))
            left -= 1
    bad = [x for x in bad + [a for a, _ in segs] if tail is not None and x >= tail]
    return [p for p in pts if not bad or p[0] <= min(bad)]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--net", required=True, choices=POOLS)
    a.add_argument("--rpc", required=True)
    a.add_argument("--rpc2", required=True)
    a.add_argument("--out", required=True)
    a = a.parse_args()
    head = ask(a.rpc, "eth_getBlockByNumber", ["latest", False])
    if block_hash(a.rpc2, head["number"]) != head["hash"]:
        raise SystemExit("узлы видят разные блоки — запись не склеивается")
    pools = []
    rows = [(*p[:-1], n) for p in POOLS[a.net] for n in p[-1]]
    for pool, fn, zero, dec, usd, budget in rows:
        q = Quoter(a.rpc, head["number"], pool, fn)
        steps = [u * 10 ** dec for u in usd]
        buy = side(q, zero, steps, budget)
        sell = side(q, not zero, [p[1] for p in buy], budget)
        edge = next(q.ask(zero, x)[0] for x in steps if q.ask(zero, x)[0] < x)
        last = max(x for x in steps if x < edge)
        between = [last + (edge - last) * k // 4 for k in (1, 2, 3)]
        for x in between + [edge - 1, edge, edge + 1] + [p[0] for p in buy]:
            q.ask(zero, x)
        for p in sell:
            q.ask(not zero, p[0])
        for (z, x), got in q.seen.items():
            if q.raw(z, x, a.rpc2) != got:
                raise SystemExit(f"{pool}: ответы узлов разошлись")
        # points — для сведения читателя; тест считает точки кодом бота.
        pools.append(dict(pool=pool, func=fn, quote_zero=zero, ladder_usd=usd, budget=budget, decimals=dec, last_step=str(last), edge=str(edge),
                          between=[str(x) for x in between], points=[[[str(x) for x in p] for p in s] for s in (buy, sell)],
                          answers=[dict(zero=z, amount=str(x), raw=r) for (z, x), r in q.seen.items()]))
        print(pool, "ступень", last, "край", edge, "точек", len(buy), len(sell), "конец", buy[-1][0], "ответов", len(q.seen))
        for x in between:
            i = next((k for k, p in enumerate(buy) if p[0] >= x), None)
            print("  между:", x, "расчёт", i and rate_out(buy[i - 1], buy[i], x), "пул", q.ask(zero, x)[1])
    edges = []
    for pool, fn in EDGES[a.net]:
        q = Quoter(a.rpc, head["number"], pool, fn)
        for zero in (True, False):
            try:
                used, _ = q.ask(zero, HUGE)
            except SystemExit as e:  # пул откатил сумму сам (Biswap V3 biswap-v3-1, вход token1)
                print(pool, zero, "откат", str(e)[-90:])
                continue
            rows = [dict(amount=str(x), raw=q.raw(zero, x)) for x in (HUGE, used)]
            if any(q.raw(zero, int(r["amount"]), a.rpc2) != r["raw"] for r in rows):
                raise SystemExit(f"{pool}: ответы узлов разошлись")
            edges.append(dict(pool=pool, func=fn, zero=zero, answers=rows))
    out = dict(chain=int(ask(a.rpc, "eth_chainId", []), 16), block=int(head["number"], 16), hash=head["hash"],
               nodes=[dict(url=u, client=ask(u, "web3_clientVersion", [])) for u in (a.rpc, a.rpc2)], limit=str(LIMIT), pools=pools, edges=edges)
    path = pathlib.Path(a.out) / f"{a.net}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    print(path, hashlib.sha256(path.read_bytes()).hexdigest())


if __name__ == "__main__":
    main()
