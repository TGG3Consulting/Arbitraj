"""Решения 704, 705: модули EtherVista и Ring на живом блоке Ethereum — размещение и шаг BASIN исполнителя.

eth_simulateV1 на финализированном блоке, всё в одном симулированном блоке: кошелёк размещает модуль (CREATE, код сборки
contracts/out/newfam), у EtherVista вносит запас ETH; подменённый исполнитель (движок v6/v7) одним шагом BASIN = 29 покупает монету
за WETH и продаёт купленное обратно. Отказы: минимум на единицу выше, продажа EtherVista без запаса, чужой запас. Настоящих
транзакций нет. Пишет tests/data/eth_modules_2026-12-27.json. Аргумент — публичный RPC Ethereum с eth_simulateV1.
"""
import json
import pathlib
import sys

import requests
from eth_utils import keccak

ROOT = pathlib.Path(__file__).resolve().parents[1]
CODE = "contracts/out/v7/ArbExecutorV6Engine.bin-runtime"
WETH = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"
RUN = "0x" + keccak(text="arb.v2_pair_quote")[12:].hex()
OWNER = "0x" + keccak(text="arb.v2_pair_quote.owner")[12:].hex()  # кошелёк: владелец исполнителя, размещает модули
E18 = 10**18


def word(v):
    return (int(v, 16) if isinstance(v, str) else v).to_bytes(32, "big").hex()


def sel(text):
    return "0x" + keccak(text=text)[:4].hex()


def created(nonce):
    """Адрес CREATE(кошелёк, nonce): RLP [20 байт, nonce < 128]."""
    n = bytes([nonce]) if nonce else b"\x80"
    body = b"\x94" + bytes.fromhex(OWNER[2:]) + n
    return "0x" + keccak(bytes([0xC0 + len(body)]) + body)[12:].hex()


def execute(tin, tout, module, minimum=1):
    step = [word(29), word(module), word(tin), word(tout), word(10_000), word(0xC0), word(0)]
    head = [word(tin), word(0), word(tout), word(minimum), "f" * 64, word(0xC0), word(1), word(32)]
    return sel("execute(address,uint256,address,uint256,uint256,(uint8,address,address,address,uint16,bytes)[])") + "".join(head + step)


def main(url):
    def rpc(method, params):
        body = requests.post(url, json={"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, timeout=90).json()
        if "result" not in body:
            raise SystemExit(f"{method}: {str(body)[:600]}")
        return body["result"]

    head = rpc("eth_getBlockByNumber", ["finalized", False])
    number = lambda raw, i=0: int.from_bytes(raw[32 * i:32 * i + 32], "big")
    view = lambda to, data: bytes.fromhex(rpc("eth_call", [{"to": to, "data": data}, head["number"]])[2:])
    advice = {r["id"]: r["settings"] for r in json.loads((ROOT / "config/first_run_dex.json").read_text()) if r["chain_id"] == 1}
    code = "0x" + (ROOT / CODE).read_text().strip().removeprefix("0x")
    build = lambda name: json.loads((ROOT / f"contracts/out/newfam/{name}.json").read_text())

    def run(calls):
        state = {RUN: {"code": code, "state": {"0x" + "0" * 64: "0x" + word(OWNER)}}, OWNER: {"balance": hex(1000 * E18)}}
        block = {"stateOverrides": state, "calls": calls}
        return rpc("eth_simulateV1", [{"blockStateCalls": [block], "validation": False}, head["number"]])[0]["calls"]

    own = lambda to, data, value=0: {"from": OWNER, "to": to, "data": data, "value": hex(value)}
    held = lambda token, who: own(token, sel("balanceOf(address)") + word(who))
    ring, vista = advice["ring-exchange-ethereum"], advice["ethervista"]
    pairs = json.loads((ROOT / "tests/data/first_run_dex_2026-11-26/ring_ethereum.json").read_text())
    registry = json.loads((ROOT / "tests/data/first_run_dex_2026-11-26/ethervista_ethereum.json").read_text())["registry"]
    rich = sorted((r for r in registry if WETH in r["tokens"]), key=lambda r: int(r["reserves"][r["tokens"].index(WETH)]), reverse=True)
    jobs = [("RingAdapter", "ring-exchange-ethereum", "ring_few_v5", [ring["dex.factory"], ring["dex.few_factory"]],
             [(p["pool"], p["asset"], 10**16) for p in pairs["pools"]]),
            ("EtherVistaAdapter", "ethervista", "ethervista_v5", [vista["dex.quoter"], OWNER],
             [(r["pool"], next(t for t in r["tokens"] if t != WETH), 5 * 10**16) for r in rich[:6]])]
    deploys, rows = [], []
    for name, dex, kind, args, markets in jobs:
        data = "0x" + build(name)["creation"] + "".join(word(a) for a in args)
        module = created(0)
        made = run([{"from": OWNER, "data": data}])[0]
        if made["status"] != "0x1":
            raise SystemExit(f"{name}: создание {made}")
        deploys.append({"id": dex, "network": "ethereum", "chain_id": 1, "kind": kind, "module": name, "wallet": OWNER, "args": args,
                        "input": data, "code": made["returnData"], "gas_used": int(made["gasUsed"], 16)})
        reserve = 2 * 10**16 if name == "EtherVistaAdapter" else 0
        for pool, token, amount in markets:
            def trade(minimum=1, back=1, fund=reserve):
                calls = [{"from": OWNER, "data": data}]
                if fund:
                    calls.append(own(module, sel("fundReserve()"), fund))
                calls += [own(WETH, sel("deposit()"), amount), own(WETH, sel("transfer(address,uint256)") + word(RUN) + word(amount))]
                state = [own(pool, sel("getReserves()")), held(WETH, pool), held(token, pool)]
                calls += state + [own(RUN, execute(WETH, token, module, minimum)), held(token, OWNER)]
                at = len(calls) - 5
                res = run(calls)
                got = number(bytes.fromhex(res[-1]["returnData"][2:]))
                if minimum != 1 or not got:
                    return res, at, got, None, None
                calls += [own(token, sel("transfer(address,uint256)") + word(RUN) + word(got)), held(token, RUN)] + state
                calls += [own(RUN, execute(token, WETH, module, back)), held(WETH, OWNER)]
                calls += [held(WETH, module), held(token, module)]
                if fund:
                    calls += [own(module, sel("feeReserve()"))]
                return run(calls), at, got, len(calls) - (5 if fund else 4) - 4, calls

            res, at, got, tail, calls = trade()
            num = lambda r, i=0: number(bytes.fromhex(r["returnData"][2:]), i)
            why = lambda r: (r.get("error") or {}).get("message")
            row = {"dex": dex, "module": module, "pool": pool, "token": token, "amount": str(amount), "reserve": str(reserve),
                   "buy": {"calldata": execute(WETH, token, module), "status": res[at + 3]["status"], "error": why(res[at + 3]),
                           "reserves": [str(num(res[at], i)) for i in (0, 1)], "held_weth": str(num(res[at + 1])),
                           "held_token": str(num(res[at + 2])), "received": str(got), "gas": int(res[at + 3]["gasUsed"], 16)}}
            if name == "EtherVistaAdapter":
                fee = lambda side: number(view(vista["dex.quoter"], sel("usdcToEth(uint256)") + word(number(view(pool, sel(side))))))
                row["fees"] = [str(fee("buyTotalFee()")), str(fee("sellTotalFee()"))]
            if tail is not None:
                i = next(k for k in range(at + 5, len(calls)) if calls[k]["to"] == pool)
                s = res[i:]
                row["sell"] = {"calldata": execute(token, WETH, module), "input": str(num(res[i - 1])), "status": s[3]["status"], "error": why(s[3]),
                               "reserves": [str(num(s[0], k)) for k in (0, 1)], "held_weth": str(num(s[1])), "held_token": str(num(s[2])),
                               "received": str(num(s[4])), "gas": int(s[3]["gasUsed"], 16)}
                row["left"] = {"weth": str(num(s[5])), "token": str(num(s[6]))}
                if reserve:
                    row["left"]["reserve"] = str(num(s[7]))
                high, k, *_ = trade(minimum=got + 1)
                row["above_minimum"] = {"status": high[k + 3]["status"], "error": why(high[k + 3])}
                if reserve:
                    bare, k, _, t, c = trade(fund=0)
                    j = next(n for n in range(k + 5, len(c)) if c[n]["to"] == pool)
                    row["without_reserve"] = {"status": bare[j + 3]["status"], "error": why(bare[j + 3])}
            rows.append(row)
            print(name, pool, row["buy"]["status"], row["buy"]["error"], row.get("sell", {}).get("status"), row.get("sell", {}).get("error"),
                  row.get("left"), row.get("above_minimum"), row.get("without_reserve"))
    out = {"chain_id": 1, "block": int(head["number"], 16), "hash": head["hash"], "executor_code": CODE, "deploys": deploys, "rows": rows}
    (ROOT / "tests/data/eth_modules_2026-12-27.json").write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")


if __name__ == "__main__":
    main(sys.argv[1])
