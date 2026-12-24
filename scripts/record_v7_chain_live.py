#!/usr/bin/env python3
"""Файл: scripts/record_v7_chain_live.py
Что делает: решение 584 — запись приёмки исполнителя v7 (З7 — Ethereum, ЗИ7 — BSC) по правилу решения 400
  (exec/executor/live_rule.rs) на одном закреплённом блоке (tools/native_record/nnode.py): фронт, движок и модуль out/v7 —
  подменой кода (stateOverrides), слоты фронта [owner, wnative, engine, native4] — как их ставит конструктор (сверка
  вызовами в симуляции). Классы: 19 / 20 / 21 — пулы двух ERC-20, 19N / 20N / 21N — нативная currency0 (строки "native":
  true), 23 — Balancer V3 (Ethereum, Arbitrum, Base). Строки (а) / (б) — тем же кодом, что прежние записи (v4live_cases.case_ab); min_out.json
  — обе стороны с минимумом = квотер и контролем «+ 1 → откат», остатки натива и токенов на фронте, движке, модуле.
  Пулы и суммы выбраны квотером до симуляций (exec_v5_live.pick); откат остаётся в записи.
  Пишет tests/data/executor_v7_<сеть>_live_<дата>/: README.md (chainId, три SHA-256), summary.json, hooks_reject.json,
  calls.json, min_out.json, pools.json, slots.json, raw_rpc.json.gz, SHA256SUMS. Только чтение, без ключей.
Кто вызывает: разработчик / судья: python3 scripts/record_v7_chain_live.py ethereum|arbitrum|base|bsc [--rpc URL] [--rps 4]
  [--out ПАПКА] [--block N] [--version v6] [--hooks].
  --block (решение 617) — исторический блок узла с историей (класс 23: хранилище Balancer V3 с декабря 2026 на паузе); --version v6 —
  тот же набор без нативных пулов, код contracts/out/v6; --hooks — только пулы V4 / Infinity с крючком (папка
  executor_v7_hooks_<сеть>_live_<дата>, откаты — hooks_reject.json; правило класс «с крючком» не принимает, запись — доказательство).
От чего зависит: tools/native_record/{nnode, npools, cells}.py, tools/arbitrum_record/{exec_v5_live, v4live_*}.py,
  tools/native_record/v7meta.py (сборка, адреса, README), scripts/record_native_ur_cells.py (адреса сетей, кандидаты).
"""

import argparse
import datetime
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "tools/native_record"), str(ROOT / "scripts")]
import nnode  # noqa: E402
import npools  # noqa: E402
import v4live_cases as cases  # noqa: E402
import v4live_mgr as mgr  # noqa: E402
import v4live_old as old  # noqa: E402
import v4live_slots as slots  # noqa: E402
from cells import adr_of  # noqa: E402
from curve_crypto_rpc import keccak256  # noqa: E402
from exec_v5_live import empty, pick  # noqa: E402
import v7meta  # noqa: E402
from record_native_ur_cells import MC3, cand_lists  # noqa: E402
from v4live_rpc import ad, adr, enc_execute, parse_call, sel, uint_of, w  # noqa: E402

JUDGED = (19, 20, 21, 23)  # виды, которые судит live_rule.rs


def limits(node, tag, p, a, ctx, tin, tout, amount):
    """Обе стороны одной симуляцией: минимум = квотер проходит, + 1 — откат; остатки фронта, движка, модуля."""
    who, x = ctx["w"], ctx["x"]
    qa = cases.quote_at(node, tag, p, a, who, tin, tout, amount)[0]
    if p["fam"] == "bv3":  # курсы токенов зависят от времени: квотер — в том же симулированном блоке, что обмен
        res, err = node.simulate(tag, ctx["overrides"], [cases.quote_call(p, a, who, tin, tout, amount)[0]])
        qa = uint_of(res[0]) if res else None
        if not qa:
            return dict(pool_id=p["pool_id"], error=str(err or res[0]))
    trade = lambda s, d, n, m: {"from": who, "to": x, "input": enc_execute(s, n, d, m, ctx["deadline"], [cases.step(p, s, d)])}
    erc = lambda t, o: {"from": who, "to": t, "input": "0x" + sel("balanceOf(address)") + ad(o)}
    quote = lambda s, d, n: cases.quote_call(p, a, who, s, d, n)[0]
    left = {f"{n}_{k}": c for n, o in zip(("front", "engine", "module"), ctx["parts"]) for k, c in (
        ("native", {"from": who, "to": MC3, "input": "0x" + sel("getEthBalance(address)") + ad(o)}), ("in", erc(tin, o)),
        ("out", erc(tout, o)))}
    head = [("buy_above", trade(tin, tout, amount, qa + 1)), ("buy_exact", trade(tin, tout, amount, qa))]
    if p["fam"] == "bv3":  # квотер Balancer V3 пишет состояние (v4live_cases.py) — продажа без него в своей записи (б)
        res, err = node.simulate(tag, ctx["overrides"], [c for _, c in head] + list(left.values()))
        names = [n for n, _ in head] + list(left)
    else:
        res, err = node.simulate(tag, ctx["overrides"], [head[1][1], quote(tout, tin, qa)])
        qb = uint_of(res[1]) if res else None
        if not qb:
            return dict(pool_id=p["pool_id"], error=str(err or res[1]))
        tail = [("sell_quote", quote(tout, tin, qa)), ("sell_above", trade(tout, tin, qa, qb + 1)),
                ("sell_exact", trade(tout, tin, qa, qb))]
        res, err = node.simulate(tag, ctx["overrides"], [c for _, c in head + tail] + list(left.values()))
        names = [n for n, _ in head + tail] + list(left)
    if res is None:
        return dict(pool_id=p["pool_id"], error=str(err))
    r = dict(zip(names, res, strict=True))
    return dict(pool_id=p["pool_id"], kind=p["kind"], native=bool(p.get("native")), token_in=tin, token_out=tout,
                amount_in=str(amount), buy_quote=str(qa), left={k: str(uint_of(r[k])) for k in left},
                **{k: dict(status=c["status"], gas=c["gasUsed"], got=str(uint_of(r[k])) if c["status"] else None,
                           revert=c["error"] or c["returnData"][:200] if not c["status"] else "")
                   for k, c in ((n, parse_call(r[n])) for n in names if n not in left)})


def phase(node, a, net, parts, cands):
    """Фаза состояния: выбор пулов, подмена, строки записи. Возвращает словарь записи."""
    def body(header, tag):
        who, x = (adr_of(f"arb.584.{a.version}.{a.network}.{n}") for n in ("wallet", "executor"))
        made = ["0x" + keccak256(bytes.fromhex("d694" + x[2:] + n))[-20:].hex() for n in ("01", "02")[:len(parts) - 1]]
        if not all(empty(node, tag, i) for i in (who, x, *made)):
            raise ValueError("адрес симуляции занят")
        ctx = dict(w=who, x=x, parts=[x, *made], deadline=int(header["timestamp"], 16) + 600, slots={})
        rec = dict(summary=[], calls=[], skipped=[], min_out=[], pools=[], hooks_reject=[])
        picked = []
        for fam, cfg in net["families"].items():
            erc = list(dict.fromkeys(v7meta.ERC20[a.network].get(fam, []) + [i["pool_id"] for i in cands["erc20"].get(f"{a.network}:{fam}", [])]))
            nat = [i["pool_id"] for i in cands["pools"].get(f"{a.network}:{fam}", [])] if a.version == "v7" else []
            for ids, wn in ((erc, None), (nat, net["wnative"])):
                good = []
                for pid in ids:
                    p, why = npools.read(node, tag, fam, cfg, pid, wn, a.hooks)
                    good += [p] if p else []
                    if not p:
                        rec["skipped"].append(dict(kind=npools.KINDS[fam], pool_id=pid, why=why))
                got = pick(node, tag, a, ctx, good, rec)
                picked += got
                if not got:
                    rec["skipped"].append(dict(kind=npools.KINDS[fam], native=bool(wn), why="ни один пул не прошёл подбор"))
        if a.network != "bsc" and not a.hooks:
            found = mgr.bv3_pools(node, tag, a, rec["skipped"])
            for hk in mgr.BV3_HOOK_KINDS:
                picked += pick(node, tag, a, ctx, [p for p in found if p["bv3_hook_kind"] == hk], rec, 3 if hk == "none" else 2)
        if a.network in v7meta.CLASSIC and not a.hooks:  # виды записи v6 (exec_v5_live.py), которых правило не судит: Fluid, LB v2.0, V3, V2
            other = old.fluid_pools(node, tag, a, rec["skipped"]), old.lb20_pools(node, tag, a, rec["skipped"])
            picked += [x for lst in other for x in pick(node, tag, a, ctx, lst, rec)]
            pairs = list(dict.fromkeys((tin, tout) for p, tin, tout, _, _ in picked if not p.get("native")))
            classic = old.classic_pools(node, tag, a, pairs, rec["skipped"])
            for k in (1, 0):
                picked += pick(node, tag, a, ctx, [p for p in classic if p["kind"] == k], rec)
        fund = {}
        for _, tin, _, amount, _ in picked:
            fund[tin] = max(fund.get(tin, 0), amount)
        ov, err = slots.overrides(node, tag, {t: s for t, s in ctx["slots"].items() if "error" not in s}, who, x, fund)
        if err:
            raise RuntimeError(err)
        front = {"0x" + w(i): "0x" + ad(v) for i, v in enumerate((who, net["wnative"], *made))}
        ov.update({x: {"code": parts[0][2], "stateDiff": front}, **{m: {"code": p[2]} for m, p in zip(made, parts[1:], strict=True)}})
        ctx["overrides"] = ov
        seen, err = node.simulate(tag, ov, [{"from": who, "to": x, "input": "0x" + sel(f"{n}()")}
                                            for n in ("owner", "wnative", "engine", "native4")[:1 + len(parts)]])
        if not seen or [adr(c["returnData"], 0) for c in seen] != [who, net["wnative"], *made]:
            raise RuntimeError(f"слоты фронта не подтверждены: {err or seen}")
        for p, tin, tout, amount, qa in picked:
            rows, calls, err = cases.case_ab(node, tag, p, a, ctx, tin, tout, amount, qa)
            if err:
                raise RuntimeError(f"{p['pool_id']}: {err}")
            for r in rows:
                r.update(chain_id=net["chain_id"], native=bool(p.get("native")))
                print(a.network, p["kind"], "N" if r["native"] else "-", p["pool_id"][:10], r["case"], r["status"],
                      r["got_eq_swap_credit"], r["got"] == (r["quoter_out"] if r["case"] == "a" else r["quoter_out_after_a"]),
                      r["x_left"], r["revert"][:80], flush=True)
            rec["summary"] += rows
            rec["hooks_reject"] += [dict(r, reason=r["revert"]) for r in rows if not r["status"] and a.hooks]
            rec["calls"] += calls
            if p["kind"] in JUDGED:
                rec["min_out"].append(limits(node, tag, p, a, ctx, tin, tout, amount))
            rec["pools"].append(dict(p, token_in=tin, token_out=tout, amount_in=str(amount)))
        return dict(rec, ctx=ctx)
    return body


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("network", choices=("ethereum", "arbitrum", "base", "bsc"))
    ap.add_argument("--rpc")
    ap.add_argument("--rps", type=float, default=4.0)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--block", type=int)
    ap.add_argument("--version", default="v7", choices=("v6", "v7"))
    ap.add_argument("--hooks", action="store_true")
    a = ap.parse_args()
    net, parts = v7meta.settings(a), v7meta.artefacts(a.version)
    node = nnode.Node(a.rpc or net["rpc"], a.rps, 200 if a.block else net.get("stale_tries", 0))
    header, rec = nnode.pinned(node, net["chain_id"], phase(node, a, net, parts, cand_lists(a.network)), a.block)
    date = datetime.datetime.fromtimestamp(int(header["timestamp"], 16), datetime.timezone.utc).strftime("%Y-%m-%d")
    out = a.out or ROOT / f"tests/data/executor_{a.version}_{'hooks_' * a.hooks}{a.network}_live_{date}"
    ctx = rec.pop("ctx")
    docs = dict(summary=rec["summary"], calls=rec["calls"], min_out=rec["min_out"], slots=ctx["slots"], hooks_reject=rec["hooks_reject"],
                pools=dict(chosen=rec["pools"], skipped=rec["skipped"]))
    nnode.write(out, docs, v7meta.readme(a, net, parts, header, node, ctx, date), node.log)
    print(out)


if __name__ == "__main__":
    main()
