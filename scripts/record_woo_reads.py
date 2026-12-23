"""Решение 596 (И7): чтения пары WooFi, которые делает pools/load_woo.rs перед сделкой, — по одному запросу, один блок.

Запуск: python3 scripts/record_woo_reads.py --rpc URL --second URL --out FILE
Сеть BSC, пара WBNB / USDT. Только чтение: eth_call (state, paused, wooracle, query в обе стороны лесенки),
eth_getStorageAt (слот реализации). Каждый запрос сразу повторяется на втором узле, ответы обязаны совпасть.
"""
import argparse
import json
import pathlib

from eth_abi import decode

from record_algebra_plugin_fee import Node, data

POOL, ORACLE = "0x5520385bfcf07ec87c4c53a7d8d65595dff69fa4", "0x00021b2c857a8613daec2fd900122833866828a0"
WBNB, USDT = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c", "0x55d398326f99059ff775485246999027b3197955"
SLOT = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"
LADDER = ["100", "1000", "10000"]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--rpc", required=True)
    a.add_argument("--second", required=True)
    a.add_argument("--out", required=True)
    o = a.parse_args()
    one, two = Node(o.rpc, 60), Node(o.second, 60)
    number = int(one.batch([("eth_blockNumber", [])])[0], 16) - 5
    tag, rows = hex(number), []
    heads = [n.batch([("eth_getBlockByNumber", [tag, False])])[0]["hash"] for n in (one, two)]
    call = lambda to, d: ("eth_call", [dict(to=to, input=d), tag])
    query = lambda x, y, v: call(POOL, data("query(address,address,uint256)", [x, y, v]))

    def ask(calls):
        got, other = one.batch(calls), two.batch(calls)
        if got != other or any(isinstance(v, dict) for v in got):
            raise SystemExit(f"узлы разошлись: {got} {other}")
        rows.extend(dict(method=m, params=p, result=v) for (m, p), v in zip(calls, got, strict=True))
        return [decode(["uint256"], bytes.fromhex(v[2:66]))[0] for v in got]

    ask([call(ORACLE, data("state(address)", [WBNB])), call(POOL, data("paused()")), call(POOL, data("wooracle()")),
         ("eth_getStorageAt", [POOL, SLOT, tag])])
    first = ask([query(USDT, WBNB, int(u) * 10**18) for u in LADDER])
    back = ask([query(WBNB, USDT, v) for v in first])
    pathlib.Path(o.out).write_text(json.dumps(dict(chain_id=56, endpoint=o.rpc, second_node=o.second, block=number, tag=tag,
        block_hash=heads[0], second_block_hash=heads[1], pool=POOL, oracle=ORACLE, base=WBNB, quote=USDT, ladder_usd=LADDER,
        quote_in=[str(v) for v in first], base_in=[str(v) for v in back], rpc=rows), indent=1) + "\n")
    print(number, heads[0] == heads[1], first, back)


if __name__ == "__main__":
    main()
