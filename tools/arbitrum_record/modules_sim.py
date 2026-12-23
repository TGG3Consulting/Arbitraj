#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/modules_sim.py
Что делает: решение 585 ч. 4 (критика реализации п. 2) — проверка модулей шага ДО развёртывания: eth_simulateV1 одного
  блока поверх головы, только чтение (newfam_rec.py: белый список методов, --rps), транзакции в сеть не уходят:
  1) создание модуля из сборки contracts/out/newfam/<имя>.json (creation + аргументы конструктора) от пустого адреса D
     (адрес модуля = keccak(rlp([D, 0]))); 2) кошельку W подменой слота баланса (слот найден eth_call со stateDiff)
     выдан вход; 3) W: approve(модуль, сумма); 4) BrownFi — модуль.quote(пара, вход, сумма, шаги); 5) W: модуль.swap
     (шаг BALANCER, как исполнитель: SingleSwap(poolId, 0, вход, выход, сумма, ""), FundManagement(W, false, W, false),
     minimum, срок); 6) balanceOf входа и выхода у W и модуля после. Nabla — тот же ход + quoteSwapExactTokensForTokens
     Portal на той же сумме (eth_call на голове).
  Пишет tests/data/arbitrum_modules_sim_<дата>/sim.json (ответы, газ каждого вызова, балансы), raw_rpc.json, meta.json.
  Тест — tests/arbitrum_modules_sim.rs (снимается только с успешной симуляцией обмена: на 19.12.2026 цены Pyth обеих DEX
  устарели — ожидается откат с причиной).
Кто вызывает: record_all.py (--only modules_sim) или вручную: python3 tools/arbitrum_record/modules_sim.py --rpc URL.
От чего зависит: newfam_rec.py, contracts/out/newfam/*.json. Адреса — как oracle_amm.py (docs Nabla, DefiLlama/Sourcify BrownFi).
Ошибки: узел без eth_simulateV1 — запись с {"error"}, код 0 (скрипт готов для своего узла, часть 2 п. 25).
"""

import argparse
import json
import os

import newfam_rec as r
from curve_crypto_rpc import keccak256

D = "0x00000000000000000000000000000000000d0d0d"
W = "0x0000000000000000000000000000000000c0ffee"
NABLA = {"portal": "0xcB94Eee869a2041F3B44da423F78134aFb6b676B", "router": "0x7bcFc8b8ff61456ad7C5E2be8517D01df006d18d"}
BROWNFI = {"v2": "0xD05395a6b6542020FBD38D31fe1377130b35592E", "v3": "0xe49805412EDFDF4C458B297e7C1534588Fa3F1F0"}
SWAP = "swap((bytes32,uint8,address,address,uint256,bytes),(address,bool,address,bool),uint256,uint256)"


def created(sender):
    """Адрес контракта, созданного sender с nonce 0: keccak(rlp([sender, 0]))[12:]."""
    raw = bytes([0xd6, 0x94]) + bytes.fromhex(sender[2:]) + bytes([0x80])
    return "0x" + keccak256(raw)[12:].hex()


def artifact(name):
    """creation байткод сборки (hex без 0x)."""
    with open(os.path.join(r.ROOT, "contracts", "out", "newfam", name + ".json"), encoding="utf-8") as fh:
        return json.load(fh)["creation"]


def slot(node, token, tag, n=80):
    """Слот mapping балансов токена (0..n) — eth_call balanceOf(W) со stateDiff меток. None — не найден."""
    diff = {r.mapslot(r.ad(W), i): "0x" + r.w(1000 + i) for i in range(n)}
    res, err = node.call(token, "0x" + r.sel("balanceOf(address)") + r.ad(W), tag, overrides={token: {"stateDiff": diff}})
    if err or not res:
        return None
    v = r.word(res, 0) - 1000
    return v if 0 <= v < n else None


def swap_data(pool_id, tin, tout, amount, minimum, deadline):
    """Данные модуль.swap (см. шапку)."""
    head = r.w(0xe0) + r.ad(W) + r.w(0) + r.ad(W) + r.w(0) + r.w(minimum) + r.w(deadline)
    single = pool_id[2:].rjust(64, "0") + r.w(0) + r.ad(tin) + r.ad(tout) + r.w(amount) + r.w(0xc0) + r.w(0)
    return "0x" + r.sel(SWAP) + head + single


def case(node, tag, ts, name, ctor, pool_id, tin, tout, amount, quote_pair=None, steps=0):
    """Одна симуляция: создание модуля, вход W, approve, [quote], swap, балансы. Возвращает запись случая."""
    mod = created(D)
    s = slot(node, tin, tag)
    if s is None:
        return {"name": name, "error": "слот баланса входа не найден"}
    over = {tin: {"stateDiff": {r.mapslot(r.ad(W), s): "0x" + r.w(amount)}}}
    bal = lambda t, who: {"from": W, "to": t, "input": "0x" + r.sel("balanceOf(address)") + r.ad(who)}  # noqa: E731
    calls = [{"from": D, "input": "0x" + artifact(name) + ctor},
             {"from": W, "to": tin, "input": "0x" + r.sel("approve(address,uint256)") + r.ad(mod) + r.w(amount)}]
    if quote_pair:
        calls.append({"from": W, "to": mod, "input": "0x" + r.sel("quote(address,address,uint256,uint256)")
                      + r.ad(quote_pair) + r.ad(tin) + r.w(amount) + r.w(steps)})
    calls += [{"from": W, "to": mod, "input": swap_data(pool_id, tin, tout, amount, 1, ts + 600)},
              bal(tin, W), bal(tout, W), bal(tin, mod), bal(tout, mod)]
    st = {"stateOverrides": over, "calls": calls, "blockOverrides": {"time": hex(ts + 1)}}
    j = node.rpc("eth_simulateV1", [{"blockStateCalls": [st], "validation": False}, tag], timeout=300)
    res = j.get("result")
    at = 3 if quote_pair else 2  # номер вызова swap в блоке
    ok = bool(res) and res[0]["calls"][at]["status"] == "0x1"
    return {"name": name, "swap_at": at, "swap_ok": ok, "module": mod, "token_in": tin, "token_out": tout, "amount": str(amount), "slot": s,
            "steps": steps, "pool_id": pool_id, "quote_pair": quote_pair, "result": j.get("result"), "error": j.get("error")}


def main():
    ap = argparse.ArgumentParser(description="Симуляция модулей шага до развёртывания (решение 585 ч. 4)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--rps", type=float, default=10.0)
    ap.add_argument("--steps", type=int, default=40)
    ap.add_argument("--share", type=int, default=1000, help="вход = резерв входа пары / share")
    a = ap.parse_args()
    node = r.ReadNode(a.rpc, a.rps)
    d = r.out_dir("modules_sim")
    b = r.head(node)
    tag = hex(b)
    ts = int(node.ok("eth_getBlockByNumber", [tag, False])["timestamp"], 16)
    cases = []
    for ver, fac in BROWNFI.items():
        n = r.call(node, fac, "allPairsLength()", "", tag)
        for i in range(min(r.word(n["result"], 0), 3) if "result" in n else 0):
            pa = r.adr(r.call(node, fac, "allPairs(uint256)", r.w(i), tag)["result"], 0)
            t0 = r.adr(r.call(node, pa, "token0()", "", tag)["result"], 0)
            t1 = r.adr(r.call(node, pa, "token1()", "", tag)["result"], 0)
            res = r.call(node, pa, "getReserves()", "", tag)
            amt = max(r.word(res["result"], 0) // a.share, 1) if "result" in res else 1
            pid = "0x" + r.w((a.steps << 160) | int(pa, 16))
            cases.append(case(node, tag, ts, "BrownFiModule", r.ad(fac) + r.w(1 if ver == "v3" else 0), pid, t0, t1, amt,
                              quote_pair=pa, steps=a.steps))
    assets = r.call(node, NABLA["portal"], "getRouterAssets(address)", r.ad(NABLA["router"]), tag)
    h = assets.get("result")
    toks = [r.adr(h, 2 + i) for i in range(r.word(h, 1))] if h else []
    if len(toks) >= 2:
        amt = 10 ** 15
        c = case(node, tag, ts, "NablaModule", r.ad(NABLA["portal"]), "0x" + r.ad(NABLA["router"]), toks[0], toks[1], amt)
        args = r.w(amt) + r.w(0x60) + r.w(0xc0) + r.w(2) + r.ad(toks[0]) + r.ad(toks[1]) + r.w(1) + r.ad(NABLA["router"])
        c["portal_quote"] = r.call(node, NABLA["portal"], "quoteSwapExactTokensForTokens(uint256,address[],address[])", args, tag)
        cases.append(c)
    r.save(d, "sim.json", {"block": b, "time": ts, "wallet": W, "deployer": D, "cases": cases})
    r.finish(node, d, {"block": b, "cases": len(cases)})


if __name__ == "__main__":
    main()
