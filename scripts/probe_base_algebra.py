#!/usr/bin/env python3
"""Временная проба: исходники Sourcify и факты узла для Nami (новый beacon) и QuickSwap V4 BasePluginV1 без beacon."""
import json, os, sys, time, urllib.request, urllib.error, hashlib
from eth_abi import decode, encode
from eth_utils import keccak, to_checksum_address

RPC = os.environ["BASE_ARCHIVE_RPC"]
OUT = sys.argv[1]
os.makedirs(OUT + "/sources", exist_ok=True)


def get(url, body=None, timeout=60):
    for attempt in range(6):
        try:
            req = urllib.request.Request(url, body, {"content-type": "application/json", "accept": "application/json",
                                                     "user-agent": "arb-probe"})
            with urllib.request.urlopen(req, timeout=timeout) as r:
                return json.loads(r.read())
        except urllib.error.HTTPError as e:
            if e.code in (400, 404):
                return {"http_error": e.code, "body": e.read()[:500].decode(errors="replace")}
            time.sleep(3 + attempt * 3)
        except Exception:  # noqa: BLE001
            time.sleep(3 + attempt * 3)
    return {"http_error": "net"}


def rpc(method, params):
    r = get(RPC, json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode())
    return r


def call(to, sig, types=(), args=(), out=("address",), block="latest"):
    data = "0x" + (keccak(text=sig)[:4] + encode(list(types), list(args))).hex()
    r = rpc("eth_call", [{"to": to, "data": data}, block])
    if "result" not in r:
        return {"error": r.get("error", r)}
    raw = bytes.fromhex(r["result"][2:])
    try:
        v = decode(list(out), raw)
    except Exception as e:  # noqa: BLE001
        return {"error": "abi " + str(e), "raw": r["result"]}
    v = [to_checksum_address(x).lower() if t == "address" else (x.hex() if isinstance(x, bytes) else x) for t, x in zip(out, v)]
    return v[0] if len(v) == 1 else v


def code(a, block):
    return bytes.fromhex(rpc("eth_getCode", [a, block]).get("result", "0x")[2:])


def sourcify(a):
    d = get(f"https://sourcify.dev/server/v2/contract/8453/{a}?fields=all")
    json.dump(d, open(f"{OUT}/sources/{a}.json", "w"))
    if "sources" not in d:
        return {"error": d}
    return {"match": d.get("match"), "runtimeMatch": d.get("runtimeMatch"), "creationMatch": d.get("creationMatch"),
            "name": d.get("compilation", {}).get("name"), "fqn": d.get("compilation", {}).get("fullyQualifiedName"),
            "compiler": d.get("compilation", {}).get("compilerVersion"),
            "deployment": d.get("deployment"),
            "immutableReferences": (d.get("runtimeBytecode") or {}).get("immutableReferences"),
            "transformations": (d.get("runtimeBytecode") or {}).get("transformations"),
            "transformationValues": (d.get("runtimeBytecode") or {}).get("transformationValues"),
            "sources": {k: hashlib.sha256(v["content"].encode()).hexdigest() for k, v in d["sources"].items()}}


def main():
    head = rpc("eth_getBlockByNumber", ["latest", False])["result"]
    b = head["number"]
    res = {"block": int(b, 16), "hash": head["hash"]}
    # Nami: особые пулы NAMI/WETH, ogNAMI/WETH
    alt = {}
    for pool in ["0x22c96e2873ac34462addf0160e1b69d3373c64ae", "0xdbc10ef6ea573f11849096330a76459c789ecb67"]:
        p = call(pool, "plugin()", block=b)
        slot = rpc("eth_getStorageAt", [p, hex(int.from_bytes(keccak(text="eip1967.proxy.beacon"), "big") - 1), b])["result"]
        beacon = "0x" + slot[-40:]
        imp = call(beacon, "implementation()", block=b)
        ext = call(p, "extension()", block=b)
        reg = call(p, "pluginFactory()", block=b)
        alt[pool] = dict(plugin=p, beacon=beacon, implementation=imp, extension=ext, registry=reg,
                         reg_factory=call(reg, "algebraFactory()", block=b),
                         reg_pluginByPool=call(reg, "pluginByPool(address)", ["address"], [pool], block=b),
                         reg_beacon=call(reg, "beacon()", block=b),
                         imp_hash="0x" + keccak(code(imp, block=b)).hex() if isinstance(imp, str) else None,
                         ext_hash="0x" + keccak(code(ext, b)).hex() if isinstance(ext, str) else None,
                         reg_hash="0x" + keccak(code(reg, b)).hex() if isinstance(reg, str) else None)
    res["nami_alt"] = alt
    addrs = {"0x1dec404fd7431b2a05b9c57600e44f2969a8cf2e", "0x3c39da2fa3c0319e7bef3b556a2e2bf3bd1c33b1",
             "0xd1dfa0aede1dd17153457d8d8c7c042b8e37a642", "0x1ba180dba695cf489a111f1d4cb71d262ce44d8b",
             "0x146669e5670c08730599ed8182ac979c5d04e5d2", "0x8b7e4b0eb40ecc9db79b84d354fb54f48c7f8d3e",
             "0x82e097c1cef63090c84c134563150705a8b84a74", "0x5ed0c723cd5680f0f6a4c8f334876e9cd92f3bcb",
             "0x27535ce4c080e7ee8c23dd413f5b911fc43c2848", "0x7a937e89018298c03b3343c7d3228f64856ea697",
             "0x23e0583a3a000d567bb3848115065c1890d87fb5", "0xc5396866754799b9720125b104ae01d935ab9c7b",
             "0xd3712643ec7138dd09ae6322e7626ad99542cc04", "0xc3f2be91360d9ffc874e35b111780ccfb1a3ebce",
             "0xf4502a98a15e82d66d28d2381e2f3a407ea45b83"}
    for v in alt.values():
        for k in ("implementation", "extension", "registry", "beacon"):
            if isinstance(v[k], str):
                addrs.add(v[k])
    # QuickSwap: плагины без beacon (запись 28.11)
    data = json.load(open("tests/data/base_dex_read_2026-11-28.json"))
    qs = []
    for r in data["quickswap_v4_base"]["pools"]:
        if r.get("plugin.code_len") == 16215:
            qs.append((r["pool"], r["plugin"]))
    for extra in ["0xeb9ccebf30694fbb3db517a60067d4fc10fee1f9"]:
        qs.append((extra, call(extra, "plugin()", block=b)))
    qrows = []
    for pool, plug in qs:
        c = code(plug, b)
        qrows.append(dict(pool=pool, plugin=plug, code_len=len(c), code_hash="0x" + keccak(c).hex(),
                          pool_factory=call(pool, "factory()", block=b),
                          plugin_pool=call(plug, "pool()", block=b)))
        addrs.add(plug)
    res["quickswap_plugins"] = qrows
    res["sourcify"] = {}
    for a in sorted(addrs):
        res["sourcify"][a] = sourcify(a)
        time.sleep(0.5)
    json.dump(res, open(OUT + "/p1.json", "w"), indent=1)


main()
