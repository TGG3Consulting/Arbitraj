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
Кто вызывает: разработчик / судья: python3 scripts/record_v7_chain_live.py ethereum|arbitrum|base|bsc [--rpc URL] [--rps 4] [--out ПАПКА].
От чего зависит: tools/native_record/{nnode, npools, cells}.py, tools/arbitrum_record/{exec_v5_live, v4live_*}.py,
  scripts/record_native_ur_cells.py (адреса сетей и список кандидатов), contracts/out/v7.
"""

import argparse
import datetime
import hashlib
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
import exec_v67_conf as conf  # noqa: E402
from exec_v5_live import empty, parser, pick  # noqa: E402
from record_native_ur_cells import MC3, NETS, cand_file  # noqa: E402
from v4live_rpc import ad, adr, enc_execute, parse_call, sel, uint_of, w  # noqa: E402

JUDGED = (19, 20, 21, 23)  # виды, которые судит live_rule.rs
PARTS = (("фронта", "ArbExecutor"), ("движка", "ArbExecutorV6Engine"), ("модуля", "ArbExecutorV7Native"))
# Пулы двух ERC-20 прежних записей — первыми (Ethereum — executor_v5_ethereum_2026-11-26, BSC — записи v5 / v6), затем erc20.
ERC20 = {
    "ethereum": {"v4": ["0x0fb0e40cec3bb23e13abc585958a93c796fbea56955e19a23727a716a0423239",
                        "0x395f91b34aa34a477ce3bc6505639a821b286a62b1a164fc1887fa3a5ef713a5"]},
    "bsc": {"v4": ["0x92e5d26cf484a2dc2a48bf0f96e50e7b29cf54dfb520de664b7db88a959c1ddf",
                   "0xb12f0c5fe62a9a7eecce88bcf7926044ac0842e8935f43fcdab119c62b450e0d",
                   "0xc89b1f76929a5e88de04d43706e9a6aec4dc9593243aa9d962e9e98250e92817"],
            "infinity_cl": ["0xa005f46e21d51102360f3e34e9b19c363e6b959ddc9849ac23ec9c13ec36171f",
                            "0xdfe5344e064b6c7ea77724a1f5f0fe87fc8cfa0d55506a38560898e68e71eef8",
                            "0xed4de4a3e800f8ae9fd35210fe75d984330dd598eacca45fef81a96e24307803"]},
}
ERC20["arbitrum"] = ERC20["base"] = {"v4": []}  # пулы двух ERC-20 — только список кандидатов
CLASSIC = {"arbitrum": "arb_dex", "base": "base_dex"}  # сети со строками прежних видов (Fluid, LB v2.0, V3, V2): площадка
USD = {"base": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
       "arbitrum": "0xaf88d065e77c8cc2239327c5edb3a432268e5831", "ethereum": "0xdac17f958d2ee523a2206206994597c13d831ec7", "bsc": "0x55d398326f99059ff775485246999027b3197955"}


def artefacts():
    """Коды out/v7 со сверкой ArbExecutor.sha256: [(название, sha, 0x-код)]. Ошибка — ValueError."""
    d = ROOT / "contracts/out/v7"
    listed = dict(reversed(s.split("  ")) for s in (d / "ArbExecutor.sha256").read_text().splitlines() if "  " in s)
    out = []
    for title, name in PARTS:
        raw = (d / f"{name}.bin-runtime").read_bytes().replace(b"\r\n", b"\n")
        sha = hashlib.sha256(raw).hexdigest()
        if listed.get(f"{name}.bin-runtime") != sha:
            raise ValueError(f"{name}: SHA-256 {sha} ≠ ArbExecutor.sha256")
        out.append((title, sha, "0x" + raw.decode("ascii").strip().removeprefix("0x")))
    return out


def limits(node, tag, p, a, ctx, tin, tout, amount):
    """Обе стороны одной симуляцией: минимум = квотер проходит, + 1 — откат; остатки фронта, движка, модуля."""
    who, x = ctx["w"], ctx["x"]
    qa = cases.quote_at(node, tag, p, a, who, tin, tout, amount)[0]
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
        who, x = adr_of(f"arb.584.v7.{a.network}.wallet"), adr_of(f"arb.584.v7.{a.network}.executor")
        made = ["0x" + keccak256(bytes.fromhex("d694" + x[2:] + n))[-20:].hex() for n in ("01", "02")]
        if not all(empty(node, tag, i) for i in (who, x, *made)):
            raise ValueError("адрес симуляции занят")
        ctx = dict(w=who, x=x, parts=[x, *made], deadline=int(header["timestamp"], 16) + 600, slots={})
        rec = dict(summary=[], calls=[], skipped=[], min_out=[], pools=[])
        picked = []
        for fam, cfg in net["families"].items():
            erc = list(dict.fromkeys(ERC20[a.network].get(fam, []) + [i["pool_id"] for i in cands["erc20"][f"{a.network}:{fam}"]]))
            nat = [i["pool_id"] for i in cands["pools"][f"{a.network}:{fam}"]]
            for ids, wn in ((erc, None), (nat, net["wnative"])):
                good = []
                for pid in ids:
                    p, why = npools.read(node, tag, fam, cfg, pid, wn)
                    good += [p] if p else []
                    if not p:
                        rec["skipped"].append(dict(kind=npools.KINDS[fam], pool_id=pid, why=why))
                got = pick(node, tag, a, ctx, good, rec)
                picked += got
                if not got:
                    rec["skipped"].append(dict(kind=npools.KINDS[fam], native=bool(wn), why="ни один пул не прошёл подбор"))
        if a.network != "bsc":
            found = mgr.bv3_pools(node, tag, a, rec["skipped"])
            for hk in mgr.BV3_HOOK_KINDS:
                picked += pick(node, tag, a, ctx, [p for p in found if p["bv3_hook_kind"] == hk], rec, 3 if hk == "none" else 2)
        if a.network in CLASSIC:  # виды записи v6 (exec_v5_live.py), которых правило не судит: Fluid, LB v2.0, V3, V2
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
        ov.update({x: {"code": parts[0][2], "stateDiff": front}, made[0]: {"code": parts[1][2]}, made[1]: {"code": parts[2][2]}})
        ctx["overrides"] = ov
        seen, err = node.simulate(tag, ov, [{"from": who, "to": x, "input": "0x" + sel(f"{n}()")}
                                            for n in ("owner", "wnative", "engine", "native4")])
        if not seen or [adr(c["returnData"], 0) for c in seen] != [who, net["wnative"], *made]:
            raise RuntimeError(f"слоты фронта v7 не подтверждены: {err or seen}")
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
    a = ap.parse_args()
    names = ["bsc_uniswap", "bsc_infinity"] if a.network == "bsc" else [a.network]
    net = dict(NETS[names[0]], families={k: v for n in names for k, v in NETS[n]["families"].items()})
    a.pools_per_kind, a.max_impact_pct, a.base = 3, 3.0, [net["wnative"], USD[a.network]]
    if a.network in CLASSIC:  # адреса прежних видов — справочник «Первый запуск» (exec_v67_conf.py)
        more = parser().parse_args(["--rpc", a.rpc or net["rpc"]])
        conf.apply(more, conf.addresses(net["chain_id"], CLASSIC[a.network]))
        for k, v in vars(more).items():
            if not hasattr(a, k):
                setattr(a, k, v)
    if a.network != "bsc":
        prof = next(p["settings"] for p in json.loads((ROOT / "config/first_run_dex.json").read_text("utf-8"))
                    if p["id"] == f"balancer-v3-{a.network}")
        a.bv3_vault, a.bv3_router, a.bv3_pool, a.bv3_max_pools = prof["dex.vault"].lower(), prof["dex.quoter"].lower(), [], 12
        a.bv3_lists = {k: v for k, v in prof.items() if k.startswith("dex.bv3_") and isinstance(v, list)}
    parts, node = artefacts(), nnode.Node(a.rpc or net["rpc"], a.rps, net.get("stale_tries", 0))
    cands = json.loads(cand_file(a.network).read_text("utf-8"))
    header, rec = nnode.pinned(node, net["chain_id"], phase(node, a, net, parts, cands))
    date = datetime.datetime.fromtimestamp(int(header["timestamp"], 16), datetime.timezone.utc).strftime("%Y-%m-%d")
    out, ctx = a.out or ROOT / f"tests/data/executor_v7_{a.network}_live_{date}", rec["ctx"]
    text = (
        f"# Приёмка исполнителя v7 · {a.network} · {date} (решение 584)\n\n- chainId: {net['chain_id']}\n"
        f"- sha256 симулированного bin-runtime: {parts[0][1]}\n"
        + "".join(f"- SHA-256 runtime {t}: {s}\n" for t, s, _ in parts)
        + f"- Блок {int(header['number'], 16)}, хеш `{header['hash']}`, время {int(header['timestamp'], 16)} (finalized при записи)\n"
        f"- Узел: {node.url} ({header['client']}) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)\n"
        f"- Кошелёк `{ctx['w']}`, фронт `{ctx['x']}`, движок `{ctx['parts'][1]}`, модуль `{ctx['parts'][2]}` (адреса из хеша)\n"
        f"- Обёртка {net['wnative']}; запросы: {json.dumps(node.counts)}\n- Источник: `scripts/record_v7_chain_live.py`\n\n"
        "Подмена в eth_simulateV1: код фронта, движка, модуля (contracts/out/v7), слоты конструктора фронта, балансы и "
        "разрешения кошелька. summary.json — строки (а) / (б) правила live_rule.rs, \"native\": true — пул с нативной "
        "currency0 (классы 19N / 20N / 21N). min_out.json — минимум = квотер проходит, + 1 — откат, остатки фронта, движка и "
        "модуля. pools.json — выбранные и пропущенные пулы с причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — "
        "SHA256SUMS. Транзакций нет.\n")
    nnode.write(out, dict(summary=rec["summary"], calls=rec["calls"], min_out=rec["min_out"], slots=ctx["slots"], hooks_reject=[],
                          pools=dict(chosen=rec["pools"], skipped=rec["skipped"])), text, node.log)
    print(out)


if __name__ == "__main__":
    main()
