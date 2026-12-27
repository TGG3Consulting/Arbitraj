"""Решение 706: шаг ELASTIC (kind 8) принятого исполнителя (движок v6/v7) на пулах KyberSwap Elastic Legacy (v1) Arbitrum.

eth_simulateV1 на одном блоке: держатель переводит вход подменённому исполнителю, execute одним шагом; рядом — ответ QuoterV2 v1
на ту же сумму и состояние. Настоящих транзакций нет. Пишет tests/data/elastic_v1_step_2026-12-27.json.
Аргумент — публичный RPC Arbitrum One с eth_simulateV1.
"""
import json
import pathlib
import sys
import time

import requests
from eth_utils import keccak

ROOT = pathlib.Path(__file__).resolve().parents[1]
QUOTER = "0x0d125c15d54ca1f8a813c74a81aee34ebb508c1f"
FACTORY = "0x5f1dddbf348ac2fbe22a163e30f99f9ece3dd50a"
CODE = "contracts/out/v7/ArbExecutorV6Engine.bin-runtime"
FOUND = "tests/data/arbitrum_kyber_elastic_legacy_2026-12-23/discover.json"
RUN = "0x" + keccak(text="arb.v2_pair_quote")[12:].hex()
OWNER = "0x" + keccak(text="arb.v2_pair_quote.owner")[12:].hex()


def word(v):
    return (int(v, 16) if isinstance(v, str) else v).to_bytes(32, "big").hex()


def sel(text):
    return "0x" + keccak(text=text)[:4].hex()


def execute(tin, tout, pool):
    step = [word(8), word(pool), word(tin), word(tout), word(10_000), word(0xC0), word(0)]
    head = [word(tin), word(0), word(tout), word(1), "f" * 64, word(0xC0), word(1), word(32)]
    return sel("execute(address,uint256,address,uint256,uint256,(uint8,address,address,address,uint16,bytes)[])") + "".join(head + step)


def main(url):
    def rpc(method, params):
        for _ in range(8):  # публичный узел ограничивает частоту
            body = requests.post(url, json={"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, timeout=60).json()
            if "result" in body:
                return body["result"]
            time.sleep(2)
        raise RuntimeError(f"{method}: {body}")

    head = rpc("eth_getBlockByNumber", ["latest", False])
    code = "0x" + (ROOT / CODE).read_text().strip().removeprefix("0x")
    number = lambda raw, i=0: int.from_bytes(raw[32 * i:32 * i + 32], "big")

    def view(to, data):
        return bytes.fromhex(rpc("eth_call", [{"to": to, "data": data}, head["number"]])[2:])

    rows, skipped = [], []
    for p in json.loads((ROOT / FOUND).read_text())["found"]:
        t0, t1 = sorted([p["token_a"], p["token_b"]], key=lambda a: int(a, 16))
        for tin, tout in [(t0, t1), (t1, t0)]:
            held = number(view(tin, sel("balanceOf(address)") + word(p["pool"])))
            amount = held // 1000
            if amount < 1000:
                skipped.append([p["pool"], tin, "на пуле нет монеты входа"])
                continue
            quote = sel("quoteExactInputSingle((address,address,uint256,uint24,uint160))") + "".join(
                word(v) for v in (tin, tout, amount, p["fee"], 0))
            data = execute(tin, tout, p["pool"])
            calls = [
                {"from": OWNER, "to": QUOTER, "data": quote},
                {"from": p["pool"], "to": tin, "data": sel("transfer(address,uint256)") + word(RUN) + word(amount)},
                {"from": OWNER, "to": tin, "data": sel("balanceOf(address)") + word(RUN)},
                {"from": OWNER, "to": RUN, "data": data},
                {"from": OWNER, "to": tout, "data": sel("balanceOf(address)") + word(OWNER)},
                {"from": OWNER, "to": tin, "data": sel("balanceOf(address)") + word(RUN)},
                {"from": OWNER, "to": tin, "data": sel("balanceOf(address)") + word(OWNER)},
            ]
            state = {RUN: {"code": code, "state": {"0x" + "0" * 64: "0x" + word(OWNER)}}}
            res = rpc("eth_simulateV1", [{"blockStateCalls": [{"stateOverrides": state, "calls": calls}], "validation": False}, head["number"]])[0]["calls"]
            get = lambda n, i=0: number(bytes.fromhex(res[n]["returnData"][2:]), i)
            if res[0]["status"] != "0x1" or get(0, 0) != amount or get(0, 1) == 0:
                skipped.append([p["pool"], tin, "квотер: " + str((res[0].get("error") or {}).get("message") or "обмен не целиком")])
                continue
            rows.append({"pool": p["pool"], "fee": p["fee"], "token_in": tin, "token_out": tout, "amount": str(amount),
                         "input": str(get(2)), "quoter": str(get(0, 1)), "calldata": data, "status": res[3]["status"],
                         "error": (res[3].get("error") or {}).get("message"), "received": str(get(4)),
                         "left": [str(get(5)), str(get(6))], "gas": int(res[3]["gasUsed"], 16)})
    out = {"chain_id": 42161, "block": int(head["number"], 16), "hash": head["hash"], "factory": FACTORY, "quoter": QUOTER,
           "executor_code": CODE, "executor_keccak256": "0x" + keccak(hexstr=code).hex(), "rows": rows, "skipped": skipped}
    (ROOT / "tests/data/elastic_v1_step_2026-12-27.json").write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    print(len(rows), "обменов,", len(skipped), "пропущено")
    for r in rows:
        print(r["pool"], r["token_in"][:8], r["status"], r["received"] == r["quoter"], r["quoter"], r["error"])


if __name__ == "__main__":
    main(sys.argv[1])
