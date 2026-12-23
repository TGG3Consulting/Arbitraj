#!/usr/bin/env python3
"""Снимает запись решения 607 на BSC: откат ПРОДАЖИ по минимуму выхода — ответы eth_simulateV1 дословно. Из корня:
python3 tools/bsc_record/sell_min_607.py --rpc URL --out tests/data/exit_min_607 [--v7 ПАПКА_ЗАПИСИ_V7]
Universal Router: в одном симулированном блоке покупка BELDEX, разрешения и продажа всего купленного (минимум шага, проверка
баланса; срок вышел — для сравнения). Исполнители: записанные «покупка, затем продажа». Минимум = получено + 1.
Только чтение: ключей нет, ничего не подписывается и не отправляется; кошелёк условный, один закреплённый блок.
"""
import argparse
import datetime
import gzip
import json
from pathlib import Path

from buy_bound_591 import MAX, PERMIT2, ROOT, USDT, WALLET, WBNB, Node, slot, w, words


def run(node, calls, over, tag):
    body = {"blockStateCalls": [{"stateOverrides": over, "calls": calls}]}
    return node.ok("eth_simulateV1", [body, tag])[0]["calls"]


def got(result, token, wallet):
    return sum(int(x["data"], 16) for x in result["logs"] if x["address"] == token
               and x["topics"][0].startswith("0xddf252ad") and x["topics"][2][2:] == w(wallet))


def good(results, name):
    if any(r["status"] != "0x1" for r in results):
        raise RuntimeError(f"{name}: шаг откатился: {results}")
    return results


def failed(node, name, calls, over, tag, minimum):
    *before, last = run(node, calls, over, tag)
    good(before, name)
    if last["status"] != "0x0":
        raise RuntimeError(f"{name}: отката нет")
    return {"case": name, "min_out": str(minimum), "simulate": last}


def pack(data):
    size = len(data) // 2
    return w(size) + data + "0" * (-len(data) % 64)


def sell_call(router, token, amount, low, check, end):
    """execute: V3_SWAP_EXACT_IN монета → WBNB (0.05 %) → USDT (0.01 %) и BALANCE_CHECK_ERC20."""
    path = token[2:] + "0001f4" + WBNB[2:] + "000064" + USDT[2:]
    swap = w(WALLET) + w(amount) + w(low) + w(160) + w(1) + pack(path)
    checked = w(WALLET) + w(USDT) + w(check)
    first, second = pack(swap), pack(checked)
    inputs = w(2) + w(64) + w(64 + len(first) // 2) + first + second
    commands = pack("000e")
    data = "0x3593564c" + w(96) + w(96 + len(commands) // 2) + w(end) + commands + inputs
    return {"from": WALLET, "to": router, "input": data}


def router(node, tag, stamp):
    tx = json.loads((ROOT / "tests/data/bsc_ur_tip/beldex-call.json").read_text())
    x = [w(WALLET) if v == w(tx["from"]) else v for v in words(tx["input"])]
    x[2], x[21], x[30] = w(stamp + 600), w(1), w(1)
    to, token, paid = tx["to"].lower(), "0x" + x[29][-40:], int(x[11], 16)
    grant = w((stamp + 3600) << 160 | (1 << 160) - 1)
    over = {USDT: {"stateDiff": {slot(1, WALLET): "0x" + w(paid), slot(2, WALLET, PERMIT2): "0x" + w(MAX)}},
            PERMIT2: {"stateDiff": {slot(1, WALLET, USDT, to): "0x" + grant}}}
    buy = {"from": WALLET, "to": to, "input": tx["input"][:10] + "".join(x)}
    coins = got(good(run(node, [buy], over, tag), "покупка")[0], token, WALLET)
    ready = [buy, {"from": WALLET, "to": token, "input": "0x095ea7b3" + w(PERMIT2) + w(MAX)},
             {"from": WALLET, "to": PERMIT2,
              "input": "0x87517c45" + w(token) + w(to) + w((1 << 160) - 1) + w(stamp + 3600)}]
    sell = lambda low, check, end=stamp + 600: [*ready, sell_call(to, token, coins, low, check, end)]
    out = got(good(run(node, sell(1, 1), over, tag), "продажа")[-1], USDT, WALLET)
    return [failed(node, "Universal Router: минимум шага", sell(out + 1, 1), over, tag, out + 1),
            failed(node, "Universal Router: проверка баланса", sell(1, out + 1), over, tag, out + 1),
            failed(node, "Universal Router: срок вышел", sell(1, 1, stamp - 600), over, tag, 1)]


def executor(node, version, folder, tag, stamp):
    plain, packed = folder / "raw_rpc.json", folder / "raw_rpc.json.gz"
    for r in json.loads(plain.read_bytes() if plain.exists() else gzip.decompress(packed.read_bytes())):
        if r["method"] != "eth_simulateV1":
            continue
        block = r["params"][0]["blockStateCalls"][0]
        steps = [i for i, c in enumerate(block["calls"]) if c["input"].startswith("0x4bb8ce75")]
        used = [words(block["calls"][i]["input"]) for i in steps]
        if len(used) == 2 and used[0][:3:2] == used[1][2::-2]:
            break
    else:
        raise RuntimeError(f"{version}: записи «покупка и продажа» нет")
    calls = [dict(c) for c in block["calls"][:steps[1] + 1]]

    def put(i, **at):
        x = words(calls[i]["input"])
        for k, v in at.items():
            x[int(k[1:])] = w(v)
        calls[i]["input"] = calls[i]["input"][:10] + "".join(x)

    for i in steps:
        put(i, _3=1, _4=stamp + 600)
    over, wallet = block["stateOverrides"], calls[steps[1]]["from"]
    coin = "0x" + words(calls[steps[1]]["input"])[0][-40:]
    bought = got(run(node, calls[:1], over, tag)[0], coin, wallet)
    put(steps[1], _1=bought)
    out = got(good(run(node, calls, over, tag), version)[-1], USDT, wallet)
    put(steps[1], _3=out + 1)
    return failed(node, f"исполнитель {version}: minOut", calls, over, tag, out + 1)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--rpc", required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--v7", type=Path, default=ROOT / "tests/data/executor_v7_bsc_live_2026-12-23")
    a = p.parse_args()
    node, data = Node(a.rpc), ROOT / "tests/data"
    tag = hex(int(node.ok("eth_blockNumber", []), 16) - 3)
    head = node.ok("eth_getBlockByNumber", [tag, False])
    stamp = int(head["timestamp"], 16)
    rows = router(node, tag, stamp)
    for version, folder in (("v5", data / "executor_v5_bsc_live_2026-11-23"), ("v6", data / "executor_v6_bsc_live"),
                            ("v7", a.v7)):
        rows.append(executor(node, version, folder, tag, stamp))
    if node.ok("eth_getBlockByNumber", [tag, False])["hash"] != head["hash"]:
        raise RuntimeError("сменился хеш закреплённого блока")
    body = {"chain_id": int(node.ok("eth_chainId", []), 16), "block": int(tag, 16), "hash": head["hash"],
            "timestamp": stamp, "observed_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "wallet": WALLET, "rows": rows}
    a.out.mkdir(parents=True, exist_ok=True)
    text = json.dumps(body, ensure_ascii=False, indent=1) + "\n"
    (a.out / "revert.json").write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
