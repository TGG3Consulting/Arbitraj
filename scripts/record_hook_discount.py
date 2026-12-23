"""Решение 592 (R-A): пулы V4 / Infinity CL с крючком — где квотер платит БОЛЬШЕ расчёта без крючка (скидка крючка).

Запуск: python3 scripts/record_hook_discount.py --rpc URL --net bsc|base|eth --out FILE [--pages 3]
Только чтение публичного узла, один блок на файл; список пулов — GeckoTerminal. На пул: ключ (PositionManager.poolKeys /
CLPoolManager.poolIdToPoolKey), slot0, ликвидность, официальный квотер на трёх суммах в обе стороны. Расчёт — формула
SwapMath внутри одного диапазона ликвидности (суммы — 1e-6, 1e-5 и 1e-4 запаса; диапазон тиков не читается: на больших
суммах расхождение может быть и от тика — поле above показывает знак по каждой сумме). Флаги обмена крючка: V4 — биты
адреса 7, 6, 3, 2; Infinity — биты параметров 6, 7, 10, 11. Сырые ответы — .raw.json.gz.
"""
import argparse
import gzip
import json
import pathlib
import time
import urllib.request

from eth_abi import decode, encode
from eth_utils import keccak

from record_algebra_plugin_fee import Node

ZERO = "0x" + "00" * 20
KEY4 = "(address,address,uint24,int24,address)"
KEYI = "(address,address,address,address,uint24,bytes32)"
V4 = {"bsc": ("uniswap-v4-bsc", "0x7a4a5c919ae2541aed11041a1aeee68f1287f95b", "0xd13dd3d6e93f276fafc9db9e6bb47c1180aee0c4",
              "0x9f75dd27d6664c475b90e105573e550ff69437b0"),
      "base": ("uniswap-v4-base", "0x7c5f5a4bbd8fd63184577525326123b519429bdc", "0xa3c0c9b65bad0b08107aa264b0f3db444b867a71",
               "0x0d5e0f971ed27fbff6c2837bf31316121532048d"),
      "eth": ("uniswap-v4-ethereum", "0xbd216513d74c8cf14cf4747e6aaa6420ff64ee9e",
              "0x7ffe42c4a5deea5b0fec41c94c136cf115597227", "0x52f0e24d1c21c8a0cb1e5a5dd6198556bd9e1203")}
INF = ("pancakeswap-infinity-clmm", "0xa0ffb9c1ce1fe56963b0321b32e7a0302114058b", "0xd0737c9762912dd34c3271197e362aa736df0926")


def data(sig, args=()):
    body = sig[sig.index("(") + 1:-1]
    types, depth, cur = [], 0, ""
    for ch in body:
        if ch == "," and depth == 0:
            types.append(cur)
            cur = ""
            continue
        depth += (ch == "(") - (ch == ")")
        cur += ch
    return "0x" + (keccak(text=sig)[:4] + encode(types + [cur] if cur else types, list(args))).hex()


def listed(net, dex, pages):
    out = []
    for page in range(1, pages + 1):
        url = f"https://api.geckoterminal.com/api/v2/networks/{net}/dexes/{dex}/pools?page={page}"
        req = urllib.request.Request(url, headers={"accept": "application/json", "user-agent": "rpc-client"})
        for _ in range(6):
            try:
                with urllib.request.urlopen(req, timeout=30) as r:
                    out += [(x["attributes"]["address"], x["attributes"]["name"]) for x in json.load(r)["data"]]
                break
            except Exception:
                time.sleep(12)
        time.sleep(3)
    return out


def swap_out(price, liq, fee, zto, x):
    net = x * (10**6 - fee) // 10**6
    if zto:
        num = liq << 96
        nxt = -(-num * price // (num + net * price))
        return liq * (price - nxt) >> 96
    nxt = price + (net << 96) // liq
    return (((liq << 96) * (nxt - price)) // nxt) // price


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--rpc", required=True)
    a.add_argument("--net", required=True, choices=list(V4))
    a.add_argument("--out", required=True)
    a.add_argument("--pages", type=int, default=3)
    o = a.parse_args()
    n = Node(o.rpc, 4000)
    number = int(n.batch([("eth_blockNumber", [])])[0], 16) - 2
    head = n.batch([("eth_getBlockByNumber", [hex(number), False])])[0]
    at = dict(blockHash=head["hash"], requireCanonical=True)
    call = lambda to, d: ("eth_call", [dict(to=to, data=d), at])
    kinds = [("v4", *V4[o.net])] + ([("infinity_cl", INF[0], INF[1], INF[1], INF[2])] if o.net == "bsc" else [])
    rows = []
    for kind, dex, keys, state, quoter in kinds:
        pools = [p for p in listed(o.net, dex, o.pages) if len(p[0]) == 66]
        asks = []
        for pid, _ in pools:
            raw = bytes.fromhex(pid[2:])
            asks.append(call(keys, data("poolKeys(bytes25)", [raw[:25]]) if kind == "v4" else data("poolIdToPoolKey(bytes32)", [raw])))
            asks.append(call(state, data("getSlot0(bytes32)", [raw])))
            asks.append(call(state, data("getLiquidity(bytes32)", [raw])))
        got = n.batch(asks)
        live = []
        for i, (pid, name) in enumerate(pools):
            k, s, l = got[3 * i:3 * i + 3]
            if not all(isinstance(v, str) for v in (k, s, l)):
                continue
            key = decode([KEY4 if kind == "v4" else KEYI], bytes.fromhex(k[2:]))[0]
            hooks = key[4] if kind == "v4" else key[2]
            price, tick, protocol, lp = decode(["uint160", "int24", "uint24", "uint24"], bytes.fromhex(s[2:]))
            liq, = decode(["uint128"], bytes.fromhex(l[2:]))
            if hooks == ZERO or not liq or not price:
                continue
            bits = int(hooks, 16) if kind == "v4" else int.from_bytes(key[5], "big")
            flags = [bool(bits >> b & 1) for b in ((7, 6, 3, 2) if kind == "v4" else (6, 7, 10, 11))]
            group = "C" if flags[2] or flags[3] else "B" if flags[0] or flags[1] else "A"
            live.append(dict(kind=kind, id=pid, name=name, hooks=hooks, group=group, swap_flags=flags, price=str(price),
                             tick=tick, protocol_fee=protocol, lp_fee=lp, liquidity=str(liq),
                             key=["0x" + x.hex() if isinstance(x, bytes) else x for x in key], cases=[], raw_key=key))
        asks, where = [], []
        for r in live:
            price, liq = int(r["price"]), int(r["liquidity"])
            for zto in (True, False):
                reserve = (liq << 96) // price if zto else liq * price >> 96
                pf = r["protocol_fee"] & 0xFFF if zto else r["protocol_fee"] >> 12
                fee = pf + r["lp_fee"] - pf * r["lp_fee"] // 10**6
                for part in (10**6, 10**5, 10**4):
                    x = reserve // part
                    if not x:
                        continue
                    sig = "quoteExactInputSingle((" + (KEY4 if kind == "v4" else KEYI) + ",bool,uint128,bytes))"
                    asks.append(call(quoter, data(sig, [(r["raw_key"], zto, x, b"")])))
                    where.append((r, dict(zero_for_one=zto, amount=str(x), fee=fee, ours=str(swap_out(price, liq, fee, zto, x)))))
        for (r, c), v in zip(where, n.batch(asks), strict=True):
            if isinstance(v, str):
                c["quoter"] = str(decode(["uint256", "uint256"], bytes.fromhex(v[2:]))[0])
                c["above_pct"] = round((int(c["quoter"]) / max(1, int(c["ours"])) - 1) * 100, 6)
            else:
                c["error"] = v["error"]
            r["cases"].append(c)
        for r in live:
            del r["raw_key"]
        rows += live
    out = pathlib.Path(o.out)
    out.write_text(json.dumps(dict(net=o.net, endpoint=o.rpc, selector=at, block=number, pools=rows), ensure_ascii=False,
                              separators=(",", ":")) + "\n")
    with gzip.GzipFile(out.with_suffix(".raw.json.gz"), "wb", mtime=0) as f:
        f.write(json.dumps(n.raw, ensure_ascii=False, separators=(",", ":")).encode())
    for r in rows:
        print(r["kind"], r["group"], r["name"][:28], r["hooks"][:10], "lp", r["lp_fee"], [c.get("above_pct", "откат") for c in r["cases"]])


if __name__ == "__main__":
    main()
