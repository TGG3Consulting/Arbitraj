#!/usr/bin/env python3
"""Решение 620 (К14): причина отказа пары V2 («…: K») через код исполнителя — ответ eth_simulateV1 двух узлов на одном блоке.

Запуск: python3 scripts/record_v2_pair_reason.py --net bsc|base|ethereum|arbitrum --rpc URL --rpc2 URL --out ПАПКА
Только чтение. Вызовы — ровно quote/v2_pair_calls.rs build (тест сверяет их побайтно): вход — token0 пары, 1 % его резерва,
комиссия шага — настоящая и на 1 пипс ниже. Код исполнителя — contracts/out/ArbExecutor.bin-runtime (подмена, владелец в слоте 0).
"""
import argparse
import hashlib
import json
import pathlib
import sys

from eth_utils import keccak

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "tools/arbitrum_record"), str(ROOT / "scripts")]
from record_exec_deadline import ask, block_hash  # noqa: E402
from v4live_rpc import ad, enc_execute, sel, w  # noqa: E402

# Пара и её комиссия, пипсы 1e-6: PancakeSwap V2 WBNB-USDT, Uniswap V2 WETH-USDC.
PAIRS = {"bsc": ("0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae", 2500),
         "base": ("0x88a43bbdf9d098eec7bceda4e2494615dfd9bb9c", 3000),
         "ethereum": ("0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc", 3000),
         "arbitrum": ("0xf64dfe17c8b87f012fcf50fbda1d62bfa148366a", 3000)}
MAX = 2 ** 256 - 1


def own(text):
    return "0x" + keccak(text=text)[12:].hex()


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--net", required=True, choices=PAIRS)
    a.add_argument("--rpc", required=True)
    a.add_argument("--rpc2", required=True)
    a.add_argument("--out", required=True)
    a = a.parse_args()
    pair, fee = PAIRS[a.net]
    head = ask(a.rpc, "eth_getBlockByNumber", ["latest", False])
    at = head["number"]
    if block_hash(a.rpc2, head["number"]) != head["hash"]:
        raise SystemExit("узлы видят разные блоки — запись не склеивается")

    def view(sig):
        return ask(a.rpc, "eth_call", [dict(to=pair, data="0x" + sel(sig)), at])

    t0, t1 = ("0x" + view(s)[-40:] for s in ("token0()", "token1()"))
    amount = int(view("getReserves()")[2:66], 16) // 100
    x, owner = own("arb.v2_pair_quote"), own("arb.v2_pair_quote.owner")
    code = "0x" + (ROOT / "contracts/out/ArbExecutor.bin-runtime").read_text().strip().removeprefix("0x")
    over = {x: dict(code=code, state={"0x" + "0" * 64: "0x" + ad(owner)})}
    reserves = "0x" + sel("getReserves()")

    def calls(pips):
        step = dict(kind=0, pool=pair, tokenIn=t0, tokenOut=t1, shareBps=10000, data="0x" + w(pips))
        rows = [(owner, pair, reserves), (pair, t0, "0x" + sel("transfer(address,uint256)") + ad(x) + w(amount)),
                (owner, pair, "0x" + sel("sync()")), (owner, pair, reserves), (owner, t0, "0x" + sel("balanceOf(address)") + ad(x)),
                (owner, x, enc_execute(t0, 0, t1, 1, MAX, [step])), (owner, pair, reserves)]
        return [{"from": f, "to": t, "input": d} for f, t, d in rows]

    cases = []
    for pips in (fee, fee - 1):
        req = [dict(blockStateCalls=[dict(stateOverrides=over, calls=calls(pips))], validation=False), at]
        got = [ask(u, "eth_simulateV1", req)[0]["calls"] for u in (a.rpc, a.rpc2)]
        for one in got:
            for c in one:
                c["logs"] = []
        cases.append(dict(fee_pips=pips, calls=calls(pips), answers=got))
    out = dict(chain=int(ask(a.rpc, "eth_chainId", []), 16), block=int(at, 16), hash=head["hash"], pair=pair, token0=t0, token1=t1,
               amount=str(amount), nodes=[dict(url=u, client=ask(u, "web3_clientVersion", [])) for u in (a.rpc, a.rpc2)],
               code_sha256=hashlib.sha256(bytes.fromhex(code[2:])).hexdigest(), cases=cases)
    path = pathlib.Path(a.out) / f"{a.net}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    print(path, hashlib.sha256(path.read_bytes()).hexdigest())
    for c in cases:
        for n in c["answers"]:
            print(c["fee_pips"], json.dumps({k: v for k, v in n[5].items() if k != "logs"}))


if __name__ == "__main__":
    main()
