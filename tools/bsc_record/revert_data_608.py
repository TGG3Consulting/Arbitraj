#!/usr/bin/env python3
"""Снимает записи решений 607–609 и 614: проба ПРОДАЖИ через Universal Router на узле, который кладёт откат в error.data.
Из корня: python3 tools/bsc_record/revert_data_608.py --net ethereum --rpc URL --out tests/data/revert_data_608
(--net bsc | ethereum | smars | partial). Случаи: минимум выхода, замер с минимумом 1 (баланс до и после), вышедший срок, Permit2 — срок
разрешения истёк и суммы не хватает. BSC — BELDEX (обычная монета), Ethereum — ETH через WRAP_ETH (Permit2 — на WETH).
smars — монета с настоящим налогом (отражение), пара V2 и V3 WBNB/USDT, узел BSC; partial — монетой взят USDT: 100000 в мелкий
пул V3 LINK/USDT, который берёт не всё (решение 614, М15). У замера обычной монеты — ещё её остатки у
кошелька и первого пула до и после (решение 614, exec/exit_tax.rs). Вызовы второго симулированного блока — ровно те, что шлёт бот (exec/precheck_sim.rs run); монеты и разрешения кошельку даёт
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
SMARS, V2_ROUTER = "0xc0366a104b429f0806bfa98d0008daa9555b2bed", "0x10ed43c718714eb63d5aa57b78b54704e256024e"
LINK = "0xf8a0bf9cf54bb92f17374d9e9a321e6a111a51bd"
STEP = {"bsc": [["pancakeswap_v3", "0xd5d837edc0bebc418662e76b04f6fe942d4c931f"]],
        "smars": [["pancakeswap_v2", "0xfd94e36c1f84dd91df47600697484ba014862c76"]],
        "partial": [["pancakeswap_v3", "0xdf732f8567e53990f30801602d654790758c8ddc"]],
        "ethereum": [["pancakeswap_v3", "0x11b815efb8f581194ae79006d24e0d814b7697f6"]]}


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
        elif net == "partial":
            tx = json.loads((ROOT / "tests/data/bsc_ur_tip/beldex-call.json").read_text())
            self.router, self.permit2, self.usd, self.coin = tx["to"].lower(), PERMIT2, LINK, USDT
            self.amount, self.path = 10**23, USDT[2:] + "002710" + LINK[2:]
            self.over = {USDT: {"stateDiff": {slot(1, WALLET): "0x" + w(self.amount)}}}
            self.ready = []
        elif net == "smars":
            tx = json.loads((ROOT / "tests/data/bsc_ur_tip/beldex-call.json").read_text())
            self.router, self.permit2, self.usd, self.coin = tx["to"].lower(), PERMIT2, USDT, SMARS
            self.over = {WALLET: {"balance": hex(AMOUNT)}}
            path = w(2) + w(WBNB) + w(SMARS)
            self.ready = [call(V2_ROUTER, "0xb6f9de95" + w(1) + w(128) + w(WALLET) + w(stamp + 600) + path, AMOUNT // 10)]
            self.amount = int(self.simulate([call(SMARS, "0x70a08231" + w(WALLET))], self.ready)[1][0]["returnData"], 16)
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
        if self.net == "smars":
            hop = w(2) + w(self.amount) + w(1) + w(160) + w(1) + w(2) + w(SMARS) + w(WBNB)
            last = w(WALLET) + w(1 << 255) + w(low) + w(160) + w(0) + pack(WBNB[2:] + "000064" + USDT[2:])
            steps = [("08", hop), ("00", last), ("0e", w(WALLET) + w(self.usd) + w(check))]
            return dict(call(self.router, execute(steps, end or self.stamp + 600)), value="0x0")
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
        pool = STEP[self.net][0][1]
        reads = [balance] + ([] if wrap else [call(self.coin, "0x70a08231" + w(x)) for x in (WALLET, pool)])
        measured = self.case("замер", [*reads, self.sell(1, 1, wrap=wrap), *reads], full, ok=True)
        out = got(measured["answer"][len(reads)], self.usd, WALLET)
        low = self.case("минимум", [self.sell(out + 1, out + 1, wrap=wrap)], full)
        if self.net in ("smars", "partial"):
            return str(out), [measured, low]
        return str(out), [
            measured,
            low,
            self.case("срок вышел", [self.sell(1, 1, now - 600, wrap=wrap)], full),
            self.case("Permit2: срок истёк", [self.sell(1, 1)], self.ready + self.grants((1 << 160) - 1, now - 100)),
            self.case("Permit2: мало", [self.sell(1, 1)], self.ready + self.grants(self.amount - 1, now + 3600))]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--net", choices=tuple(STEP), required=True)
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
            "coin": side.coin, "usd": side.usd, "pool": STEP[a.net][0], "amount": str(side.amount), "received": received, "cases": cases}
    a.out.mkdir(parents=True, exist_ok=True)
    text = json.dumps(body, ensure_ascii=False, indent=1) + "\n"
    (a.out / f"{a.net}.json").write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
