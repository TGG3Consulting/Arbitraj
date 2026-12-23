#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/forks_585_v3.py
Что делает: проверка узлом DEX вида «концентрированная ликвидность V3» справочника «Первый запуск» с пометкой «требует
  проверки узлом», которых нет в forks_482.py и ramses.py (решение 585): виды KINDS, адреса — config/first_run_dex.json.
  Только чтение. Пулы — первая страница GeckoTerminal DEX (--pools с ликвидностью > 0). На одном блоке B: код фабрики и
  пулов, поля пула и реестр getPool, шаг тиков уровней (feeAmountTickSpacing), тики TickLens Uniswap V3 и ticks(t) пула,
  виртуальный квотер бота на долях баланса (запросы — forks_482_v3.py). Поле slot0 разбирает тест.
  Пишет tests/data/arbitrum_forks_585_v3_<дата>/: v3.json, meta.json, gt.json, README.md.
Кто вызывает: record_all.py (шаг forks_585_v3) или вручную: python3 tools/arbitrum_record/forks_585_v3.py --rpc URL.
От чего зависит: forks_585.py (строки справочника, код, пулы GT), forks_482_v3.py, recnode.py, nodepace.py.
Ошибки: DEX без пулов — пустой список pools; StaleState — фаза B заново.
"""

import argparse
import datetime
import hashlib
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import forks_482_v3 as v3  # noqa: E402
import nodepace  # noqa: E402
import recnode  # noqa: E402
import stdhttp as requests  # noqa: E402
from curve_plain_pools import Batch, call  # noqa: E402
from forks_482 import UNI_LENS  # noqa: E402
from forks_585 import MARK, ROOT, code_rec  # noqa: E402
from v4live_rpc import sel, w, word  # noqa: E402

KINDS = {"v3_fork_pancake", "v3_fork", "solidly_v3"}
SKIP = {"arbidex-v3"}  # уже в forks_482.py
TIERS = [80, 100, 400, 450, 500, 2500, 3000, 10000, 20000]


def rows():
    """Строки справочника 42161 с пометкой, вид KINDS. Ошибок нет."""
    with open(os.path.join(ROOT, "config", "first_run_dex.json"), encoding="utf-8") as fh:
        return [p for p in json.load(fh) if p["chain_id"] == 42161 and MARK in p["source"]
                and p["settings"]["dex.kind"] in KINDS and p["id"] not in SKIP]


def pools(b, dex, keep):
    """Пулы DEX из GeckoTerminal с ликвидностью > 0. Возвращает: ([(пул, (token0, token1, fee))], ответ GT)."""
    r = requests.get(f"https://api.geckoterminal.com/api/v2/networks/arbitrum/dexes/{dex}/pools", params={"page": 1},
                     headers={"Accept": "application/json"}, timeout=60)
    gt = [x["attributes"]["address"].lower() for x in (r.json().get("data") or [])] if r.status_code == 200 else []
    out = []
    for p in gt:
        g = b.run([call(p, "0x" + sel(s), "latest") for s in ("token0()", "token1()", "fee()", "liquidity()")])
        if all(len(x.get("result") or "") >= 66 for x in g) and word(g[3]["result"], 0) and len(out) < keep:
            out.append((p, ("0x" + g[0]["result"][-40:], "0x" + g[1]["result"][-40:], word(g[2]["result"], 0))))
    return out, {"dex": dex, "status": r.status_code, "pools": gt}


def phase(b, pre, a, vq, head):
    """Фаза состояния на блоке head. Возвращает: (head, [запись DEX])."""
    tag, out = head["number"], []
    for p, found in pre:
        dex = {"factory": p["settings"]["dex.factory"], "uniswap_lens": UNI_LENS, "words": a.words}
        g = b.run([("eth_getCode", [dex["factory"], tag])]
                  + [call(dex["factory"], "0x" + sel("feeAmountTickSpacing(uint24)") + w(t), tag) for t in TIERS])
        rec = {"id": p["id"], "kind": p["settings"]["dex.kind"], "factory": dex["factory"], "factory_code": code_rec(g[0]),
               "tiers": dict(zip(map(str, TIERS), g[1:])), "pools": []}
        for pool, tok in found:
            st = v3.parse_state(b.run(v3.state_reqs(dex, pool, tok, tag)))
            code = code_rec(b.one("eth_getCode", [pool, tag]))
            reqs, marks = v3.quote_reqs(dex, pool, tok, st, [0.0001, 0.003, 0.05], vq, tag)
            ans = [{"mark": list(m), **x} for m, x in zip(marks, b.run(reqs))]
            ticks = sorted({t for x in ans if x["mark"][0] == "lens" for t in v3.lens_ticks(x.get("result"))})
            got = b.run(v3.ticks_reqs(pool, ticks, tag))
            rec["pools"].append({"pool": pool, "token0": tok[0], "token1": tok[1], "fee": tok[2], "code": code, "state": st,
                                 "answers": ans, "ticks": [{"tick": t, **x} for t, x in zip(ticks, got)]})
        out.append(rec)
    return head, out


def main():
    ap = argparse.ArgumentParser(description="Проверка узлом V3-видов справочника Arbitrum (решение 585)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--pools", type=int, default=3)
    ap.add_argument("--words", type=int, default=8)
    a = ap.parse_args()
    b, pre, gts = Batch(a.rpc), [], []
    for p in rows():
        found, gt = pools(b, p["id"], a.pools)
        pre.append((p, found))
        gts.append(gt)
        print(p["id"], len(found), file=sys.stderr, flush=True)
    with open(os.path.join(ROOT, "contracts", "out", "VirtualQuoter.bin-runtime"), encoding="ascii") as fh:
        vq = "0x" + fh.read().strip().replace("0x", "")
    head, recs = recnode.fresh(lambda: b.one("eth_getBlockByNumber", ["latest", False])["result"],
                               lambda h: phase(b, pre, a, vq, h))
    day = os.environ.get("ARB_RECORD_DATE") or datetime.datetime.now(datetime.timezone.utc).date().isoformat()
    out = os.path.join(ROOT, "tests", "data", "arbitrum_forks_585_v3_" + day)
    os.makedirs(out, exist_ok=True)
    meta = {"chainId": b.one("eth_chainId", [])["result"], "block": int(head["number"], 16), "hash": head["hash"],
            "timestamp": int(head["timestamp"], 16), "words": a.words, "endpoint": nodepace.label(a.rpc)}
    lines = []
    for name, body in (("meta.json", meta), ("v3.json", recs), ("gt.json", gts)):
        text = json.dumps(body, ensure_ascii=False, indent=1)
        with open(os.path.join(out, name), "w", encoding="utf-8") as fh:
            fh.write(text)
        lines.append(f"{hashlib.sha256(text.encode()).hexdigest()}  {name}\n")
    with open(os.path.join(out, "README.md"), "w", encoding="utf-8") as fh:
        fh.write(f"# Пулы V3-видов справочника Arbitrum One, пометка «{MARK}» — {meta['endpoint']}, {day}\n\nЗаписано "
                 f"tools/arbitrum_record/forks_585_v3.py: только чтение. Блок B = {meta['block']} ({meta['hash']}). DEX: "
                 f"{len(recs)}.\n\n## SHA-256\n\n" + "".join(lines))


if __name__ == "__main__":
    main()
