#!/usr/bin/env python3
"""Снимает записи решения 591 (граница цены покупки DEX) на BSC. Из корня репозитория:
python3 tools/bsc_record/buy_bound_591.py --rpc URL --out tests/data/buy_bound_591
1. revert.json — откат ПОКУПКИ по минимуму выхода: Universal Router (вызов покупки BELDEX 03.12) и исполнители v5, v6
   (записанные вызовы покупки), роутеры PancakeSwap V2 и V3 — eth_simulateV1 и eth_estimateGas с минимумом «получено + 1»; ответы узла дословно.
2. bnb.json — вход обмена USDT → WBNB (пара V2), газ, цена газа и открытый стакан BingX BNB-USDT.
Только чтение: ключей нет, ничего не подписывается и не отправляется. Кошелёк условный, его балансы и разрешения —
подмена состояния. Все запросы к узлу — на одном закреплённом блоке.
"""
import argparse
import datetime
import json
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/arbitrum_record"))
from curve_crypto_rpc import keccak256

USDT = "0x55d398326f99059ff775485246999027b3197955"
WBNB = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c"
PERMIT2 = "0x31c2f6fcff4f8759b3bd5bf0e1084a055615c768"
V2_ROUTER = "0x10ed43c718714eb63d5aa57b78b54704e256024e"
V3_ROUTER = "0x1b81d678ffb9c0263b24a97847620c99d213eb14"
MAX = (1 << 256) - 1
BOOK = "https://open-api.bingx.com/openApi/spot/v1/market/depth?symbol=BNB-USDT&limit=100"
SYMBOL = "https://open-api.bingx.com/openApi/spot/v1/common/symbols?symbol=BNB-USDT"
WALLET = "0x" + keccak256(b"arb.591.wallet").hex()[-40:]


def w(v):
    return f"{int(v, 16) if isinstance(v, str) else v:064x}"


def slot(index, *keys):
    at = w(index)
    for k in keys:
        at = keccak256(bytes.fromhex(w(k) + at)).hex()
    return "0x" + at


def http(url, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data, {"Content-Type": "application/json", "User-Agent": "recorder"})
    with urllib.request.urlopen(req, timeout=40) as r:
        return json.loads(r.read())


class Node:
    def __init__(self, url):
        self.url = url

    def raw(self, method, params):
        return http(self.url, {"jsonrpc": "2.0", "id": 1, "method": method, "params": params})

    def ok(self, method, params):
        r = self.raw(method, params)
        if "result" not in r:
            raise RuntimeError(f"{method}: {r}")
        return r["result"]

    def simulate(self, call, over, tag):
        body = {"blockStateCalls": [{"stateOverrides": over, "calls": [call]}]}
        return self.ok("eth_simulateV1", [body, tag])[0]["calls"][0]


def words(data):
    return [data[i:i + 64] for i in range(10, len(data), 64)]


def reverts(node, name, call, over, tag, out_token, variants):
    """variants(минимум) — [(имя, calldata)]; получено меряется с минимумом 1 по Transfer выхода кошельку."""
    probe = node.simulate(dict(call, input=variants(1)[0][1]), over, tag)
    if probe["status"] != "0x1":
        raise RuntimeError(f"{name}: замер откатился: {probe}")
    me = w(call["from"])
    got = sum(int(x["data"], 16) for x in probe["logs"]
              if x["address"] == out_token and x["topics"][0].startswith("0xddf252ad") and x["topics"][2][2:] == me)
    rows = []
    for label, data in variants(got + 1):
        c = dict(call, input=data)
        sim = node.simulate(c, over, tag)
        if sim["status"] != "0x0":
            raise RuntimeError(f"{name} {label}: отката нет")
        rows.append({"case": f"{name}: {label}", "min_out": str(got + 1), "simulate": sim,
                     "estimate": node.raw("eth_estimateGas", [c, tag, over])})
    return {"case": name, "from": call["from"], "to": call["to"], "received": str(got), "rows": rows}


def router(node, tag, stamp):
    tx = json.loads((ROOT / "tests/data/bsc_ur_tip/beldex-call.json").read_text())
    base = words(tx["input"])
    spender, amount = tx["to"].lower(), int(base[11], 16)
    grant = w((stamp + 3600) << 160 | (1 << 160) - 1)
    over = {USDT: {"stateDiff": {slot(1, WALLET): "0x" + w(amount), slot(2, WALLET, PERMIT2): "0x" + w(MAX)}},
            PERMIT2: {"stateDiff": {slot(1, WALLET, USDT, spender): "0x" + grant}}}

    def data(swap, check):
        x = [w(WALLET) if v == w(tx["from"]) else v for v in base]
        x[2], x[21], x[30] = w(stamp + 600), w(swap), w(check)
        return tx["input"][:10] + "".join(x)

    token = "0x" + base[29][-40:]
    return reverts(node, "Universal Router", {"from": WALLET, "to": spender}, over, tag, token,
                   lambda m: [("минимум шага", data(m, 1)), ("проверка баланса", data(1, m))])


def executor(node, version, folder, tag, stamp):
    log = json.loads((ROOT / "tests/data" / folder / "raw_rpc.json").read_text())
    for r in log:
        if r["method"] != "eth_simulateV1":
            continue
        block = r["params"][0]["blockStateCalls"][0]
        # execute(tokenIn, amountIn, tokenOut, minOut, deadline, steps): вход — USDT, то есть покупка.
        buy = [c for c in block["calls"] if len(c["input"]) > 400 and words(c["input"])[0] == w(USDT)]
        if buy:
            break
    else:
        raise RuntimeError(f"{version}: записанной покупки нет")
    call = {k: buy[0][k] for k in ("from", "to")}

    def data(m):
        x = words(buy[0]["input"])
        x[3], x[4] = w(m), w(stamp + 600)
        return buy[0]["input"][:10] + "".join(x)

    token = "0x" + words(buy[0]["input"])[2][-40:]
    return reverts(node, f"исполнитель {version}", call, block["stateOverrides"], tag, token,
                   lambda m: [("minOut", data(m))])


def plain(node, tag, stamp):
    """Обычные роутеры PancakeSwap V2 (swapExactTokensForTokens) и V3 (exactInputSingle, fee 100): 100 USDT → WBNB."""
    paid, end = 100 * 10**18, w(stamp + 600)
    v2 = lambda m: "0x38ed1739" + w(paid) + w(m) + w(160) + w(WALLET) + end + w(2) + w(USDT) + w(WBNB)
    v3 = lambda m: "0x414bf389" + w(USDT) + w(WBNB) + w(100) + w(WALLET) + end + w(paid) + w(m) + w(0)
    for name, to, data in (("роутер V2", V2_ROUTER, v2), ("роутер V3", V3_ROUTER, v3)):
        over = {USDT: {"stateDiff": {slot(1, WALLET): "0x" + w(paid), slot(2, WALLET, to): "0x" + w(MAX)}}}
        yield reverts(node, name, {"from": WALLET, "to": to}, over, tag, WBNB, lambda m, d=data: [("минимум", d(m))])


def bnb(node, tag, stamp):
    qty = 10**18
    path = w(2) + w(USDT) + w(WBNB)
    ask = {"to": V2_ROUTER, "data": "0x1f00ca74" + w(qty) + w(64) + path}
    amounts = words("0x" + "0" * 8 + node.ok("eth_call", [ask, tag])[2:])
    paid = int(amounts[2], 16)
    over = {USDT: {"stateDiff": {slot(1, WALLET): "0x" + w(paid), slot(2, WALLET, V2_ROUTER): "0x" + w(MAX)}}}
    swap = "0x38ed1739" + w(paid) + w(qty) + w(160) + w(WALLET) + w(stamp + 600) + path
    done = node.simulate({"from": WALLET, "to": V2_ROUTER, "input": swap}, over, tag)
    if done["status"] != "0x1":
        raise RuntimeError(f"обмен USDT → WBNB: {done}")
    return {"qty_wei": str(qty), "paid_wei": str(paid), "gas_used": int(done["gasUsed"], 16),
            "gas_price_wei": str(int(node.ok("eth_gasPrice", []), 16)), "book_url": BOOK, "book": http(BOOK),
            "symbol_url": SYMBOL, "symbol": http(SYMBOL)}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--rpc", required=True)
    p.add_argument("--out", type=Path, required=True)
    a = p.parse_args()
    node = Node(a.rpc)
    height = int(node.ok("eth_blockNumber", []), 16) - 3
    tag = hex(height)
    head = node.ok("eth_getBlockByNumber", [tag, False])
    stamp = int(head["timestamp"], 16)
    at = {"chain_id": int(node.ok("eth_chainId", []), 16), "block": height, "hash": head["hash"], "timestamp": stamp,
          "observed_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(), "wallet": WALLET}
    cases = [router(node, tag, stamp),
             executor(node, "v5", "executor_v5_bsc_live_2026-11-23", tag, stamp),
             executor(node, "v6", "executor_v6_bsc_live", tag, stamp),
             *plain(node, tag, stamp)]
    coin = bnb(node, tag, stamp)
    if node.ok("eth_getBlockByNumber", [tag, False])["hash"] != head["hash"]:
        raise RuntimeError("сменился хеш закреплённого блока")
    a.out.mkdir(parents=True, exist_ok=True)
    for name, body in (("revert", {**at, "cases": cases}), ("bnb", {**at, **coin})):
        text = json.dumps(body, ensure_ascii=False, indent=1) + "\n"
        (a.out / f"{name}.json").write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
