#!/usr/bin/env python3
"""Снимает запись решения 609 (В13) на BSC: продажа через пул, крючок которого забирает долю из менеджера. Из корня:
python3 tools/bsc_record/exit_hook_609.py --rpc URL --out tests/data/exit_tax_609
Исполнитель v6 — записанные «покупка, затем продажа» (код подменён), ключ пула заменён живым: Uniswap V4 (888888f6, доля
ВХОДА) и Infinity CL (2bdb1e29, доля выхода). Пулы найдены по событиям Swap менеджеров с правом менять дельты; минимум 1.
Только чтение: ключей нет, ничего не подписывается; кошелёк условный, один закреплённый блок.
"""
import argparse
import datetime
import json
from pathlib import Path

from buy_bound_591 import MAX, ROOT, USDT, Node, w, words
from exit_tax_609 import SELL
from sell_min_607 import got, run

U = USDT[2:]
POOLS = {
    19: ("888888f6b7570637a0c89c3290d82afdbdca6666", "0b1e6e34965ce6ece8a0d3d8f1143edebb8168cc",
         (U, "888888f6b7570637a0c89c3290d82afdbdca6666", "0", "a", "0b1e6e34965ce6ece8a0d3d8f1143edebb8168cc")),
    20: ("2bdb1e297af5b5f0906c5024a1feac3099f86666", "a4e0c64d8833a8a445af70c6bfd1be3b3ae054db",
         ("2bdb1e297af5b5f0906c5024a1feac3099f86666", U, "a4e0c64d8833a8a445af70c6bfd1be3b3ae054db",
          "a0ffb9c1ce1fe56963b0321b32e7a0302114058b", "64", "3c0cc1"))}
PAID = 10**19


def sale(node, tag, stamp, kind):
    coin, hook, key = POOLS[kind]
    for r in json.loads((ROOT / "tests/data/executor_v6_bsc_live/raw_rpc.json").read_text()):
        if r["method"] != "eth_simulateV1":
            continue
        block = r["params"][0]["blockStateCalls"][0]
        pair = [c for c in block["calls"] if c["input"].startswith(SELL)]
        if len(pair) == 2 and int(words(pair[0]["input"])[8], 16) == kind:
            break
    else:
        raise RuntimeError(f"записи вида {kind} нет")
    old, over = words(pair[1]["input"])[0], block["stateOverrides"]

    def step(call, amount):
        x = [w("0x" + coin) if v == old else v for v in words(call["input"])]
        x[1], x[3], x[4] = w(amount), w(1), w(stamp + 600)
        x[-len(key):] = [k.rjust(64, "0") for k in key]
        return dict(call, input=SELL + "".join(x))

    buy, wallet, executor = step(pair[0], PAID), pair[0]["from"], pair[0]["to"]
    amount = got(run(node, [buy], over, tag)[0], "0x" + coin, wallet)
    approve = {"from": wallet, "to": "0x" + coin, "input": "0x095ea7b3" + w(executor) + w(MAX)}
    sell = step(pair[1], amount)
    answer = run(node, [buy, approve, sell], over, tag)[-1]
    if answer["status"] != "0x1" or not amount:
        raise RuntimeError(f"вид {kind}: {answer}")
    return {"case": f"исполнитель v6, вид {kind}, крючок 0x{hook}", "coin": "0x" + coin, "wallet": wallet,
            "caller": executor, "sold": str(amount), "received": str(got(answer, USDT, wallet)), "calls": [sell],
            "answer": [answer]}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--rpc", required=True)
    p.add_argument("--out", type=Path, required=True)
    a = p.parse_args()
    node = Node(a.rpc)
    tag = hex(int(node.ok("eth_blockNumber", []), 16) - 3)
    head = node.ok("eth_getBlockByNumber", [tag, False])
    rows = [sale(node, tag, int(head["timestamp"], 16), kind) for kind in POOLS]
    if node.ok("eth_getBlockByNumber", [tag, False])["hash"] != head["hash"]:
        raise RuntimeError("сменился хеш закреплённого блока")
    body = {"chain_id": int(node.ok("eth_chainId", []), 16), "node": node.ok("web3_clientVersion", []),
            "block": int(tag, 16), "hash": head["hash"], "timestamp": int(head["timestamp"], 16),
            "observed_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(), "rows": rows}
    (a.out / "hooked.json").write_text(json.dumps(body, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
