#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/modules_sim.py
Что делает: решение 585 ч. 4 (критика реализации, п. 2 и Б1) — проверка модулей шага ДО развёртывания: eth_simulateV1
  поверх блока --at (по умолчанию голова), только чтение (newfam_rec.py), транзакции в сеть не уходят. Модуль создаётся в
  симуляции из contracts/out/newfam/<имя>.json от пустого адреса D (адрес — keccak(rlp([D, 0]))). Два отдельных прогона
  на одном блоке и времени:
  quote — вход лежит на МОДУЛЕ (подмена слота баланса, как у бота: quote/oracle_module.rs): BrownFi — модуль.quote(пара,
    вход, сумма, шаги); Nabla — модуль.quote(роутер, вход, выход, сумма) и отдельно квотер Portal (eth_call);
  swap — вход лежит на кошельке W: approve(модуль, сумма) → модуль.swap (шаг BALANCER, как исполнитель) → balanceOf
    входа и выхода у W и у модуля.
  BrownFi — пары обеих фабрик с резервами, обе стороны; почему цена не читается — priceOf(токен, minPriceAge) фабрики.
  Nabla — все пары активов Portal, обе стороны, и poolByAsset роутера по каждому активу.
  Пишет tests/data/arbitrum_modules_sim_<дата>[_<блок>]/sim.json, raw_rpc.json, meta.json. Тест —
  tests/arbitrum_modules_sim.rs.
Кто вызывает: record_all.py (--only modules_sim) или вручную: python3 tools/arbitrum_record/modules_sim.py --rpc URL
  [--at БЛОК --only brownfi] (блок со свежей ценой — сразу после Swap пары; нужен узел с состоянием этого блока).
От чего зависит: newfam_rec.py, contracts/out/newfam/*.json. Адреса — как oracle_amm.py.
Ошибки: ответ узла с ошибкой пишется в запись как есть.
"""

import argparse
import json
import os
import time

import newfam_rec as r
from curve_crypto_rpc import keccak256
from stdhttp import StaleState

D = "0x00000000000000000000000000000000000d0d0d"
W = "0x0000000000000000000000000000000000c0ffee"
NABLA = {"portal": "0xcB94Eee869a2041F3B44da423F78134aFb6b676B", "router": "0x7bcFc8b8ff61456ad7C5E2be8517D01df006d18d"}
BROWNFI = {"v2": "0xD05395a6b6542020FBD38D31fe1377130b35592E", "v3": "0xe49805412EDFDF4C458B297e7C1534588Fa3F1F0"}
SWAP = "swap((bytes32,uint8,address,address,uint256,bytes),(address,bool,address,bool),uint256,uint256)"
QUOTE = "quoteSwapExactTokensForTokens(uint256,address[],address[],uint256[])"  # подпись развёрнутого Portal (0x20995e88)
NO_STATE = ("historical state", "missing trie node")


class Patient(r.ReadNode):
    """ReadNode, который повторяет запрос, если балансировщик отдал его узлу без состояния блока --at или узел занят."""

    def rpc(self, method, params, timeout=120):
        """Ответ узла. Ошибки: 60 попыток без ответа по существу — RuntimeError (в запись сбой узла не попадает)."""
        for k in range(60):
            try:
                j = super().rpc(method, params, timeout)
            except (Exception, StaleState) as e:  # noqa: BLE001 — 429, обрыв, нет состояния блока: повтор
                last = str(e)[:200]
                time.sleep(0.2 if isinstance(e, StaleState) else min(1 + k, 10))
                continue
            last = str(j.get("error", ""))
            if not any(m in last for m in NO_STATE):
                return j
            self.log.pop()  # ответ узла без состояния — не часть записи
        raise RuntimeError(f"{method}: {last}")


def artifact(name):
    """creation байткод сборки (hex без 0x)."""
    with open(os.path.join(r.ROOT, "contracts", "out", "newfam", name + ".json"), encoding="utf-8") as fh:
        return json.load(fh)["creation"]


def slot(node, token, tag, n=80):
    """Слот mapping балансов токена (0..n) — balanceOf(W) со stateDiff меток. None — не найден."""
    diff = {r.mapslot(r.ad(W), i): "0x" + r.w(1000 + i) for i in range(n)}
    res, err = node.call(token, "0x" + r.sel("balanceOf(address)") + r.ad(W), tag, overrides={token: {"stateDiff": diff}})
    v = r.word(res, 0) - 1000 if not err and res and len(res) >= 66 else -1
    return v if 0 <= v < n else None


def swap_data(pool_id, tin, tout, amount, minimum, deadline):
    """Данные модуль.swap — SingleSwap и FundManagement шага BALANCER (contracts/ArbExecutor.sol _balancer)."""
    head = r.w(0xe0) + r.ad(W) + r.w(0) + r.ad(W) + r.w(0) + r.w(minimum) + r.w(deadline)
    return "0x" + r.sel(SWAP) + head + pool_id[2:] + r.w(0) + r.ad(tin) + r.ad(tout) + r.w(amount) + r.w(0xc0) + r.w(0)


def simulate(node, at, holder, tin, s, amount, calls):
    """eth_simulateV1 одного блока (время = время блока + 1): у holder подменён баланс tin. (вызовы, ошибка)."""
    over = {tin: {"stateDiff": {r.mapslot(r.ad(holder), s): "0x" + r.w(amount)}}}
    st = {"stateOverrides": over, "calls": calls, "blockOverrides": {"time": hex(at["time"] + 1)}}
    j = node.rpc("eth_simulateV1", [{"blockStateCalls": [st], "validation": False}, at["tag"]], timeout=300)
    return (j["result"][0]["calls"], None) if "result" in j else (None, j.get("error"))


def case(node, at, name, ctor, pool_id, tin, tout, amount, ask, pair=None, steps=0):
    """Случай: прогоны quote (данные вызова ask) и swap. Возвращает запись (см. шапку)."""
    mod = "0x" + keccak256(bytes([0xd6, 0x94]) + bytes.fromhex(D[2:]) + bytes([0x80]))[12:].hex()
    c = {"name": name, "module": mod, "token_in": tin, "token_out": tout, "amount": str(amount), "steps": steps,
         "pool_id": pool_id, "pair": pair, "slot": slot(node, tin, at["tag"]), "swap_ok": False}
    if c["slot"] is None:
        return dict(c, error="слот баланса входа не найден")
    make = {"from": D, "input": "0x" + artifact(name) + ctor}
    c["quote"], c["quote_error"] = simulate(node, at, mod, tin, c["slot"], amount, [make, {"from": W, "to": mod, "input": ask}])
    calls = [make, {"from": W, "to": tin, "input": "0x" + r.sel("approve(address,uint256)") + r.ad(mod) + r.w(amount)},
             {"from": W, "to": mod, "input": swap_data(pool_id, tin, tout, amount, 1, at["time"] + 600)}]
    calls += [{"from": W, "to": t, "input": "0x" + r.sel("balanceOf(address)") + r.ad(a)} for a in (W, mod) for t in (tin, tout)]
    c["swap"], c["error"] = simulate(node, at, W, tin, c["slot"], amount, calls)
    c["swap_ok"] = bool(c["swap"]) and c["swap"][2]["status"] == "0x1"
    return c


def adr1(node, to, sig, args, tag):
    """Адрес из ответа геттера (None — откат)."""
    res = r.call(node, to, sig, args, tag).get("result")
    return r.adr(res, 0) if res and len(res) >= 66 else None


def brownfi(node, at, steps, share):
    """Случаи BrownFi: пары с резервами обеих сторон не меньше share единиц, вход — резерв / share, обе стороны."""
    out, tag = [], at["tag"]
    for ver, fac in BROWNFI.items():
        age = r.word(r.call(node, fac, "minPriceAge()", "", tag)["result"], 0)
        for i in range(r.word(r.call(node, fac, "allPairsLength()", "", tag)["result"], 0)):
            pa = adr1(node, fac, "allPairs(uint256)", r.w(i), tag)
            toks = [adr1(node, pa, s, "", tag) for s in ("token0()", "token1()")]
            res = r.call(node, pa, "getReserves()", "", tag)["result"]
            if min(r.word(res, 0), r.word(res, 1)) < share:
                continue
            price = {t: r.call(node, fac, "priceOf(address,uint256)", r.ad(t) + r.w(age), tag) for t in toks}
            for a, b in ((0, 1), (1, 0)):
                amt = r.word(res, a) // share
                ask = "0x" + r.sel("quote(address,address,uint256,uint256)") + r.ad(pa) + r.ad(toks[a]) + r.w(amt) + r.w(steps)
                c = case(node, at, "BrownFiModule", r.ad(fac) + r.w(int(ver == "v3")), "0x" + r.w((steps << 160) | int(pa, 16)),
                         toks[a], toks[b], amt, ask, pa, steps)
                out.append(dict(c, version=ver, reserves=[str(r.word(res, 0)), str(r.word(res, 1))], price_of=price))
    return out


def nabla(node, at, po, ro, exps):
    """Случаи Nabla: все пары активов Portal; вход — 10^-e целого токена (exps). + пулы роутера и квотер Portal."""
    tag = at["tag"]
    h = r.call(node, po, "getRouterAssets(address)", r.ad(ro), tag)["result"]
    toks = [r.adr(h, 2 + i) for i in range(r.word(h, 1))]
    orc = adr1(node, ro, "oracleAdapter()", "", tag)
    pool = {t: adr1(node, ro, "poolByAsset(address)", r.ad(t), tag) for t in toks}
    ans = {t: r.call(node, orc, "getAssetPrice(address)", r.ad(t), tag) for t in toks}
    price = {t: r.word(x["result"], 0) if "result" in x else 0 for t, x in ans.items()}
    out = []
    for a in toks:
        dec = r.word(r.call(node, a, "decimals()", "", tag)["result"], 0)
        for b, e in [(b, e) for b in toks if b != a for e in exps]:
            amt = 10 ** max(dec - e, 0)
            ask = "0x" + r.sel("quote(address,address,address,uint256)") + r.ad(ro) + r.ad(a) + r.ad(b) + r.w(amt)
            c = case(node, at, "NablaModule", r.ad(po), "0x" + r.ad(ro), a, b, amt, ask)
            args = (r.w(amt) + r.w(0x80) + r.w(0xe0) + r.w(0x120) + r.w(2) + r.ad(a) + r.ad(b) + r.w(1) + r.ad(ro)
                    + r.w(2) + r.w(price[a]) + r.w(price[b]))
            c.update(portal_quote=r.call(node, po, QUOTE, args, tag), pools=[pool[a], pool[b]], price_of={a: ans[a], b: ans[b]})
            out.append(c)
    return out


def main():
    ap = argparse.ArgumentParser(description="Симуляция модулей шага до развёртывания (решение 585 ч. 4)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--rps", type=float, default=5.0)
    ap.add_argument("--steps", type=int, default=28)
    ap.add_argument("--share", type=int, default=1000, help="вход = резерв входа пары / share")
    ap.add_argument("--at", type=int, help="блок состояния (по умолчанию голова)")
    ap.add_argument("--only", choices=["brownfi", "nabla"])
    ap.add_argument("--portal", default=NABLA["portal"], help="Portal Nabla (другая сеть — docs.nabla.fi)")
    ap.add_argument("--router", default=NABLA["router"], help="Router Nabla")
    ap.add_argument("--exps", default="3", help="Nabla: степени e через запятую, вход = 10^-e целого токена")
    ap.add_argument("--net", default="arbitrum", help="имя сети в записи (адрес узла должен быть этой сети)")
    a = ap.parse_args()
    node = Patient(a.rpc, a.rps)
    b = a.at or r.head(node)
    at = {"tag": hex(b), "time": int(node.ok("eth_getBlockByNumber", [hex(b), False])["timestamp"], 16)}
    cases = brownfi(node, at, a.steps, a.share) if a.only != "nabla" else []
    cases += nabla(node, at, a.portal, a.router, [int(e) for e in a.exps.split(",")]) if a.only != "brownfi" else []
    d = r.out_dir("modules_sim") + (f"_{b}" if a.at else "") + (f"_{a.net}" if a.net != "arbitrum" else "")
    os.makedirs(d, exist_ok=True)
    r.save(d, "sim.json", {"net": a.net, "chain_id": int(node.ok("eth_chainId", []), 16), "block": b, "time": at["time"], "wallet": W, "deployer": D, "cases": cases})
    r.finish(node, d, {"block": b, "cases": len(cases), "swap_ok": sum(c["swap_ok"] for c in cases)})


if __name__ == "__main__":
    main()
