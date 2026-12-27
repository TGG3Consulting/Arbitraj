"""Решения 699, 707: шаг V2 принятого исполнителя (движок v6/v7) на живых парах DeltaSwap Ethereum, Base и Arbitrum.

eth_simulateV1 на финализированном блоке: пара переводит вход подменённому исполнителю, sync, execute одним шагом V2 (kind 0).
Комиссия пары (0,3 %) — обмен проходит; на 1 пипс меньше — пара откатывает «DeltaSwap: K». Настоящих транзакций нет.
Пишет tests/data/deltaswap_step_2026-12-27.json (Ethereum) или deltaswap_step_<сеть>_2026-12-27.json. Аргументы — публичный RPC с
eth_simulateV1 и сеть: ethereum (по умолчанию), base, arbitrum. Строка с отказом перевода монеты записывается как есть.
"""
import json
import pathlib
import sys
import time

import requests
from eth_utils import keccak

ROOT = pathlib.Path(__file__).resolve().parents[1]
NETS = {"ethereum": (1, "0x5fbe219e88f6c6f214ce6f5b1fcaa0294f31ae1b"), "base": (8453, "0x9a9a171c69cc811dc6b59bb2f9990e34a22fc971"),
        "arbitrum": (42161, "0xcb85e1222f715a81b8edaeb73b28182fa37cffa8")}
CODE = "contracts/out/v7/ArbExecutorV6Engine.bin-runtime"
RUN = "0x" + keccak(text="arb.v2_pair_quote")[12:].hex()
OWNER = "0x" + keccak(text="arb.v2_pair_quote.owner")[12:].hex()


def word(v):
    return (int(v, 16) if isinstance(v, str) else v).to_bytes(32, "big").hex()


def execute(tin, tout, pool, fee):
    step = [word(0), word(pool), word(tin), word(tout), word(10_000), word(0xC0), word(32), word(fee)]
    head = [word(tin), word(0), word(tout), word(1), "f" * 64, word(0xC0), word(1), word(32)]
    selector = keccak(text="execute(address,uint256,address,uint256,uint256,(uint8,address,address,address,uint16,bytes)[])")
    return "0x" + selector[:4].hex() + "".join(head + step)


def main(url, net="ethereum"):
    chain, FACTORY = NETS[net]
    def rpc(method, params):
        for n in range(8):
            got = requests.post(url, json={"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, timeout=60)
            body = got.json() if got.status_code == 200 else {"error": got.status_code}
            if "result" in body:
                return body["result"]
            time.sleep(1 + n)
        raise SystemExit(f"{method}: {body}")

    head = rpc("eth_getBlockByNumber", ["finalized" if chain == 1 else "latest", False])
    sel = lambda s: "0x" + keccak(text=s)[:4].hex()

    def view(to, data):
        return bytes.fromhex(rpc("eth_call", [{"to": to, "data": data}, head["number"]])[2:])

    number = lambda raw, i=0: int.from_bytes(raw[32 * i:32 * i + 32], "big")
    addr = lambda raw: "0x" + raw[12:32].hex()
    code = "0x" + (ROOT / CODE).read_text().strip().removeprefix("0x")
    rows = []
    for i in range(number(view(FACTORY, sel("allPairsLength()")))):
        pair = addr(view(FACTORY, sel("allPairs(uint256)") + word(i)))
        tokens = [addr(view(pair, sel(f"token{k}()"))) for k in (0, 1)]
        held = view(pair, sel("getReserves()"))
        if min(number(held, 0), number(held, 1)) < 10**6:
            continue
        fees = view(FACTORY, sel("dsFeeInfo()"))
        ema = [str(number(view(pair, sel("getLiquidityEMA()")), k)) for k in (0, 1)]
        trade = [str(number(view(pair, sel("getTradeLiquidityEMAParams()")), k)) for k in (0, 1, 2)]
        for zero in (True, False):
            tin, tout = tokens if zero else tokens[::-1]
            amount = number(held, 0 if zero else 1) // 1000
            cases = []
            for fee in (3000, 2999, 0):
                data = execute(tin, tout, pair, fee)
                calls = [
                    {"from": pair, "to": tin, "data": sel("transfer(address,uint256)") + word(RUN) + word(amount)},
                    {"from": OWNER, "to": pair, "data": sel("sync()")},
                    {"from": OWNER, "to": pair, "data": sel("getReserves()")},
                    {"from": OWNER, "to": tin, "data": sel("balanceOf(address)") + word(RUN)},
                    {"from": OWNER, "to": RUN, "data": data},
                    {"from": OWNER, "to": pair, "data": sel("getReserves()")},
                    {"from": OWNER, "to": tout, "data": sel("balanceOf(address)") + word(OWNER)},
                ]
                state = {RUN: {"code": code, "state": {"0x" + "0" * 64: "0x" + word(OWNER)}}}
                block = {"stateOverrides": state, "calls": calls}
                res = rpc("eth_simulateV1", [{"blockStateCalls": [block], "validation": False}, head["number"]])[0]["calls"]
                get = lambda n: bytes.fromhex(res[n]["returnData"][2:])
                cases.append({
                    "fee": fee, "calldata": data, "status": res[4]["status"], "gas": int(res[4]["gasUsed"], 16),
                    "error": (res[4].get("error") or {}).get("message"),
                    "reserves": [str(number(get(2), 0)), str(number(get(2), 1))],
                    "input": str(number(get(3))), "received": str(number(get(6))),
                    "after": [str(number(get(5), 0)), str(number(get(5), 1))],
                })
            rows.append({"pool": pair, "tokens": tokens, "zero_for_one": zero, "amount": str(amount),
                         "ds_fee_info": [number(fees, 0), number(fees, 1)], "liquidity_ema": ema, "trade_ema": trade, "cases": cases})
    out = {"chain_id": chain, "block": int(head["number"], 16), "hash": head["hash"], "factory": FACTORY, "executor_code": CODE,
           "executor_keccak256": "0x" + keccak(hexstr=code).hex(), "executor": RUN, "owner": OWNER, "rows": rows}
    (ROOT / f"tests/data/deltaswap_step_{'' if chain == 1 else net + '_'}2026-12-27.json").write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    for r in rows:
        print(r["pool"], r["zero_for_one"], [(c["fee"], c["status"], c["received"], c["error"]) for c in r["cases"]])


if __name__ == "__main__":
    main(*sys.argv[1:3])
