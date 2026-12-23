"""Решение 593: чтения pools/base_plugin_v1.rs checked у пулов Thirdfy — те же запросы, что шлёт код, на одном блоке.

Запуск: python3 scripts/record_plugin_swap_fee.py --rpc URL --out FILE
Только чтение публичного узла: eth_getCode, eth_getStorageAt, eth_call, eth_simulateV1; все запросы — по хешу одного блока.
Пишет список rpc [{method, params, result}] (ответы узла как есть) и на пул — цену, ликвидность, fee() и котировку
VirtualQuoter (подмена кода) малой суммой token0 на том же блоке.
"""
import argparse
import hashlib
import json
import pathlib

from eth_abi import decode

from record_algebra_plugin_fee import BEFORE, QUOTER, ROOT, Node, data

SLOT = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"
POOLS = ["0xe3ad77ad97576358741be55ee4a0e6e8f32dac27", "0xffca449a03663c2b3343861db27af2500076322d",
         "0xb1467649433e83a83d94982840d70e83a2847716"]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--rpc", required=True)
    a.add_argument("--out", required=True)
    o = a.parse_args()
    n = Node(o.rpc, 200)
    cfg = next(p["settings"] for p in json.loads((ROOT / "config/first_run_dex.json").read_text()) if p["id"] == "thirdfy")
    factory, registry = cfg["dex.factory"], cfg["dex.plugin_factory"]
    number = int(n.batch([("eth_blockNumber", [])])[0], 16) - 2
    head = n.batch([("eth_getBlockByNumber", [hex(number), False])])[0]
    at = dict(blockHash=head["hash"], requireCanonical=True)
    call = lambda to, d: ("eth_call", [dict(to=to, data=d), at])
    addr = lambda v: "0x" + v[-40:]
    rpc = []

    def ask(calls):
        got = n.batch(calls)
        for (m, p), v in zip(calls, got, strict=True):
            if isinstance(v, dict) and "error" in v:
                raise SystemExit(f"{m}: {v}")
            if not any(r["method"] == m and r["params"] == p for r in rpc):
                rpc.append(dict(method=m, params=p, result=v))
        return got

    ask([("eth_getCode", [factory, at]), ("eth_getStorageAt", [factory, SLOT, at]), ("eth_getCode", [registry, at]),
         ("eth_getStorageAt", [registry, SLOT, at])])
    runtime = "0x" + (ROOT / "contracts/out/VirtualQuoter.bin-runtime").read_text().strip().removeprefix("0x")
    pools = []
    for pool in POOLS:
        v = ask([call(pool, data("factory()")), call(factory, data("defaultPluginFactory()")),
                 call(registry, data("algebraFactory()")), call(factory, data("poolDeployer()")),
                 call(pool, data("token0()")), call(pool, data("token1()")), call(pool, data("plugin()")),
                 call(registry, data("pluginByPool(address)", [pool])), call(pool, data("globalState()"))])
        t0, t1, plugin = addr(v[4]), addr(v[5]), addr(v[6])
        views = [call(factory, data("poolByPair(address,address)", [t0, t1])), call(plugin, data("pool()")),
                 call(plugin, data("incentive()")), call(plugin, data("getCurrentFee()")), call(pool, data("fee()"))]
        sim = ("eth_simulateV1", [{"blockStateCalls": [{"calls": [
            dict(to=pool, data=data("fee()")), dict(to=plugin, data=data("getCurrentFee()")),
            {"from": pool, "to": plugin, "data": data(BEFORE, [pool, pool, True, 0, 0, False, b""])},
            dict(to=pool, data=data("globalState()"))]}], "validation": False}, at])
        got = ask(views + [sim])
        price, liq = int(v[8][2:66], 16), int(n.batch([call(pool, data("liquidity()"))])[0], 16)
        amount = max(liq * 2**96 // price // 10**6, 1000)
        q = n.batch([("eth_call", [dict(to=QUOTER, data=data("quoteExactIn(address,bool,uint256)", [pool, True, amount])), at,
                                   {QUOTER: {"code": runtime}}])])[0]
        used, out = decode(["uint256", "uint256"], bytes.fromhex(q[2:]))
        pools.append(dict(pool=pool, plugin=plugin, price=str(price), liquidity=str(liq), fee_view=int(got[4], 16),
                          quote=dict(amount=str(amount), used=str(used), out=str(out))))
    body = dict(chain_id=8453, endpoint=o.rpc, selector=at, number=number, timestamp=int(head["timestamp"], 16),
                quoter_runtime_sha256=hashlib.sha256(runtime.removeprefix("0x").encode()).hexdigest(), pools=pools, rpc=rpc)
    pathlib.Path(o.out).write_text(json.dumps(body, separators=(",", ":")) + "\n")
    print(number, [(p["pool"][:10], p["fee_view"]) for p in pools], "запросов", n.count)


if __name__ == "__main__":
    main()
