#!/usr/bin/env python3
"""Файл: scripts/record_v5_chain_live.py
Что делает: T488-02 — запись приёмки исполнителя v5 (contracts/out/, решение 488) своим узлом Base (chainId 8453) или
  Ethereum (1) по правилу решения 400 — тем же кодом, что запись Arbitrum (tools/arbitrum_record/exec_v5_live.py:
  подбор пулов, слоты токенов, eth_simulateV1 (а) / (б), квотер в том же состоянии, кредит Swap — v4live_mgr.py,
  v4live_cases.py, v4live_slots.py, v4live_write.py). Классы, которые правило судит (live_class.rs CLASSES): 19 Uniswap V4
  без крючка и 23 Balancer V3 (пулы без крючка и с крючками, которые бот берёт: static / surge / mev). Шаги 26–31
  правило не судит (live_proof.rs number → None) — их проверяют EVM-сценарии contracts/evmtest (T488-03).
  Адреса — из профилей сети в config/first_run_dex.json (uniswap-v4-<сеть>: dex.pool_manager / dex.quoter /
  dex.state_view; balancer-v3-<сеть>: dex.vault, dex.quoter — Router V3, как quote/quoter_balancer_v3.rs, списки
  dex.bv3_*); обёртка нативной монеты — wrapped_native из tests/data/executor_v5_<сеть>_2026-11-26/candidates.json.
  Пишет tests/data/executor_v5_<сеть>_live_<дата H>/ (README.md со строками «- chainId: N» и «sha256 симулированного
  bin-runtime: <sha>», summary.json, hooks_reject.json, calls.json, slots.json, pools.json, raw_rpc.json). Только чтение
  узла (eth_call, eth_getLogs, eth_getCode, eth_getBalance, eth_getStorageAt, eth_simulateV1): транзакций, ключей,
  подписей нет. Чтобы бот судил по новой записи, её папку добавляют строкой SOURCES в exec/executor/live_record.rs
  (вместо executor_v5_<сеть>_2026-11-26 — одна запись на пару «версия, сеть», live_record::find берёт первую).
Кто вызывает: Тигран или арбитр на сервере с узлом: `python3 scripts/record_v5_chain_live.py base --rpc
  http://127.0.0.1:8547` (Ethereum — `ethereum --rpc <узел Ethereum>`).
От чего зависит: Python 3.8+ (стандартная библиотека), tools/arbitrum_record/{exec_v5_live, recnode, v4live_*}.py,
  config/first_run_dex.json, contracts/out/ArbExecutor.{bin-runtime, sha256}; узел с eth_simulateV1.
Ошибки: сеть узла ≠ сети аргумента, SHA-256 кода ≠ записанному, нет eth_simulateV1, адрес X не пуст — выход с кодом 2 и
  причиной (exec_v5_live.fail).
"""

import argparse
import datetime
import hashlib
import json
import os
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
sys.path.insert(0, os.path.join(ROOT, "tools", "arbitrum_record"))

import exec_v5_live as live  # noqa: E402 — pick, empty, fail: те же правила, что у записи Arbitrum
import recnode  # noqa: E402
import v4live_cases as cases  # noqa: E402
import v4live_mgr as mgr  # noqa: E402
import v4live_slots as slots  # noqa: E402
from curve_crypto_rpc import keccak256  # noqa: E402
from stdhttp import StaleState  # noqa: E402
from v4live_rpc import Node, w  # noqa: E402
from v4live_write import write  # noqa: E402

NETS = {"base": (8453, "Base"), "ethereum": (1, "Ethereum")}
NA = "не записывается (вид не судится правилом; scripts/record_v5_chain_live.py)"


def args():
    ap = argparse.ArgumentParser(description="Приёмка исполнителя v5 своим узлом Base / Ethereum (решения 400, 488; T488-02)")
    ap.add_argument("network", choices=sorted(NETS))
    ap.add_argument("--rpc", required=True, help="HTTP JSON-RPC своего узла этой сети (с eth_simulateV1)")
    ap.add_argument("--wallet", help="адрес кошелька W (не секрет; по умолчанию — пустой адрес, проверяется)")
    ap.add_argument("--pools-per-kind", type=int, default=3)
    ap.add_argument("--bv3-per-hook", type=int, default=2)
    ap.add_argument("--bv3-max-pools", type=int, default=40)
    ap.add_argument("--bv3-pool", action="append", default=[], help="пул Balancer V3 вдобавок к getPools() фабрик")
    ap.add_argument("--max-impact-pct", type=float, default=3.0)
    ap.add_argument("--log-chunk", type=int, default=500000, help="блоков в одном eth_getLogs")
    ap.add_argument("--v4-blocks", type=int, default=20000000, help="окно поиска Initialize до H, блоков")
    ap.add_argument("--v4-scan", type=int, default=300, help="сколько пулов из событий проверить")
    ap.add_argument("--out", default=None, help="папка (по умолчанию tests/data/executor_v5_<сеть>_live_<дата H>)")
    a = ap.parse_args()
    a.chain_id, a.net = NETS[a.network]
    a.runtime = os.path.join(ROOT, "contracts", "out", "ArbExecutor.bin-runtime")
    a.sha_file = os.path.join(ROOT, "contracts", "out", "ArbExecutor.sha256")
    a.data_root = os.path.join(ROOT, "tests", "data")
    with open(os.path.join(ROOT, "config", "first_run_dex.json"), encoding="utf-8") as fh:
        cfg = json.load(fh)
    prof = {p["id"]: p["settings"] for p in cfg if p.get("network") == a.network}
    v4, bv3 = prof[f"uniswap-v4-{a.network}"], prof[f"balancer-v3-{a.network}"]
    a.v4_pool_manager, a.v4_quoter, a.v4_state_view = (v4[k].lower() for k in ("dex.pool_manager", "dex.quoter", "dex.state_view"))
    a.bv3_vault, a.bv3_router = bv3["dex.vault"].lower(), bv3["dex.quoter"].lower()
    a.bv3_lists = {k: v for k, v in bv3.items() if k.startswith("dex.bv3_") and isinstance(v, list)}
    cand = os.path.join(a.data_root, f"executor_v5_{a.network}_2026-11-26", "candidates.json")
    with open(cand, encoding="utf-8") as fh:
        a.wnative = json.load(fh)["wrapped_native"].lower()
    a.base = [a.wnative]
    # Поля README записи для видов, которые этот скрипт не пишет (v4live_write.py печатает их всегда).
    a.fluid_resolver = a.lb20_factory = a.lb20_router = a.v3_factory = a.v3_quoter = a.v2_factory = NA
    a.v3_fee, a.v2_fee_pips = "—", "—"
    return a


def phase(node, a, code, v4_found, skipped, head):
    """Состояние на свежем блоке H: X и W, подбор пулов 19 / 23, симуляции (а) / (б). Возвращает: (head, время H, X, W,
    rec, ctx). Ошибки: live.fail; StaleState — наружу (recnode.fresh повторит на новом блоке)."""
    start = len(node.log)
    try:
        tag = hex(head)
        ht = int(node.ok("eth_getBlockByNumber", [tag, False])["timestamp"], 16)
        x = "0x" + keccak256(f"arb.exec_v5_live.{a.network}.executor".encode()).hex()[-40:]
        wl = (a.wallet or "0x" + keccak256(f"arb.exec_v5_live.{a.network}.wallet".encode()).hex()[-40:]).lower()
        if not live.empty(node, tag, x):
            live.fail(f"адрес X {x} не пуст на H")
        x_ov = {x: {"code": code, "stateDiff": {"0x" + w(0): "0x" + w(int(wl, 16)), "0x" + w(1): "0x" + w(int(a.wnative, 16))}}}
        probe, err = node.simulate(tag, x_ov, [{"from": wl, "to": x, "input": "0x8da5cb5b"}])  # owner()
        if probe is None:
            live.fail(f"eth_simulateV1 не работает на узле: {err}")
        ctx = {"w": wl, "x": x, "deadline": ht + 600, "slots": {}}
        rec = {"skipped": list(skipped), "summary": [], "calls": [], "hooks_reject": [], "pools": {}, "sim_errors": [],
               "bv3_hook_missing": []}
        chosen = {19: live.pick(node, tag, a, ctx, mgr.v4_pools(node, tag, v4_found, a, rec["skipped"]), rec), 23: []}
        found23 = mgr.bv3_pools(node, tag, a, rec["skipped"])
        for hk in mgr.BV3_HOOK_KINDS:
            got = live.pick(node, tag, a, ctx, [p for p in found23 if p["bv3_hook_kind"] == hk], rec,
                            None if hk == "none" else a.bv3_per_hook)
            chosen[23] += got
            if not got and hk != "none":
                rec["bv3_hook_missing"].append(hk)
                rec["summary"].append({"case": "нет пулов", "kind": 23, "bv3_hook_kind": hk,
                                       "note": "пула Balancer V3 с этим видом крючка, который бот берёт, нет"})
        tokens = {t: s for t, s in ctx["slots"].items() if "error" not in s}
        fund = {}
        for lst in chosen.values():
            for _, tin, _, amt, _ in lst:
                fund[tin] = max(fund.get(tin, 0), amt)
        ov, why = slots.overrides(node, tag, tokens, wl, x, fund)
        if ov is None:
            live.fail(f"подмена состояния: {why}")
        ov.update(x_ov)
        ctx["overrides"] = ov
        for k, lst in chosen.items():
            rec["pools"][k] = [dict(p, token_in=tin, token_out=tout, amount_in=str(amt)) for p, tin, tout, amt, _ in lst]
            if not lst:
                rec["summary"].append({"case": "нет пулов", "kind": k, "note": "ни один пул не прошёл подбор (skipped)"})
            for p, tin, tout, amt, qa in lst:
                rows, calls, err = cases.case_ab(node, tag, p, a, ctx, tin, tout, amt, qa)
                rec["summary"] += rows
                rec["calls"] += calls
                if err:
                    rec["sim_errors"].append({"kind": k, "pool_id": p["pool_id"], "error": str(err)[:400]})
                print(k, p["pool_id"][:12], [(r["case"], r["status"], r["got"]) for r in rows], file=sys.stderr, flush=True)
        return head, ht, x, wl, rec, ctx
    except StaleState:
        del node.log[start:]
        raise


def main():
    a = args()
    node = Node(a.rpc)
    if int(node.ok("eth_chainId", []), 16) != a.chain_id:
        live.fail(f"узел не {a.net} (chainId ≠ {a.chain_id})")
    raw = open(a.runtime, "rb").read().replace(b"\r\n", b"\n")
    sha = hashlib.sha256(raw).hexdigest()
    want = [ln.split()[0] for ln in open(a.sha_file, encoding="utf-8") if ln.strip().endswith("ArbExecutor.bin-runtime")]
    if want != [sha]:
        live.fail(f"SHA-256 {a.runtime} = {sha}, в {a.sha_file}: {want}")
    code = "".join(raw.decode("ascii").split())
    code = code if code.startswith("0x") else "0x" + code
    skipped = []
    v4_found = mgr.v4_inits(node, int(node.ok("eth_blockNumber", []), 16), a, skipped)
    head, ht, x, wl, rec, ctx = recnode.fresh(lambda: int(node.ok("eth_blockNumber", []), 16),
                                              lambda h: phase(node, a, code, v4_found, skipped, h))
    date = datetime.datetime.fromtimestamp(ht, datetime.timezone.utc).strftime("%Y-%m-%d")
    out = a.out or os.path.join(a.data_root, f"executor_v5_{a.network}_live_{date}")
    for r in rec["summary"]:
        r["chain_id"] = a.chain_id
    write(out, dict(label="v5", net=a.net, script_path="scripts/record_v5_chain_live.py", build="сборка v5, решение 488",
                    chain_id=a.chain_id, a=a, sha=sha, head=head, ht=ht, x=x, w=wl, rec=rec, slots=ctx["slots"], log=node.log))
    print("записано:", out, file=sys.stderr)


if __name__ == "__main__":
    main()
