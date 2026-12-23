#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/forks_585.py
Что делает: проверка узлом DEX семейства «пара x·y = k» справочника «Первый запуск» с пометкой «требует проверки узлом»
  (решение 585; config/first_run_dex.json, chain_id 42161 — адресов DEX в скрипте нет). Только чтение.
  До блока B: пулы DEX из GeckoTerminal (первая страница) и первые --scan пар фабрики; остаются пары с резервами > 0.
  На одном блоке B: код фабрики и пар (keccak), allPairsLength(), factory() пары, геттеры комиссии пары и фабрики,
  getReserves, getAmountOut пары (если есть); комиссия — измерением: обмен swap() симулируется eth_call с подменой
  балансов пары (вход = резерв + dx), наименьшая комиссия в миллионных долях, при которой пара принимает выход по формуле
  исполнителя (forks_482_v2.v2_out = ArbExecutor.sol _v2Out), — двоичным поиском; в запись идут вызовы на границе:
  fee — принят, fee − 1 — откат, выход + 1 — откат. Вывод о справочнике делает тест tests/arbitrum_forks_585_live.rs.
  Пишет tests/data/arbitrum_forks_585_<дата>/: v2.json, meta.json, gt.json, README.md.
Кто вызывает: record_all.py (шаг forks_585) или вручную: python3 tools/arbitrum_record/forks_585.py --rpc URL.
От чего зависит: curve_plain_pools.py (Batch, call), forks_482_v2.py (v2_out), v4live_slots.py (кандидаты слотов баланса),
  recnode.py (fresh), nodepace.py, stdhttp.py; GeckoTerminal.
Ошибки: DEX без ответа фабрики или без пар — строка с причиной (why) в записи; StaleState — фаза B заново.
"""

import argparse
import datetime
import hashlib
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import nodepace  # noqa: E402
import recnode  # noqa: E402
import stdhttp as requests  # noqa: E402
import v4live_slots as slots  # noqa: E402
from curve_crypto_rpc import keccak256  # noqa: E402
from curve_plain_pools import Batch, call  # noqa: E402
from curve_sim import SENDER  # noqa: E402
from forks_482_v2 import v2_out  # noqa: E402
from v4live_rpc import ad, sel, w, word  # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
MARK = "требует проверки узлом"
KINDS = {"v2_fork_executor", "v2_fork_executor_create2", "v2_fork_dual_create2_live_fee", "v2_deltaswap_router",
         "v2_omni_universal", "v2_diamond_create", "oasisswap_v2_router", "fraxswap_twamm", "camelot_v2", "solidly_v1",
         "antfarm"}
PAIR = ["factory()", "token0()", "token1()", "getReserves()", "swapFee()", "fee()", "stable()", "kLast()"]
FACTORY = ["allPairsLength()", "swapFee()", "fee()", "stableFee()", "volatileFee()", "getFee(bool)0", "getFee(bool)1"]
FEE_MAX = 100_000  # 10 % в миллионных: выше — комиссия пары не из этой формулы


def data(sig):
    """Данные вызова геттера; «getFee(bool)0» — подпись с последним знаком-аргументом."""
    return "0x" + sel(sig[:-1]) + w(int(sig[-1])) if sig[-1] in "01" and sig[-2] == ")" else "0x" + sel(sig)


def rows():
    """Строки справочника 42161 с пометкой и видом KINDS. Ошибок нет."""
    with open(os.path.join(ROOT, "config", "first_run_dex.json"), encoding="utf-8") as fh:
        return [p for p in json.load(fh) if p["chain_id"] == 42161 and MARK in p["source"]
                and p["settings"]["dex.kind"] in KINDS]


def candidates(b, dex, fac, scan):
    """Пары DEX: GeckoTerminal, затем первые scan пар фабрики. Возвращает: ([адрес], сырой ответ GT)."""
    r = requests.get(f"https://api.geckoterminal.com/api/v2/networks/arbitrum/dexes/{dex}/pools", params={"page": 1},
                     headers={"Accept": "application/json"}, timeout=60)
    gt = [x["attributes"]["address"].lower() for x in (r.json().get("data") or [])] if r.status_code == 200 else []
    n = b.one(*call(fac, data("allPairsLength()"), "latest")).get("result")
    n = word(n, 0) if n and len(n) >= 66 else 0
    got = b.run([call(fac, "0x" + sel("allPairs(uint256)") + w(i), "latest") for i in range(min(scan, n))])
    out = [a for a in gt if len(a) == 42] + ["0x" + g["result"][-40:] for g in got if len(g.get("result") or "") == 66]
    return list(dict.fromkeys(out)), {"dex": dex, "status": r.status_code, "pools": gt}


def alive(b, pairs, keep):
    """Первые keep пар с обоими резервами > 0 (latest)."""
    got = b.run([call(p, data("getReserves()"), "latest") for p in pairs])
    ok = [p for p, g in zip(pairs, got) if len(g.get("result") or "") >= 130 and word(g["result"], 0) and word(g["result"], 1)]
    return ok[:keep]


def code_rec(g):
    raw = bytes.fromhex((g.get("result") or "0x")[2:])
    return {"bytes": len(raw), "keccak256": "0x" + keccak256(raw).hex()}


def swap_req(pair, side, out, tag):
    """swap(out) пары с подменой балансов: вход = резерв + dx, выход = резерв."""
    ov = {side["tin"]: {"stateDiff": {side["slot_in"]: "0x" + w(side["r_in"] + side["dx"])}}}
    ov.setdefault(side["tout"], {"stateDiff": {}})["stateDiff"][side["slot_out"]] = "0x" + w(side["r_out"])
    z = side["zfo"]
    d = "0x" + sel("swap(uint256,uint256,address,bytes)") + w(0 if z else out) + w(out if z else 0) + ad(SENDER) + w(128) + w(0)
    return ("eth_call", [{"from": SENDER, "to": pair, "data": d}, tag, ov])


def find_slots(b, recs, tag):
    """Слоты баланса пары у обоих токенов (v4live_slots: один вызов — все кандидаты) → {(токен, пара): слот | None}."""
    keys = [(t, r["pair"]) for r in recs for t in (r["token0"], r["token1"])]
    reqs = []
    for t, p in keys:
        diff = {s: "0x" + w((k + 1) << slots.TAG_SHIFT) for k, (_, _, s) in enumerate(slots._balance_cands(p))}
        reqs.append(("eth_call", [{"to": t, "data": "0x" + sel("balanceOf(address)") + ad(p)}, tag, {t: {"stateDiff": diff}}]))
    out = {}
    for (t, p), g in zip(keys, b.run(reqs)):
        v = word(g["result"], 0) & ((1 << 255) - 1) if len(g.get("result") or "") >= 66 else 0
        k, cands = (v >> slots.TAG_SHIFT) - 1, slots._balance_cands(p)
        out[(t, p)] = cands[k][2] if 0 <= k < len(cands) and not v & ((1 << slots.TAG_SHIFT) - 1) else None
    return out


def measure(b, recs, tag, frac):
    """Комиссия сторон пар: двоичный поиск по всем сторонам сразу, затем вызовы границы в запись (side["probe"])."""
    found = find_slots(b, recs, tag)
    sides = []
    for r in recs:
        r["sides"] = []
        for z in (True, False):
            tin, tout = (r["token0"], r["token1"]) if z else (r["token1"], r["token0"])
            r_in, r_out = (r["r0"], r["r1"]) if z else (r["r1"], r["r0"])
            s = {"zfo": z, "tin": tin, "tout": tout, "r_in": r_in, "r_out": r_out, "dx": max(1, int(r_in * frac)),
                 "slot_in": found[(tin, r["pair"])], "slot_out": found[(tout, r["pair"])]}
            r["sides"].append(s)
            if s["slot_in"] and s["slot_out"]:
                sides.append((r["pair"], s, [0, FEE_MAX + 1]))
    while any(lo < hi for _, _, (lo, hi) in sides):
        todo = [x for x in sides if x[2][0] < x[2][1]]
        mids = [(x[2][0] + x[2][1]) // 2 for x in todo]
        got = b.run([swap_req(p, s, v2_out(s["dx"], s["r_in"], s["r_out"], m), tag) for (p, s, _), m in zip(todo, mids)])
        for (_, _, lim), m, g in zip(todo, mids, got):
            lim[0], lim[1] = (lim[0], m) if "result" in g else (m + 1, lim[1])
    reqs, marks = [], []
    for p, s, (fee, _) in sides:
        s["fee_ppm"] = fee if fee <= FEE_MAX else None
        for name, f, extra in (("fee", fee, 0), ("fee-1", fee - 1, 0), ("out+1", fee, 1)):
            if s["fee_ppm"] is not None and f >= 0:
                out = v2_out(s["dx"], s["r_in"], s["r_out"], f) + extra
                reqs.append(swap_req(p, s, out, tag))
                marks.append((s, name, f, out))
    for (s, name, f, out), g in zip(marks, b.run(reqs)):
        s.setdefault("probe", []).append({"case": name, "fee_ppm": f, "out": str(out), **g})
    sims = [(r, s) for r in recs for s in r["sides"]]
    sig = "0x" + sel("getAmountOut(uint256,address)")
    for (r, s), g in zip(sims, b.run([call(r["pair"], sig + w(s["dx"]) + ad(s["tin"]), tag) for r, s in sims])):
        s["getAmountOut"] = g
        for k in ("dx", "r_in", "r_out"):
            s[k] = str(s[k])


def phase(b, pre, a, head):
    """Фаза состояния на блоке head. Возвращает: (head, [запись DEX])."""
    tag, out, live = head["number"], [], []
    for p, pairs in pre:
        fac = p["settings"]["dex.factory"]
        got = b.run([("eth_getCode", [fac, tag])] + [call(fac, data(s), tag) for s in FACTORY])
        rec = {"id": p["id"], "kind": p["settings"]["dex.kind"], "factory": fac, "factory_code": code_rec(got[0]),
               "factory_state": dict(zip(FACTORY, got[1:])), "pairs": []}
        for pair in pairs:
            g = b.run([("eth_getCode", [pair, tag])] + [call(pair, data(s), tag) for s in PAIR])
            st = dict(zip(PAIR, g[1:]))
            r = {"pair": pair, "code": code_rec(g[0]), "state": st}
            if all(len(st[k].get("result") or "") >= 66 for k in ("token0()", "token1()", "getReserves()")):
                r.update(token0="0x" + st["token0()"]["result"][-40:], token1="0x" + st["token1()"]["result"][-40:],
                         r0=word(st["getReserves()"]["result"], 0), r1=word(st["getReserves()"]["result"], 1))
                live.append(r)
            rec["pairs"].append(r)
        out.append(rec)
    measure(b, live, tag, a.fraction)
    for r in live:
        r["r0"], r["r1"] = str(r["r0"]), str(r["r1"])
    return head, out


def main():
    ap = argparse.ArgumentParser(description="Проверка узлом пар V2-видов справочника Arbitrum (решение 585)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--scan", type=int, default=25, help="сколько первых пар фабрики смотреть кроме GeckoTerminal")
    ap.add_argument("--pairs", type=int, default=3, help="пар на DEX в записи")
    ap.add_argument("--fraction", type=float, default=0.01, help="вход — доля резерва")
    a = ap.parse_args()
    b, pre, gts = Batch(a.rpc), [], []
    for p in rows():
        cands, gt = candidates(b, p["id"], p["settings"]["dex.factory"], a.scan)
        pre.append((p, alive(b, cands, a.pairs)))
        gts.append(gt)
        print(p["id"], len(cands), len(pre[-1][1]), file=sys.stderr, flush=True)
    head, recs = recnode.fresh(lambda: b.one("eth_getBlockByNumber", ["latest", False])["result"],
                               lambda h: phase(b, pre, a, h))
    day = os.environ.get("ARB_RECORD_DATE") or datetime.datetime.now(datetime.timezone.utc).date().isoformat()
    out = os.path.join(ROOT, "tests", "data", "arbitrum_forks_585_" + day)
    os.makedirs(out, exist_ok=True)
    meta = {"chainId": b.one("eth_chainId", [])["result"], "block": int(head["number"], 16), "hash": head["hash"],
            "timestamp": int(head["timestamp"], 16), "fraction": a.fraction, "sender": SENDER, "endpoint": nodepace.label(a.rpc)}
    lines = []
    for name, body in (("meta.json", meta), ("v2.json", recs), ("gt.json", gts)):
        text = json.dumps(body, ensure_ascii=False, indent=1)
        with open(os.path.join(out, name), "w", encoding="utf-8") as fh:
            fh.write(text)
        lines.append(f"{hashlib.sha256(text.encode()).hexdigest()}  {name}\n")
    with open(os.path.join(out, "README.md"), "w", encoding="utf-8") as fh:
        fh.write(f"# Пары V2-видов справочника Arbitrum One, пометка «{MARK}» — {meta['endpoint']}, {day}\n\nЗаписано "
                 f"tools/arbitrum_record/forks_585.py: только чтение. Блок B = {meta['block']} ({meta['hash']}). DEX: "
                 f"{len(recs)}. Поля — шапка скрипта.\n\n## SHA-256\n\n" + "".join(lines))


if __name__ == "__main__":
    main()
