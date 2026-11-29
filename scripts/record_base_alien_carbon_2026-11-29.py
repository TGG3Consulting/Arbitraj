#!/usr/bin/env python3
"""Alien Base Carbon (alien-carbon-base): шаги pools/carbon.rs market() по парам VIRTUAL и DEGEN (29.11.2026).

Что делает (только чтение eth_call / eth_getStorageAt / eth_getCode): на одном каноническом блоке Base читает
контроллер из профиля (config/first_run_dex.json), его реализацию (слот EIP-1967), version(), pairs(); для каждой пары,
где один токен отвечает symbol() VIRTUAL или DEGEN, — те же проверки, что market(): ID пары = номер в pairs() + 1,
токены в слотах Pairs._pairsStorage (слот 53), version() = 6, pair(), pairTradingFeePPM, strategiesByPairCount,
страницы strategiesByPair по 32, у каждой стратегии владелец, старшие 128 бит ID = ID пары, y <= z, токены, повторы.
Пишет все значения и все расхождения. Узел — секрет BASE_ARCHIVE_RPC (значение не печатается).
Кто вызывает: временный workflow probe, вручную. Итог — JSON (первый аргумент).
"""
import json
import os
import sys
import time
import urllib.request
from pathlib import Path

from eth_abi import decode, encode
from eth_utils import keccak, to_checksum_address

ROOT = Path(__file__).resolve().parents[1]
RPC = os.environ["BASE_ARCHIVE_RPC"]
IMPL_SLOT = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"  # EIP-1967
ORDER = "(uint128,uint128,uint64,uint64)"
STRATEGY = f"(uint256,address,address[2],{ORDER}[2])"


def rpc(method, params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    for attempt in range(6):
        try:
            req = urllib.request.Request(RPC, body, {"content-type": "application/json"})
            with urllib.request.urlopen(req, timeout=60) as r:
                out = json.loads(r.read())
            if "error" in out and out["error"].get("code") == 429:
                time.sleep(3 + attempt * 3)
                continue
            return out
        except Exception:  # noqa: BLE001 — сеть: повтор
            time.sleep(3 + attempt * 3)
    return {"error": {"message": "сеть"}}


def call(to, sig, types, args, out, blk):
    data = "0x" + (keccak(text=sig)[:4] + encode(types, args)).hex()
    r = rpc("eth_call", [{"to": to, "data": data}, blk])
    if "error" in r:
        return {"error": r["error"]}
    try:
        v = decode(out, bytes.fromhex(r["result"][2:]))
    except Exception as e:  # noqa: BLE001
        return {"error": {"message": "не по ABI: " + str(e)}}
    return v[0] if len(v) == 1 else list(v)


def low(a):
    return to_checksum_address(a).lower()


def main():
    profile = next(r["settings"] for r in json.loads((ROOT / "config/first_run_dex.json").read_text())
                   if r["id"] == "alien-carbon-base" and r.get("chain_id") == 8453)
    ctl = profile["dex.factory"]
    number = int(rpc("eth_getBlockByNumber", ["latest", False])["result"]["number"], 16) - 3
    bh = rpc("eth_getBlockByNumber", [hex(number), False])["result"]["hash"]
    blk = {"blockHash": bh}
    out = {"chain_id": int(rpc("eth_chainId", [])["result"], 16), "block": number, "block_hash": bh, "profile": profile}
    impl = "0x" + rpc("eth_getStorageAt", [ctl, IMPL_SLOT, blk])["result"][-40:]
    code = lambda a: "0x" + keccak(bytes.fromhex(rpc("eth_getCode", [a, blk])["result"][2:])).hex()  # noqa: E731
    out["controller.code_hash"] = code(ctl)
    out["implementation"] = impl
    out["implementation.code_hash"] = code(impl)
    out["version"] = call(ctl, "version()", [], [], ["uint16"], blk)
    pairs = call(ctl, "pairs()", [], [], ["address[2][]"], blk)
    out["pairs_count"] = len(pairs)
    sym = {}
    rows = []
    for i, (a, b) in enumerate(pairs):
        a, b = low(a), low(b)
        for t in (a, b):
            if t not in sym:
                s = call(t, "symbol()", [], [], ["string"], blk) if t != "0x" + "ee" * 20 else "ETH"
                sym[t] = s if isinstance(s, str) else None
        if not {sym[a], sym[b]} & {"VIRTUAL", "DEGEN"}:
            continue
        pid = i + 1
        r = {"index": i, "pair_id": pid, "tokens": [a, b], "symbols": [sym[a], sym[b]]}
        miss = []
        base = int.from_bytes(keccak(pid.to_bytes(32, "big") + (53).to_bytes(32, "big")), "big")
        r["slots"] = ["0x" + rpc("eth_getStorageAt", [ctl, hex(base + k), blk])["result"][-40:] for k in (0, 1)]
        if r["slots"] != [a, b]:
            miss.append("слоты Pairs (53) != pairs()[i]")
        if not (int(a, 16) and int(a, 16) < int(b, 16)):
            miss.append("порядок токенов")
        if out["version"] != 6:
            miss.append(f"version {out['version']} != 6")
        p = call(ctl, "pair(address,address)", ["address", "address"], [a, b], ["(uint128,address[2])"], blk)
        r["pair"] = [p[0], [low(x) for x in p[1]]] if isinstance(p, tuple) else p
        if not isinstance(p, tuple) or p[0] != pid or [low(x) for x in p[1]] != [a, b]:
            miss.append("pair() != (id, токены)")
        r["fee_ppm"] = call(ctl, "pairTradingFeePPM(address,address)", ["address", "address"], [a, b], ["uint32"], blk)
        n = call(ctl, "strategiesByPairCount(address,address)", ["address", "address"], [a, b], ["uint256"], blk)
        r["count"] = n
        seen, strategies = set(), []
        for start in range(0, n if isinstance(n, int) else 0, 32):
            end = min(start + 32, n)
            page = call(ctl, "strategiesByPair(address,address,uint256,uint256)", ["address", "address", "uint256", "uint256"],
                        [a, b, start, end], [f"{STRATEGY}[]"], blk)
            if not isinstance(page, (list, tuple)):
                miss.append(f"страница {start}: {page}")
                continue
            if len(page) != end - start:
                miss.append(f"страница {start}: {len(page)} строк вместо {end - start}")
            for sid, owner, toks, orders in page:
                bad = []
                if int(owner, 16) == 0:
                    bad.append("владелец 0")
                if sid >> 128 != pid:
                    bad.append(f"id>>128 = {sid >> 128}")
                if any(o[0] > o[1] for o in orders):
                    bad.append("y > z")
                if sorted(low(t) for t in toks) != [a, b]:
                    bad.append("токены")
                if sid in seen:
                    bad.append("повтор")
                seen.add(sid)
                strategies.append({"id": str(sid), "owner": low(owner), "tokens": [low(t) for t in toks],
                                   "orders": [[str(x) for x in o] for o in orders], "bad": bad})
                if bad:
                    miss.append(f"стратегия {sid}: {bad}")
        r["strategies"] = strategies
        r["mismatch"] = miss
        rows.append(r)
    out["pairs"] = rows
    Path(sys.argv[1]).write_text(json.dumps(out, ensure_ascii=False, indent=1, default=str), encoding="utf-8")
    print(json.dumps({k: out[k] for k in ("block", "implementation", "implementation.code_hash", "version", "pairs_count")}))
    for r in rows:
        print(r["pair_id"], r["symbols"], r["tokens"], "count", r["count"], "fee", r["fee_ppm"], r["mismatch"][:6])


if __name__ == "__main__":
    main()
