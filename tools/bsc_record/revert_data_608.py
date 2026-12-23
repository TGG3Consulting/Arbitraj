#!/usr/bin/env python3
"""Снимает записи решений 607–609: проба ПРОДАЖИ через Universal Router на узле, который кладёт откат в error.data.
Из корня: python3 tools/bsc_record/revert_data_608.py --net ethereum --rpc URL --out tests/data/revert_data_608
(--net bsc | ethereum). Случаи: минимум выхода, замер с минимумом 1 (баланс до и после), вышедший срок, Permit2 — срок
разрешения истёк и суммы не хватает. BSC — BELDEX (обычная монета), Ethereum — ETH через WRAP_ETH (Permit2 — на WETH).
Вызовы второго симулированного блока — ровно те, что шлёт бот (exec/precheck_sim.rs run); монеты и разрешения кошельку даёт
первый блок. Только чтение: ключей нет, ничего не подписывается; кошелёк условный, один закреплённый блок.
"""
import argparse
import datetime
import json
from pathlib import Path

from buy_bound_591 import MAX, PERMIT2, ROOT, USDT, WALLET, WBNB, Node, slot, w, words
from sell_min_607 import got, pack

WETH = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"
ETH = {"router": "0x66a9893cc07d91d95644aedd05d03f95e1dba8af", "permit2": "0x000000000022d473030f116ddee9f6b43ac78ba3",
       "usd": "0xdac17f958d2ee523a2206206994597c13d831ec7", "coin": WETH, "path": WETH[2:] + "0001f4"}
AMOUNT = 10**18


def call(to, data, value=0):
    c = {"from": WALLET, "to": to, "input": data}
    return dict(c, value=hex(value)) if value else c


def execute(commands, end):
    """execute(bytes commands, bytes[] inputs, uint256 deadline): [(номер, вход hex)]."""
    items, heads, tails = [pack(d) for _, d in commands], "", ""
    for i in items:
        heads += w(32 * len(items) + len(tails) // 2)
        tails += i
    names = pack("".join(c for c, _ in commands))
    return "0x3593564c" + w(96) + w(96 + len(names) // 2) + w(end) + names + w(len(items)) + heads + tails


class Side:
    """Монета, роутер и первый блок одной сети."""

    def __init__(self, node, net, tag, stamp):
        self.node, self.net, self.tag, self.stamp = node, net, tag, stamp
        if net == "ethereum":
            self.router, self.permit2, self.usd, self.coin = (ETH[k] for k in ("router", "permit2", "usd", "coin"))
            self.path, self.amount = ETH["path"] + self.usd[2:], AMOUNT
            self.over = {WALLET: {"balance": hex(10 * AMOUNT)}}
            self.ready = [call(WETH, "0xd0e30db0", AMOUNT)]
        else:
            tx = json.loads((ROOT / "tests/data/bsc_ur_tip/beldex-call.json").read_text())
            x = [w(WALLET) if v == w(tx["from"]) else v for v in words(tx["input"])]
            x[2], x[21], x[30] = w(stamp + 600), w(1), w(1)
            self.router, self.permit2, self.usd, self.coin = tx["to"].lower(), PERMIT2, USDT, "0x" + x[29][-40:]
            self.path = self.coin[2:] + "0001f4" + WBNB[2:] + "000064" + USDT[2:]
            grant = w((stamp + 3600) << 160 | (1 << 160) - 1)
            self.over = {USDT: {"stateDiff": {slot(1, WALLET): "0x" + x[11], slot(2, WALLET, PERMIT2): "0x" + w(MAX)}},
                         PERMIT2: {"stateDiff": {slot(1, WALLET, USDT, self.router): "0x" + grant}}}
            self.ready = [call(self.router, tx["input"][:10] + "".join(x))]
            self.amount = got(self.simulate([], self.ready)[0][0], self.coin, WALLET)

    def simulate(self, calls, ready):
        blocks = [{"stateOverrides": self.over, "calls": ready}] + ([{"calls": calls}] if calls else [])
        out = [b["calls"] for b in self.node.ok("eth_simulateV1", [{"blockStateCalls": blocks}, self.tag])]
        if any(r["status"] != "0x1" for r in out[0]):
            raise RuntimeError(f"первый блок откатился: {out[0]}")
        return out

    def grants(self, amount, until):
        return [call(self.coin, "0x095ea7b3" + w(self.permit2) + w(MAX)),
                call(self.permit2, "0x87517c45" + w(self.coin) + w(self.router) + w(amount) + w(until))]

    def sell(self, low, check, end=None, wrap=False):
        swap = w(WALLET) + w(self.amount) + w(low) + w(160) + w(0 if wrap else 1) + pack(self.path)
        steps = [("00", swap), ("0e", w(WALLET) + w(self.usd) + w(check))]
        if wrap:
            steps.insert(0, ("0b", w(2) + w(self.amount)))
        # Проба бота шлёт value всегда, без нативной монеты — 0x0 (check/simulate.rs params).
        return dict(call(self.router, execute(steps, end or self.stamp + 600)), value=hex(self.amount if wrap else 0))

    def case(self, name, calls, ready, ok=False):
        answer = self.simulate(calls, ready)[1]
        if (answer[-1]["status"] == "0x1") != ok or any(r["status"] != "0x1" for r in answer[:-1]):
            raise RuntimeError(f"{name}: не тот итог: {answer}")
        return {"case": name, "calls": calls, "answer": answer}

    def cases(self):
        wrap, now = self.net == "ethereum", self.stamp
        full = self.ready + self.grants((1 << 160) - 1, now + 3600)
        balance = call(self.usd, "0x70a08231" + w(WALLET))
        measured = self.case("замер", [balance, self.sell(1, 1, wrap=wrap), balance], full, ok=True)
        out = got(measured["answer"][1], self.usd, WALLET)
        return str(out), [
            measured,
            self.case("минимум", [self.sell(out + 1, out + 1, wrap=wrap)], full),
            self.case("срок вышел", [self.sell(1, 1, now - 600, wrap=wrap)], full),
            self.case("Permit2: срок истёк", [self.sell(1, 1)], self.ready + self.grants((1 << 160) - 1, now - 100)),
            self.case("Permit2: мало", [self.sell(1, 1)], self.ready + self.grants(self.amount - 1, now + 3600))]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--net", choices=("bsc", "ethereum"), required=True)
    p.add_argument("--rpc", required=True)
    p.add_argument("--out", type=Path, required=True)
    a = p.parse_args()
    node = Node(a.rpc)
    tag = hex(int(node.ok("eth_blockNumber", []), 16) - 3)
    head = node.ok("eth_getBlockByNumber", [tag, False])
    side = Side(node, a.net, tag, int(head["timestamp"], 16))
    received, cases = side.cases()
    if node.ok("eth_getBlockByNumber", [tag, False])["hash"] != head["hash"]:
        raise RuntimeError("сменился хеш закреплённого блока")
    body = {"net": a.net, "chain_id": int(node.ok("eth_chainId", []), 16), "node": node.ok("web3_clientVersion", []),
            "block": int(tag, 16), "hash": head["hash"], "timestamp": side.stamp, "wallet": WALLET,
            "observed_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(), "router": side.router,
            "coin": side.coin, "usd": side.usd, "amount": str(side.amount), "received": received, "cases": cases}
    a.out.mkdir(parents=True, exist_ok=True)
    text = json.dumps(body, ensure_ascii=False, indent=1) + "\n"
    (a.out / f"{a.net}.json").write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
