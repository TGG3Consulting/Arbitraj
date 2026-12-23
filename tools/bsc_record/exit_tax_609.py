#!/usr/bin/env python3
"""Снимает запись решения 609 на BSC: успешная ПРОДАЖА с минимумом 1 и её события — по ним бот меряет налог. Из корня:
python3 tools/bsc_record/exit_tax_609.py --rpc URL --out tests/data/exit_tax_609 --v7 ПАПКА_ЗАПИСИ_V7
SMARS (настоящий налог 10 %, отражение) — Universal Router PancakeSwap, пара V2 SMARS/WBNB, затем V3 WBNB/USDT; тот же
обмен с суммой, которую пара отдала бы без налога (getAmountsOut роутера), — для выхода модели. Исполнители v5, v6, v7 —
записанные «покупка, затем продажа» через Uniswap V4 и Infinity CL. Только чтение: ключей нет, ничего не
подписывается; кошелёк условный, один закреплённый блок.
"""
import argparse
import datetime
import gzip
import json
from pathlib import Path

from buy_bound_591 import MAX, PERMIT2, ROOT, USDT, WALLET, WBNB, Node, w, words
from revert_data_608 import call, execute
from sell_min_607 import got, pack, run

SMARS = "0xc0366a104b429f0806bfa98d0008daa9555b2bed"
V2_ROUTER = "0x10ed43c718714eb63d5aa57b78b54704e256024e"
SELL, V4, CL = "0x4bb8ce75", 19, 20


def simulate(node, tag, over, ready, calls):
    blocks = [{"stateOverrides": over, "calls": ready}, {"calls": calls}]
    out = [b["calls"] for b in node.ok("eth_simulateV1", [{"blockStateCalls": blocks}, tag])]
    for r in out[0] + out[1]:
        if r["status"] != "0x1":
            raise RuntimeError(f"откат: {r}")
    return out


def smars(node, tag, stamp, router):
    path = w(2) + w(WBNB) + w(SMARS)
    buy = call(V2_ROUTER, "0xb6f9de95" + w(1) + w(128) + w(WALLET) + w(stamp + 600) + path, 10**17)
    over = {WALLET: {"balance": hex(10**18)}}
    held = call(SMARS, "0x70a08231" + w(WALLET))
    amount = int(simulate(node, tag, over, [buy], [held])[1][0]["returnData"], 16)
    ready = [buy, call(SMARS, "0x095ea7b3" + w(PERMIT2) + w(MAX)),
             call(PERMIT2, "0x87517c45" + w(SMARS) + w(router) + w((1 << 160) - 1) + w(stamp + 3600))]
    hop = w(2) + w(amount) + w(1) + w(160) + w(1) + w(2) + w(SMARS) + w(WBNB)
    out = w(WALLET) + w(1 << 255) + w(1) + w(160) + w(0) + pack(WBNB[2:] + "000064" + USDT[2:])
    sell = call(router, execute([("08", hop), ("00", out), ("0e", w(WALLET) + w(USDT) + w(1))], stamp + 600))
    quote = call(V2_ROUTER, "0xd06ca61f" + w(amount) + w(64) + w(2) + w(SMARS) + w(WBNB))
    untaxed, sale = simulate(node, tag, over, ready, [quote, sell])[1]
    return {"case": "SMARS: Universal Router V2", "coin": SMARS, "wallet": WALLET, "caller": router, "sold": str(amount),
            "received": str(got(sale, USDT, WALLET)), "untaxed_wbnb": str(int(untaxed["returnData"][-64:], 16)),
            "calls": [sell], "answer": [sale]}


def executor(node, version, folder, tag, stamp, kind):
    plain, packed = folder / "raw_rpc.json", folder / "raw_rpc.json.gz"
    for r in json.loads(plain.read_bytes() if plain.exists() else gzip.decompress(packed.read_bytes())):
        if r["method"] != "eth_simulateV1":
            continue
        block = r["params"][0]["blockStateCalls"][0]
        steps = [i for i, c in enumerate(block["calls"]) if c["input"].startswith(SELL)]
        used = [words(block["calls"][i]["input"]) for i in steps]
        if len(used) == 2 and used[0][:3:2] == used[1][2::-2] and int(used[0][8], 16) == kind:
            break
    else:
        raise RuntimeError(f"{version}: записи вида {kind} нет")
    calls = [dict(c) for c in block["calls"][:steps[1] + 1]]

    def put(i, **at):
        x = words(calls[i]["input"])
        for k, v in at.items():
            x[int(k[1:])] = w(v)
        calls[i]["input"] = calls[i]["input"][:10] + "".join(x)

    for i in steps:
        put(i, _3=1, _4=stamp + 600)
    over, last = block["stateOverrides"], calls[steps[1]]
    coin = "0x" + words(last["input"])[0][-40:]
    amount = got(run(node, calls[:steps[0] + 1], over, tag)[-1], coin, last["from"])
    put(steps[1], _1=amount)
    sale = run(node, calls, over, tag)[-1]
    if sale["status"] != "0x1":
        raise RuntimeError(f"{version}, вид {kind}: {sale}")
    x = words(last["input"])
    return {"case": f"исполнитель {version}, вид {kind}", "coin": coin, "wallet": last["from"], "caller": last["to"],
            "sold": str(amount), "received": str(got(sale, USDT, last["from"])), "pool": "0x" + x[9][-40:],
            "calls": [last], "answer": [sale]}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--rpc", required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--v7", type=Path, required=True)
    a = p.parse_args()
    node, data = Node(a.rpc), ROOT / "tests/data"
    tag = hex(int(node.ok("eth_blockNumber", []), 16) - 3)
    head = node.ok("eth_getBlockByNumber", [tag, False])
    stamp = int(head["timestamp"], 16)
    router = json.loads((data / "bsc_ur_tip/beldex-call.json").read_text())["to"].lower()
    rows = [smars(node, tag, stamp, router)]
    for version, folder in (("v5", data / "executor_v5_bsc_live_2026-11-23"), ("v6", data / "executor_v6_bsc_live"),
                            ("v7", a.v7)):
        rows += [executor(node, version, folder, tag, stamp, kind) for kind in (V4, CL)]
    if node.ok("eth_getBlockByNumber", [tag, False])["hash"] != head["hash"]:
        raise RuntimeError("сменился хеш закреплённого блока")
    body = {"chain_id": int(node.ok("eth_chainId", []), 16), "node": node.ok("web3_clientVersion", []),
            "block": int(tag, 16), "hash": head["hash"], "timestamp": stamp,
            "observed_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(), "rows": rows}
    a.out.mkdir(parents=True, exist_ok=True)
    (a.out / "sales.json").write_text(json.dumps(body, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
