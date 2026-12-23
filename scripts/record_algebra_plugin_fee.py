"""Решение 593 (R-B): комиссия обмена Algebra Integral — fee() пула против ответа beforeSwap плагина и против обмена.

Запуск: python3 scripts/record_algebra_plugin_fee.py --rpc URL --net bsc|base --out FILE [--gap 660] [--blocks 3]
Только чтение публичного узла: eth_call, eth_getCode, eth_simulateV1; пулы — из списка GeckoTerminal (по виду DEX, до 10:
сначала торгуемые, не меньше 3 простаивающих — ноль обменов за час). Три блока с разносом ≥ 10 минут, пулы те же; внутри
блока все чтения — по его хешу. На пул: globalState, fee(), plugin(), ликвидность, соседние тики; beforeSwap от имени пула
в обе стороны (3 отправителя × 2 суммы); VirtualQuoter (contracts/out, подмена кода) в обе стороны на 2 суммах; у ответа с
overrideFee = 0 (или без него — Integral 1.0) — eth_simulateV1 [beforeSwap, globalState] с тем же отправителем и суммой. Сырые ответы — рядом, .raw.json.gz.
"""
import argparse
import gzip
import hashlib
import json
import pathlib
import time
import urllib.request

from eth_abi import decode, encode
from eth_utils import keccak

ROOT = pathlib.Path(__file__).resolve().parents[1]
DEXES = {"bsc": ["thena-v3", "dexswap-bsc"],
         "base": ["hydrex-integral", "henjin", "kim-v4-base", "thirdfy", "treble-v4", "treble-spot", "quickswap-v4-base"]}
QUOTER = "0x" + "c7" * 20
SENDERS = ["0x" + "a1" * 20, "0x" + "b2" * 20]
BEFORE = "beforeSwap(address,address,bool,int256,uint160,bool,bytes)"
STATE = ["uint160", "int24", "uint16", "uint8", "uint16", "bool"]
VIEWS = {"globalState()": STATE, "fee()": ["uint16"], "plugin()": ["address"], "liquidity()": ["uint128"],
         "prevTickGlobal()": ["int24"], "nextTickGlobal()": ["int24"], "token0()": ["address"], "token1()": ["address"]}


def data(sig, args=()):
    types = [t for t in sig[sig.index("(") + 1:-1].split(",") if t]
    return "0x" + (keccak(text=sig)[:4] + encode(types, list(args))).hex()


class Node:
    def __init__(self, url, cap):
        self.url, self.cap, self.count, self.raw = url, cap, 0, []

    def batch(self, calls):
        """Пачка [(метод, параметры)] → список результатов или исключений-текстов."""
        out = []
        for i in range(0, len(calls), 40):
            part = calls[i:i + 40]
            self.count += len(part)
            if self.count > self.cap:
                raise SystemExit("предел запросов исчерпан")
            body = json.dumps([dict(jsonrpc="2.0", id=k, method=m, params=p) for k, (m, p) in enumerate(part)]).encode()
            for attempt in range(4):
                try:
                    req = urllib.request.Request(self.url, body, {"content-type": "application/json", "user-agent": "rpc-client"})
                    with urllib.request.urlopen(req, timeout=60) as r:
                        got = sorted(json.load(r), key=lambda x: x["id"])
                    break
                except Exception:
                    if attempt == 3:
                        raise
                    time.sleep(3)
            out += [g.get("result", {"error": g.get("error")}) for g in got]
            self.raw.append([dict(method=m, params=p, response=g) for (m, p), g in zip(part, got)])
            time.sleep(0.4)
        return out


def pools(net, dex):
    """До 10 пулов DEX: торгуемые за час и не меньше трёх простаивающих."""
    rows = []
    for page in range(1, 6):
        url = f"https://api.geckoterminal.com/api/v2/networks/{net}/dexes/{dex}/pools?page={page}"
        req = urllib.request.Request(url, headers={"accept": "application/json", "user-agent": "rpc-client"})
        for attempt in range(5):
            try:
                with urllib.request.urlopen(req, timeout=30) as r:
                    part = json.load(r)["data"]
                break
            except Exception:
                part = []
                time.sleep(15)
        rows += part
        time.sleep(3)
        if len(part) < 20:
            break
    live, idle = [], []
    for r in rows:
        a = r["attributes"]
        h = a["transactions"]["h1"]
        item = dict(dex=dex, pool=a["address"].lower(), name=a["name"], swaps_h1=h["buys"] + h["sells"])
        (live if item["swaps_h1"] else idle).append(item)
    seen, out = set(), []
    for item in live[:max(6, 10 - len(idle))] + idle:
        if item["pool"] not in seen and len(out) < 10:
            seen.add(item["pool"])
            out.append(item)
    return out


def snapshot(n, items, runtime, first):
    number = int(n.batch([("eth_blockNumber", [])])[0], 16) - 2
    head = n.batch([("eth_getBlockByNumber", [hex(number), False])])[0]
    at = dict(blockHash=head["hash"], requireCanonical=True)
    call = lambda to, d, frm=None, over=None: ("eth_call", [dict(to=to, data=d, **({"from": frm} if frm else {})), at]
                                               + ([over] if over else []))
    got = n.batch([call(i["pool"], data(s)) for i in items for s in VIEWS])
    rows = []
    for k, i in enumerate(items):
        row = dict(dex=i["dex"], pool=i["pool"])
        for j, (s, types) in enumerate(VIEWS.items()):
            v = got[k * len(VIEWS) + j]
            try:
                x = decode(types, bytes.fromhex(v[2:]))
                row[s] = [str(y) if isinstance(y, int) and not isinstance(y, bool) else y for y in x]
            except Exception:
                row[s] = None
        rows.append(row)
    asks, where = [], []
    over = {QUOTER: {"code": runtime}}
    for row in rows:
        plugin = (row["plugin()"] or [None])[0]
        if not row["globalState()"] or not plugin or int(plugin, 16) == 0:
            continue
        price, liq = int(row["globalState()"][0]), int(row["liquidity()"][0])
        reserves = (liq * 2**96 // price, liq * price // 2**96)
        row["amounts"] = [[str(max(r // 10**6, 1000)), str(max(r // 10**4, 10**5))] for r in reserves]
        row["before"], row["quotes"] = [], []
        if first:
            asks.append(("eth_getCode", [plugin, at]))
            where.append((row, "code", None))
        for side, zto in enumerate((True, False)):
            for sender in [row["pool"]] + SENDERS:
                for amount in (0, int(row["amounts"][side][1])):
                    d = data(BEFORE, [sender, sender, zto, amount, 0, False, b""])
                    asks.append(call(plugin, d, row["pool"]))
                    where.append((row, "before", dict(zto=zto, sender=sender, amount=str(amount))))
            for amount in row["amounts"][side]:
                asks.append(call(QUOTER, data("quoteExactIn(address,bool,uint256)", [row["pool"], zto, int(amount)]), None, over))
                where.append((row, "quotes", dict(zto=zto, amount=amount)))
    sims = []
    for (row, kind, tag), v in zip(where, n.batch(asks), strict=True):
        if kind == "code":
            row["plugin_code_keccak"] = "0x" + keccak(bytes.fromhex(v[2:])).hex() if isinstance(v, str) else None
        elif kind == "before":
            # Integral 1.0 отвечает одним селектором: комиссию пулу ставит сам плагин (setFee), как и ответ 1.2 с нулём.
            if isinstance(v, str) and len(v) in (2 + 64, 2 + 192):
                sel, override, plugin_fee = decode(["bytes4", "uint24", "uint24"], bytes.fromhex(v[2:].ljust(192, "0")))
                tag.update(words=(len(v) - 2) // 64, selector="0x" + sel.hex(), override=override, plugin=plugin_fee)
                if override == 0:
                    sims.append((row, tag))
            else:
                tag["error"] = v if isinstance(v, str) else v["error"]
            row["before"].append(tag)
        else:
            if isinstance(v, str) and len(v) == 130:
                used, out = decode(["uint256", "uint256"], bytes.fromhex(v[2:]))
                tag.update(used=str(used), out=str(out))
            else:
                tag["error"] = v if isinstance(v, str) else v["error"]
            row["quotes"].append(tag)
    calls = [("eth_simulateV1", [{"blockStateCalls": [{"calls": [
        {"from": row["pool"], "to": row["plugin()"][0], "data": data(BEFORE, [t["sender"], t["sender"], t["zto"], int(t["amount"]), 0, False, b""])},
        {"to": row["pool"], "data": data("globalState()")}]}], "validation": False}, at]) for row, t in sims]
    for (row, t), v in zip(sims, n.batch(calls) if calls else [], strict=True):
        try:
            a, b = v[0]["calls"]
            t["simulated"] = dict(status=a["status"], last_fee=decode(STATE, bytes.fromhex(b["returnData"][2:]))[2])
        except Exception:
            t["simulated"] = dict(error=str(v)[:300])
    return dict(number=number, hash=head["hash"], timestamp=int(head["timestamp"], 16), rows=rows)


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--rpc", required=True)
    a.add_argument("--net", required=True, choices=list(DEXES))
    a.add_argument("--out", required=True)
    a.add_argument("--pools", default="", help="готовый список dex:адрес,адрес;dex:… вместо GeckoTerminal")
    a.add_argument("--gap", type=int, default=660)
    a.add_argument("--blocks", type=int, default=3)
    a.add_argument("--max-calls", type=int, default=20000)
    o = a.parse_args()
    n = Node(o.rpc, o.max_calls)
    text = (ROOT / "contracts/out/VirtualQuoter.bin-runtime").read_text().strip()
    runtime = "0x" + text.removeprefix("0x")
    if o.pools:
        lists = [part.partition(":") for part in o.pools.split(";")]
        items = [dict(dex=dex, pool=p.lower(), name="", swaps_h1=None) for dex, _, rest in lists for p in rest.split(",")]
    else:
        items = [p for dex in DEXES[o.net] for p in pools(o.net, dex)]
    print("пулов", {d: [p["swaps_h1"] for p in items if p["dex"] == d] for d in {p["dex"] for p in items}}, flush=True)
    blocks = []
    for k in range(o.blocks):
        if k:
            time.sleep(o.gap)
        blocks.append(snapshot(n, items, runtime, k == 0))
        print("блок", blocks[-1]["number"], "запросов", n.count, flush=True)
        out = pathlib.Path(o.out)
        out.write_text(json.dumps(dict(net=o.net, endpoint=o.rpc, quoter=QUOTER, quoter_runtime_sha256=hashlib.sha256(
            text.encode()).hexdigest(), senders=SENDERS, pools=items, blocks=blocks), ensure_ascii=False,
            separators=(",", ":")) + "\n")
    raw = json.dumps(n.raw, ensure_ascii=False, separators=(",", ":")).replace(runtime, "VirtualQuoter.bin-runtime")
    with gzip.GzipFile(out.with_suffix(".raw.json.gz"), "wb", mtime=0) as f:
        f.write(raw.encode())


if __name__ == "__main__":
    main()
