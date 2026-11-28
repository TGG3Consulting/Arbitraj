#!/usr/bin/env python3
"""Запись фактов узла Base для форм плагинов Nami и QuickSwap V4 (28.11.2026, ветка claude/settle-base-algebra).

Что делает (только чтение: eth_call / eth_getCode / eth_getStorageAt / eth_getBlockByNumber, без отправки):
- Nami (фабрика 0xf450…5b83): для пулов из GeckoTerminal (dex nami) и списка живого бота — привязки формы
  (реестр, слот beacon, реализация, extension, хеши runtime, шаблон прокси), параметры комиссии плагина
  (feeConfig, feeSource, feeBounds, feeOverride, segmentFees, swapFee обеих сторон), сегменты источника комиссии
  (segmentAt) на секундах [T, T + HORIZON], у формы с AntiSniper — antiSniperConfig и startTimestamp; состояние пула
  (globalState, liquidity, окно связного списка тиков) и ответы квотера Nami на двух суммах в обе стороны;
- QuickSwap V4 (фабрика 0xc539…9c7b): для пулов GeckoTerminal (quickswap-v4-base) и пулов живого бота — плагин,
  его runtime (у плагина без beacon — код целиком для нормализации), globalState, fee(), getCurrentFee(), feeConfig,
  incentive, ответ beforeSwap через eth_call от имени пула и ответы QuoterV2 с окном тиков;
- режим `treble` (третий аргумент): пулы treble-spot@base из справочника бота — плагин, регистрация, код, feeConfig и
  ответ beforeSwap.
Исходники — Sourcify (сводка: совпадение, имя, sha256 файлов); полные JSON Sourcify пишутся рядом (второй аргумент).
Узел — секрет BASE_ARCHIVE_RPC (значение не печатается). Итог — первый аргумент (.json.gz).
"""
import gzip
import hashlib
import json
import os
import sys
import time
import urllib.error
import urllib.request

from eth_abi import decode, encode
from eth_utils import keccak, to_checksum_address

RPC = os.environ["BASE_ARCHIVE_RPC"]
GECKO = "https://api.geckoterminal.com/api/v2/networks/base/dexes/{}/pools?page={}"
SOURCIFY = "https://sourcify.dev/server/v2/contract/8453/{}?fields=all"
HORIZON = 60
ZERO = "0x" + "0" * 40
BEACON_SLOT = hex(int.from_bytes(keccak(text="eip1967.proxy.beacon"), "big") - 1)
NAMI = dict(factory="0xf4502a98a15e82d66d28d2381e2f3a407ea45b83", quoter="0x5ed0c723cd5680f0f6a4c8f334876e9cd92f3bcb",
            registry="0x8b7e4b0eb40ecc9db79b84d354fb54f48c7f8d3e", offset=75)
NAMI_BOT = ["0xe05bfef53a64d4e0883fcf5aace33c7e40b0dd76", "0x7816067013cc4aec56d0193fd7c5393471fae5f1",
            "0xc9f0ba18d013a45f536ed41cb7a27f0171126afd", "0x7f94e40d7d481c027f2196e5c4e060001f5252cb",
            "0x4ebfc9d7e194c7829d2046b6deb6f6db3cbedfdf", "0x0b32f738a582126d395c796332b51e534e04c7d0",
            "0x35ddeb6b92c9dd31bf4f634b63eea65960e24c63", "0x0e8af367dba0c9cb4674d38539ef3465a25a7237",
            "0xa5c9e1e969a745385daaa80bacae187724070b53", "0xb5f9f443f3022ff6af6f73e00bf7c668ab32d111",
            "0x2e3d2d05386d20c17c41343bb7d49f8b37b93284", "0xcbad97abb6e69a32f5fe9eacd683e73b618b29df"]
QUICK = dict(factory="0xc5396866754799b9720125b104ae01d935ab9c7b", quoter="0x23e0583a3a000d567bb3848115065c1890d87fb5",
             registry="0xc3f2be91360d9ffc874e35b111780ccfb1a3ebce")
QUICK_BOT = ["0xf76b2ba2dac24244b9cd3c05da75cfd834f08259", "0xeb9ccebf30694fbb3db517a60067d4fc10fee1f9",
             "0xd800b7e8c0949dffbd59e3df9527a22e311c0e7b", "0xacc2874ed22e811afdc47979c7b7985cced53b29"]
QUOTE = "(address,address,address,uint256,uint160)"
CALLS = [0]


def http(url, body=None, timeout=60):
    last = None
    for attempt in range(6):
        try:
            req = urllib.request.Request(url, body, {"content-type": "application/json", "accept": "application/json",
                                                     "user-agent": "arb-recorder"})
            with urllib.request.urlopen(req, timeout=timeout) as r:
                return json.loads(r.read())
        except urllib.error.HTTPError as e:
            last = f"HTTP {e.code}"
            if e.code in (400, 404):
                return {"http_error": e.code}
            time.sleep(5 + attempt * 5)
        except Exception as e:  # noqa: BLE001 — сеть: повтор
            last = str(e)
            time.sleep(3 + attempt * 3)
    return {"http_error": last}


def rpc(method, params):
    CALLS[0] += 1
    return http(RPC, json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode())


def call(to, sig, types=(), args=(), out=("address",), block="latest"):
    data = "0x" + (keccak(text=sig.split("->")[0])[:4] + encode(list(types), list(args))).hex()
    r = rpc("eth_call", [{"to": to, "data": data}, block])
    if "result" not in r:
        return {"error": r.get("error", r)}
    raw = bytes.fromhex(r["result"][2:])
    try:
        v = decode(list(out), raw)
    except Exception as e:  # noqa: BLE001
        return {"error": "не по ABI: " + str(e), "raw": r["result"]}
    v = [to_checksum_address(x).lower() if t == "address" else (x.hex() if isinstance(x, bytes) else
         (list(x) if isinstance(x, tuple) else x)) for t, x in zip(out, v)]
    return v[0] if len(v) == 1 else v


def code(a, block):
    return bytes.fromhex(rpc("eth_getCode", [a, block]).get("result", "0x")[2:])


def h(b):
    return "0x" + keccak(b).hex()


def gecko(dex):
    out = []
    for page in range(1, 11):
        data = None
        for _ in range(6):
            data = http(GECKO.format(dex, page))
            if "data" in data:
                break
            time.sleep(15)
        rows = (data or {}).get("data", [])
        out += [(x["attributes"]["address"].lower(), x["attributes"]["name"]) for x in rows]
        if len(rows) < 20:
            break
        time.sleep(3)
    return out


def sourcify(a, folder, cache):
    if a in cache:
        return cache[a]
    d = http(SOURCIFY.format(a))
    if folder:
        json.dump(d, open(os.path.join(folder, a + ".json"), "w"))
    if "sources" not in d:
        cache[a] = {"error": d}
    else:
        rb = d.get("runtimeBytecode") or {}
        cache[a] = {"url": SOURCIFY.format(a).split("?")[0], "match": d.get("match"), "runtimeMatch": d.get("runtimeMatch"),
                    "name": d["compilation"]["name"], "fqn": d["compilation"]["fullyQualifiedName"],
                    "compiler": d["compilation"]["compilerVersion"], "deployment": d.get("deployment"),
                    "immutableReferences": rb.get("immutableReferences"),
                    "transformationValues": rb.get("transformationValues"),
                    "onchain_keccak": h(bytes.fromhex(rb["onchainBytecode"][2:])) if rb.get("onchainBytecode") else None,
                    "sources_sha256": {k: hashlib.sha256(v["content"].encode()).hexdigest() for k, v in d["sources"].items()}}
    time.sleep(0.5)
    return cache[a]


def before_swap(pool, plug, block):
    """beforeSwap плагина через eth_call от имени пула (запись точки оракула остаётся внутри eth_call)."""
    sig = "beforeSwap(address,address,bool,int256,uint160,bool,bytes)"
    data = "0x" + (keccak(text=sig)[:4] + encode(["address", "address", "bool", "int256", "uint160", "bool", "bytes"],
                                                 [pool, pool, True, 0, 0, False, b""])).hex()
    r = rpc("eth_call", [{"from": pool, "to": plug, "data": data}, block])
    if "result" not in r:
        return {"error": r.get("error", r)}
    sel, fee, plugin_fee = decode(["bytes4", "uint24", "uint24"], bytes.fromhex(r["result"][2:]))
    return ["0x" + sel.hex(), fee, plugin_fee]


def ticks(pool, tick, block, words=2, cap=400):
    """Окно связного списка тиков Integral: вниз по prevTick и вверх по nextTick до границ слов tick//256 ± words."""
    low_w, high_w = tick // 256 - words, tick // 256 + words
    out, ends = {}, {}
    for direction, edge in (("prev", low_w * 256), ("next", high_w * 256 + 255)):
        cur = call(pool, direction + "TickGlobal()", out=("int24",), block=block)
        last = cur
        for _ in range(cap):
            row = call(pool, "ticks(int24)", ["int24"], [cur], ("uint256", "int128", "int24", "int24", "uint256", "uint256"), block)
            if isinstance(row, dict):
                return {"error": row}
            out[cur] = dict(gross=str(row[0]), net=str(row[1]), prev=row[2], next=row[3])
            last = cur
            if (cur <= edge) if direction == "prev" else (cur >= edge):
                break
            nxt = row[2] if direction == "prev" else row[3]
            if nxt == cur:
                break
            cur = nxt
        ends[direction] = last
    # Полные слова внутри [down, up] считает тест тем же правилом, что код (load_algebra_integral.rs window).
    return dict(ticks={str(k): v for k, v in sorted(out.items())}, down=ends["prev"], up=ends["next"])


def sizes(pool, token, block):
    bal = call(token, "balanceOf(address)", ["address"], [pool], ("uint256",), block)
    if not isinstance(bal, int) or bal < 10000:
        return []
    return [bal // 10000, bal // 1000]


def nami(block, ts, folder, cache):
    rows = []
    listed = gecko("nami")
    seen = {p for p, _ in listed}
    pools = listed + [(p, "bot") for p in NAMI_BOT if p not in seen]
    for pool, name in pools:
        r = dict(pool=pool, name=name)
        r["factory"] = call(pool, "factory()", block=block)
        r["token0"], r["token1"] = call(pool, "token0()", block=block), call(pool, "token1()", block=block)
        r["plugin"] = plug = call(pool, "plugin()", block=block)
        gs = call(pool, "globalState()", out=("uint160", "int24", "uint16", "uint8", "uint16", "bool"), block=block)
        r["globalState"] = [str(gs[0])] + gs[1:] if isinstance(gs, list) else gs
        r["liquidity"] = str(call(pool, "liquidity()", out=("uint128",), block=block))
        r["factory.defaultPluginFactory"] = call(NAMI["factory"], "defaultPluginFactory()", block=block)
        r["factory.poolByPair"] = call(NAMI["factory"], "poolByPair(address,address)", ["address", "address"],
                                       [r["token0"], r["token1"]], block=block)
        if not isinstance(plug, str) or plug == ZERO or not isinstance(gs, list):
            rows.append(r)
            continue
        slot = rpc("eth_getStorageAt", [plug, BEACON_SLOT, block]).get("result")
        beacon = "0x" + slot[-40:]
        proxy = bytearray(code(plug, block))
        r["proxy_pool_at_offset"] = bytes(proxy[NAMI["offset"]:NAMI["offset"] + 32]) == bytes(12) + bytes.fromhex(pool[2:])
        proxy[NAMI["offset"]:NAMI["offset"] + 32] = bytes(32)
        r["proxy_template"] = h(bytes(proxy))
        r["beacon"] = beacon
        r["implementation"] = imp = call(beacon, "implementation()", block=block)
        r["extension"] = ext = call(plug, "extension()", block=block)
        r["registry"] = reg = call(plug, "pluginFactory()", block=block)
        r["plugin.pool"] = call(plug, "pool()", block=block)
        r["plugin.beacon()"] = call(plug, "beacon()", block=block)
        r["registry.pluginByPool"] = call(reg, "pluginByPool(address)", ["address"], [pool], block=block)
        r["registry.algebraFactory"] = call(reg, "algebraFactory()", block=block)
        r["implementation_hash"] = h(code(imp, block))
        r["extension_hash"] = h(code(ext, block))
        for a in (imp, ext, reg):
            sourcify(a, folder, cache)
        r["mevx_executor"] = call(plug, "getMevxExecutor()", block=block)
        r["feeConfig"] = call(plug, "feeConfig()", out=("uint16", "uint16", "uint32", "uint32", "uint16", "uint16", "uint16"), block=block)
        r["feeSource"] = call(plug, "feeSource()", out=("address", "bool"), block=block)
        r["feeBounds"] = call(plug, "feeBounds()", out=("(uint16,uint16,uint16,uint16,uint32,uint16)",), block=block)
        r["feeOverride"] = call(plug, "feeOverride()", out=("(uint16,uint16,uint40)",), block=block)
        r["segmentFees"] = call(plug, "segmentFees()", out=("uint16[16]",), block=block)
        r["swapFee"] = [call(plug, "swapFee(bool)", ["bool"], [s], ("uint16",), block) for s in (True, False)]
        r["getCurrentFee"] = call(plug, "getCurrentFee()", out=("uint16",), block=block)
        r["antiSniperConfig"] = call(plug, "antiSniperConfig()", out=("(address,uint32,uint24,bool,uint16,uint16)",), block=block)
        r["startTimestamp"] = call(plug, "startTimestamp()", out=("uint64",), block=block)
        src = r["feeSource"]
        if isinstance(src, list) and src[0] != ZERO:
            r["source_hash"] = h(code(src[0], block))
            sourcify(src[0], folder, cache)
            r["segments"] = {str(t): call(src[0], "segmentAt(uint256)", ["uint256"], [t], ("uint8", "uint8", "uint16"), block)
                             for t in range(ts, ts + HORIZON + 1)}
        r["window"] = ticks(pool, gs[1], block)
        r["cases"] = []
        for a, b in ((r["token0"], r["token1"]), (r["token1"], r["token0"])):
            for dx in sizes(pool, a, block):
                q = call(NAMI["quoter"], "quoteExactInputSingle(address,address,address,uint256,uint160)",
                         ["address", "address", "address", "uint256", "uint160"], [a, b, ZERO, dx, 0], ("uint256", "uint16"), block)
                r["cases"].append(dict(source=a, target=b, dx=str(dx), quote=[str(q[0]), q[1]] if isinstance(q, list) else q))
        rows.append(r)
    return rows


def quick(block, folder, cache):
    rows = []
    listed = gecko("quickswap-v4-base")
    seen = {p for p, _ in listed}
    pools = listed + [(p, "bot") for p in QUICK_BOT if p not in seen]
    for pool, name in pools:
        r = dict(pool=pool, name=name)
        r["factory"] = call(pool, "factory()", block=block)
        r["token0"], r["token1"] = call(pool, "token0()", block=block), call(pool, "token1()", block=block)
        r["factory.poolByPair"] = call(QUICK["factory"], "poolByPair(address,address)", ["address", "address"],
                                       [r["token0"], r["token1"]], block=block)
        r["plugin"] = plug = call(pool, "plugin()", block=block)
        gs = call(pool, "globalState()", out=("uint160", "int24", "uint16", "uint8", "uint16", "bool"), block=block)
        r["globalState"] = [str(gs[0])] + gs[1:] if isinstance(gs, list) else gs
        r["liquidity"] = str(call(pool, "liquidity()", out=("uint128",), block=block))
        r["pool.fee"] = call(pool, "fee()", out=("uint16",), block=block)
        r["registry.pluginByPool"] = call(QUICK["registry"], "pluginByPool(address)", ["address"], [pool], block=block)
        if not isinstance(plug, str) or plug == ZERO or not isinstance(gs, list):
            rows.append(r)
            continue
        c = code(plug, block)
        r["plugin.code_len"] = len(c)
        r["plugin.code_hash"] = h(c)
        word = bytes(12) + bytes.fromhex(pool[2:])
        pos = [i + 1 for i in range(len(c) - 32) if c[i] == 0x7F and c[i + 1:i + 33] == word]
        n = bytearray(c)
        for p in pos:
            n[p:p + 32] = bytes(32)
        r["plugin.pool_push32"] = pos
        r["plugin.template"] = h(bytes(n))
        if len(c) > 1000:
            r["plugin.code"] = "0x" + c.hex()
            r["source"] = sourcify(plug, folder, cache).get("match")
        r["plugin.beacon_slot"] = rpc("eth_getStorageAt", [plug, BEACON_SLOT, block]).get("result")
        r["plugin.pool"] = call(plug, "pool()", block=block)
        r["plugin.getCurrentFee"] = call(plug, "getCurrentFee()", out=("uint16",), block=block)
        r["plugin.feeConfig"] = call(plug, "feeConfig()", out=("uint16", "uint16", "uint32", "uint32", "uint16", "uint16", "uint16"), block=block)
        r["plugin.incentive"] = call(plug, "incentive()", block=block)
        r["plugin.isInitialized"] = call(plug, "isInitialized()", out=("bool",), block=block)
        r["plugin.defaultPluginConfig"] = call(plug, "defaultPluginConfig()", out=("uint8",), block=block)
        r["plugin.beforeSwap"] = before_swap(pool, plug, block)
        r["window"] = ticks(pool, gs[1], block)
        r["cases"] = []
        for a, b in ((r["token0"], r["token1"]), (r["token1"], r["token0"])):
            for dx in sizes(pool, a, block):
                q = call(QUICK["quoter"], "quoteExactInputSingle(" + QUOTE + ")", [QUOTE], [(a, b, ZERO, dx, 0)],
                         ("uint256", "uint256", "uint160", "uint32", "uint256", "uint16"), block)
                r["cases"].append(dict(source=a, target=b, dx=str(dx),
                                       quote=[str(x) if isinstance(x, int) else x for x in q] if isinstance(q, list) else q))
        rows.append(r)
    return rows


TREBLE = dict(factory="0xac900f12fb25d514e3ccfe8572b153a9991ca4e7", registry="0xb9e9447885e1a432c1b99c0e8f81e4dd86370e77",
              deployer="0x19652b0d7ccddd35e9cc4acf418556c3dd0fd31f")
# Пулы treble-spot@base из справочника живого бота 29.11.2026 (поиск по фабрикам).
TREBLE_BOT = ["1f4bd1bb171c790c4b7e5067c4be2d0639af183c", "b57a7636bf419930b6986a571389aad275ef4ca8",
              "fd62d866c34eecf7987bfc0b143db47a499a4e30", "3cd04b429894e566d39f6f33958b31753f22d064",
              "3ade60ab36ca1714cbac969dc791dbfd0081a00c", "3a173aecfb20d77b3ce07ac8c5e23da2e2732b64",
              "d29f1ad4421bccd2280bd284b088ac3769bebb48", "ecfd351cd75456b87e38cb12b826ffe08152fe4e",
              "8565e0633397b8506e66a0f90bd891d565bd7bfc", "5d615c23985cca3d61b978ac789905647e1f89e8",
              "2eea5fd9e6f6e6472a19e8dc1076ace7538354f6", "88e41a4ecf941e04b912c703d4edb69903e5a400",
              "15cf1862406d54f5754e954bc6761aef8c108db7", "622d48ef6b8b3f8139f3f1b93a06466ebb18ee85",
              "521985a1191a904f2d4f26dc195162743d4275ee", "3029905430b511aef531537225ee002513129b7b",
              "aa4b56da46ea31abe7b87622323b35feb8de4dea", "1081c81c9f057a11964a3e47aa367fbafb880062",
              "7bb753156dc43f810847ef8a2191c78ec34b1e21", "a3c32bacb039822379389a10db8cbeb3a1127cfb",
              "82e4c6da2d953f074329481ca3c770ba74a8961a", "5f29b2dfcd0c1893588a354dc3cd58807301f21f",
              "2a26e657a69a0895fece1627ad5a02a5a65c79b1"]


def treble(block, folder, cache):
    """Treble Spot: плагин пула, его регистрация в реестре и код (форма AlgebraBasePluginV1 без реестра)."""
    rows = []
    for pool in ["0x" + p for p in TREBLE_BOT]:
        r = dict(pool=pool)
        r["factory"] = call(pool, "factory()", block=block)
        r["token0"], r["token1"] = call(pool, "token0()", block=block), call(pool, "token1()", block=block)
        r["symbols"] = [call(t, "symbol()", out=("string",), block=block) for t in (r["token0"], r["token1"])]
        r["factory.poolByPair"] = call(TREBLE["factory"], "poolByPair(address,address)", ["address", "address"],
                                       [r["token0"], r["token1"]], block=block)
        r["plugin"] = plug = call(pool, "plugin()", block=block)
        gs = call(pool, "globalState()", out=("uint160", "int24", "uint16", "uint8", "uint16", "bool"), block=block)
        r["globalState"] = [str(gs[0])] + gs[1:] if isinstance(gs, list) else gs
        r["liquidity"] = str(call(pool, "liquidity()", out=("uint128",), block=block))
        r["pool.fee"] = call(pool, "fee()", out=("uint16",), block=block)
        r["registry.pluginByPool"] = call(TREBLE["registry"], "pluginByPool(address)", ["address"], [pool], block=block)
        if not isinstance(plug, str) or plug == ZERO:
            rows.append(r)
            continue
        c = code(plug, block)
        word = bytes(12) + bytes.fromhex(pool[2:])
        pos = [i + 1 for i in range(len(c) - 32) if c[i] == 0x7F and c[i + 1:i + 33] == word]
        n = bytearray(c)
        for p in pos:
            n[p:p + 32] = bytes(32)
        r["plugin.code_len"], r["plugin.code_hash"] = len(c), h(c)
        r["plugin.pool_push32"], r["plugin.template"] = pos, h(bytes(n))
        r["plugin.code"] = "0x" + c.hex()
        s = sourcify(plug, folder, cache)
        r["source"] = [s.get("name"), s.get("runtimeMatch"), (s.get("transformationValues") or {}).get("immutables")]
        r["plugin.pool"] = call(plug, "pool()", block=block)
        r["plugin.getCurrentFee"] = call(plug, "getCurrentFee()", out=("uint16",), block=block)
        r["plugin.incentive"] = call(plug, "incentive()", block=block)
        r["plugin.defaultPluginConfig"] = call(plug, "defaultPluginConfig()", out=("uint8",), block=block)
        r["plugin.limitOrderManager"] = call(plug, "limitOrderManager()", block=block)
        r["plugin.getSecurityRegistry"] = call(plug, "getSecurityRegistry()", block=block)
        r["plugin.pluginFactory"] = call(plug, "pluginFactory()", block=block)
        r["plugin.feeConfig"] = call(plug, "feeConfig()", out=("uint16", "uint16", "uint32", "uint32", "uint16", "uint16", "uint16"), block=block)
        r["plugin.beforeSwap"] = before_swap(pool, plug, block)
        rows.append(r)
    return rows


def main():
    if len(sys.argv) > 3 and sys.argv[3] == "treble":
        out, folder = sys.argv[1], sys.argv[2]
        os.makedirs(folder, exist_ok=True)
        head = rpc("eth_getBlockByNumber", ["latest", False])["result"]
        cache = {}
        res = dict(chain_id=int(rpc("eth_chainId", [])["result"], 16), block=int(head["number"], 16),
                   block_hash=head["hash"], profile=TREBLE, treble=treble(head["number"], folder, cache))
        res["sources"] = cache
        res["block_hash_after"] = rpc("eth_getBlockByNumber", [head["number"], False])["result"]["hash"]
        with gzip.open(out, "wt", encoding="utf-8") as f:
            json.dump(res, f, ensure_ascii=False, indent=0, default=str)
        return
    out, folder = sys.argv[1], (sys.argv[2] if len(sys.argv) > 2 else None)
    if folder:
        os.makedirs(folder, exist_ok=True)
    head = rpc("eth_getBlockByNumber", ["latest", False])["result"]
    block, ts = head["number"], int(head["timestamp"], 16)
    cache = {}
    res = dict(chain_id=int(rpc("eth_chainId", [])["result"], 16), block=int(block, 16), block_hash=head["hash"],
               timestamp=ts, horizon=HORIZON, nami_profile=NAMI, quick_profile=QUICK)
    for name, f in (("nami", lambda: nami(block, ts, folder, cache)), ("quickswap", lambda: quick(block, folder, cache))):
        try:
            res[name] = f()
        except Exception as e:  # noqa: BLE001 — часть не записалась: причина в итоге
            res[name] = {"error": repr(e)}
    for a in ("0x27535ce4c080e7ee8c23dd413f5b911fc43c2848", "0xd3712643ec7138dd09ae6322e7626ad99542cc04",
              QUICK["quoter"], NAMI["quoter"], NAMI["factory"], QUICK["factory"]):
        sourcify(a, folder, cache)
    res["sources"] = cache
    res["rpc_calls"] = CALLS[0]
    # тот же блок ещё существует в канонической цепи (повторное чтение заголовка по номеру)
    res["block_hash_after"] = rpc("eth_getBlockByNumber", [block, False])["result"]["hash"]
    with gzip.open(out, "wt", encoding="utf-8") as f:
        json.dump(res, f, ensure_ascii=False, indent=0, default=str)


if __name__ == "__main__":
    main()
