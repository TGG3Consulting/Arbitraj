#!/usr/bin/env python3
"""Запись фактов узла Base для разбора «пулы Base не читаются» (28.11.2026, ветка claude/settle-base-dex-read).

Что делает (только чтение, eth_call / eth_getCode / eth_getStorageAt / eth_getLogs / eth_estimateGas, без отправки):
- п. 1: Nami, QuickSwap V4 (Base), Treble Spot — для каждого пула площадки значения, которые сверяет проверенная форма
  кода (pools/nami.rs, pools/quickswap_plugin.rs, pools/treble_spot.rs), и что из них расходится с профилем
  docs/BASE_ETHEREUM_SETTINGS.md; пулы — из GeckoTerminal (страницы dex) и журнала событий фабрики;
- п. 2: PancakeSwap V3 Base, пул 0x72ab388e…2d38 — газ одного aggregate3 по словам TickLens полосы ±70 %
  (dex.tick_read_band_pct = 70) против предела eth_call 50 000 000 (reth rpc.gascap по умолчанию) и газ половин.
Узел — секрет BASE_ARCHIVE_RPC (значение не печатается). Итог — JSON в stdout и в файл первого аргумента.
"""
import json
import math
import os
import sys
import time
import urllib.error
import urllib.request

from eth_abi import decode, encode
from eth_utils import keccak, to_checksum_address

RPC = os.environ["BASE_ARCHIVE_RPC"]
GECKO = "https://api.geckoterminal.com/api/v2/networks/base/dexes/{}/pools?page={}"
OUT = {}


def rpc(method, params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    for attempt in range(5):
        try:
            req = urllib.request.Request(RPC, body, {"content-type": "application/json"})
            with urllib.request.urlopen(req, timeout=60) as r:
                return json.loads(r.read())
        except urllib.error.HTTPError as e:
            last = f"HTTP {e.code}: {e.read()[:300].decode(errors='replace')}"
            if e.code == 400:
                break
        except Exception as e:  # noqa: BLE001 — сеть: повтор
            last = str(e)
            time.sleep(2 + attempt * 2)
    return {"error": {"code": None, "message": "сеть: " + last}}


def sel(sig):
    return keccak(text=sig)[:4]


def call(to, sig, types=(), args=(), out=("address",), block="latest"):
    data = "0x" + (sel(sig) + encode(list(types), list(args))).hex()
    r = rpc("eth_call", [{"to": to, "data": data}, block])
    if "error" in r:
        return {"error": r["error"]}
    raw = bytes.fromhex(r["result"][2:])
    try:
        v = decode(list(out), raw)
    except Exception as e:  # noqa: BLE001
        return {"error": {"message": "не по ABI: " + str(e), "raw": r["result"]}}
    v = [to_checksum_address(x).lower() if t == "address" else (x.hex() if isinstance(x, bytes) else x)
         for t, x in zip(out, v)]
    return v[0] if len(v) == 1 else v


def code(addr, block):
    r = rpc("eth_getCode", [addr, block])
    return bytes.fromhex(r.get("result", "0x")[2:])


def storage(addr, slot, block):
    r = rpc("eth_getStorageAt", [addr, slot, block])
    return r.get("result")


def gecko_pools(dex):
    out = []
    for page in range(1, 11):
        for attempt in range(6):
            try:
                req = urllib.request.Request(GECKO.format(dex, page), headers={"accept": "application/json"})
                with urllib.request.urlopen(req, timeout=30) as r:
                    data = json.loads(r.read())
                break
            except Exception:  # noqa: BLE001 — 429: подождать
                time.sleep(15)
        else:
            break
        rows = data.get("data", [])
        out += [(x["attributes"]["address"].lower(), x["attributes"]["name"]) for x in rows]
        if len(rows) < 20:
            break
        time.sleep(3)
    return out


def head():
    r = rpc("eth_getBlockByNumber", ["latest", False])
    return int(r["result"]["number"], 16), r["result"]["hash"]


def beacon_slot():
    return hex(int.from_bytes(keccak(text="eip1967.proxy.beacon"), "big") - 1)


def normalized_hash(c, pool, offset):
    if len(c) < offset + 32:
        return None, False
    has = c[offset:offset + 32] == bytes(12) + bytes.fromhex(pool[2:])
    n = bytearray(c)
    n[offset:offset + 32] = bytes(32)
    return "0x" + keccak(bytes(n)).hex(), has


def nami(block):
    p = dict(factory="0xf4502a98a15e82d66d28d2381e2f3a407ea45b83", quoter="0x5ed0c723cd5680f0f6a4c8f334876e9cd92f3bcb",
             registry="0x8b7e4b0eb40ecc9db79b84d354fb54f48c7f8d3e", beacon="0x82e097c1cef63090c84c134563150705a8b84a74",
             implementation="0xd1dfa0aede1dd17153457d8d8c7c042b8e37a642", extension="0x1ba180dba695cf489a111f1d4cb71d262ce44d8b",
             offset=75, hashes=["0x9171a518741190c2e0100942b1e175a8d96031d6e780be4d90c21beb884f9982",
                                "0x685472f2b18e0e6f258e13a255c097d584fccd0ca2b83b4081e31ddf20439b70",
                                "0x8931a92885135b5ffcfda8b35a928b9a1d70dcc6425a3154ebcab015112a1c54"])
    rows = []
    pools = gecko_pools("nami")
    for pool, name in pools:
        r = {"pool": pool, "name": name}
        r["plugin"] = call(pool, "plugin()", block=block)
        r["factory.defaultPluginFactory"] = call(p["factory"], "defaultPluginFactory()", block=block)
        r["registry.pluginByPool"] = call(p["registry"], "pluginByPool(address)", ["address"], [pool], block=block)
        r["beacon.implementation"] = call(p["beacon"], "implementation()", block=block)
        r["pool.factory"] = call(pool, "factory()", block=block)
        r["quoter.factory"] = call(p["quoter"], "factory()", block=block)
        gs = call(pool, "globalState()", out=("uint160", "int24", "uint16", "uint8", "uint16", "bool"), block=block)
        r["globalState"] = gs
        plug = r["plugin"] if isinstance(r["plugin"], str) else None
        if plug:
            r["plugin.beacon_slot"] = storage(plug, beacon_slot(), block)
            h, has = normalized_hash(code(plug, block), pool, p["offset"])
            r["plugin.proxy_hash"], r["plugin.proxy_has_pool"] = h, has
            r["implementation.code_hash"] = "0x" + keccak(code(p["implementation"], block)).hex()
            r["extension.code_hash"] = "0x" + keccak(code(p["extension"], block)).hex()
            r["plugin.pool"] = call(plug, "pool()", block=block)
            r["plugin.pluginFactory"] = call(plug, "pluginFactory()", block=block)
            r["plugin.extension"] = call(plug, "extension()", block=block)
            r["plugin.getMevxExecutor"] = call(plug, "getMevxExecutor()", block=block)
            r["plugin.feeConfig"] = call(plug, "feeConfig()", out=("uint16", "uint16", "uint32", "uint32", "uint16", "uint16", "uint16"), block=block)
            r["plugin.feeSource"] = call(plug, "feeSource()", out=("address", "bool"), block=block)
            r["plugin.feeBounds"] = call(plug, "feeBounds()", out=("uint16", "uint16", "uint16", "uint16", "uint32", "uint16"), block=block)
            r["plugin.swapFee(true)"] = call(plug, "swapFee(bool)", ["bool"], [True], out=("uint16",), block=block)
            r["plugin.swapFee(false)"] = call(plug, "swapFee(bool)", ["bool"], [False], out=("uint16",), block=block)
        if isinstance(gs, list):
            t0 = call(pool, "token0()", block=block)
            t1 = call(pool, "token1()", block=block)
            r["factory.poolByPair"] = call(p["factory"], "poolByPair(address,address)", ["address", "address"], [t0, t1], block=block)
        miss = []
        if not isinstance(gs, list) or not gs[5]:
            miss.append("globalState.unlocked")
        elif gs[3] != 0xc3:
            miss.append(f"pluginConfig {gs[3]} != 195")
        for k, want in [("factory.defaultPluginFactory", p["registry"]), ("registry.pluginByPool", r["plugin"]),
                        ("beacon.implementation", p["implementation"]), ("pool.factory", p["factory"]),
                        ("quoter.factory", p["factory"])]:
            if r.get(k) != want:
                miss.append(f"{k} = {r.get(k)} (форма {want})")
        if plug:
            if (r["plugin.beacon_slot"] or "")[-40:] != p["beacon"][2:]:
                miss.append(f"plugin beacon slot = {r['plugin.beacon_slot']}")
            if r["plugin.proxy_hash"] != p["hashes"][0] or not r["plugin.proxy_has_pool"]:
                miss.append(f"proxy hash = {r['plugin.proxy_hash']} pool_at_offset={r['plugin.proxy_has_pool']}")
            if r["implementation.code_hash"] != p["hashes"][1]:
                miss.append(f"implementation code hash = {r['implementation.code_hash']}")
            if r["extension.code_hash"] != p["hashes"][2]:
                miss.append(f"extension code hash = {r['extension.code_hash']}")
            for k, want in [("plugin.pool", pool), ("factory.poolByPair", pool), ("plugin.pluginFactory", p["registry"]),
                            ("plugin.extension", p["extension"])]:
                if r.get(k) != want:
                    miss.append(f"{k} = {r.get(k)} (форма {want})")
            cfg, src, b = r["plugin.feeConfig"], r["plugin.feeSource"], r["plugin.feeBounds"]
            zt, ot = r["plugin.swapFee(true)"], r["plugin.swapFee(false)"]
            if isinstance(cfg, list) and (cfg[0] or cfg[1]):
                miss.append(f"feeConfig alpha1/alpha2 = {cfg[0]}/{cfg[1]} (форма 0/0)")
            if isinstance(src, list) and src[1]:
                miss.append("feeSource.enabled = true")
            if isinstance(b, list) and b[1]:
                miss.append(f"feeBounds.cap = {b[1]} (форма 0)")
            if not (isinstance(zt, int) and zt == ot and isinstance(cfg, list) and zt == cfg[6] and zt):
                miss.append(f"swapFee {zt}/{ot}, baseFee {cfg[6] if isinstance(cfg, list) else cfg}")
        else:
            miss.append(f"plugin() = {r['plugin']}")
        r["mismatch"] = miss
        rows.append(r)
    return {"profile": p, "pools": rows}


def quickswap(block):
    p = dict(factory="0xc5396866754799b9720125b104ae01d935ab9c7b", registry="0xc3f2be91360d9ffc874e35b111780ccfb1a3ebce",
             beacon="0x4d46d3f1afaab2901bc0d0b955a79f1184aee0b9", implementation="0x7a937e89018298c03b3343c7d3228f64856ea697",
             template="0xb98e9ecd492a849a01a727b796337558e32dd5ae038cecadc494f9b0f919b08a", offset=75)
    rows = []
    for pool, name in gecko_pools("quickswap-v4-base"):
        r = {"pool": pool, "name": name}
        r["plugin"] = call(pool, "plugin()", block=block)
        r["factory.defaultPluginFactory"] = call(p["factory"], "defaultPluginFactory()", block=block)
        r["registry.pluginByPool"] = call(p["registry"], "pluginByPool(address)", ["address"], [pool], block=block)
        r["beacon.implementation"] = call(p["beacon"], "implementation()", block=block)
        r["pool.factory"] = call(pool, "factory()", block=block)
        plug = r["plugin"] if isinstance(r["plugin"], str) else None
        if plug and plug != "0x" + "0" * 40:
            r["plugin.beacon_slot"] = storage(plug, beacon_slot(), block)
            r["plugin.proxy_hash"], r["plugin.proxy_has_pool"] = normalized_hash(code(plug, block), pool, p["offset"])
            r["plugin.code_len"] = len(code(plug, block))
            r["plugin.pluginFactory"] = call(plug, "pluginFactory()", block=block)
            r["plugin.pool"] = call(plug, "pool()", block=block)
        miss = []
        for k, want in [("factory.defaultPluginFactory", p["registry"]), ("registry.pluginByPool", r["plugin"]),
                        ("beacon.implementation", p["implementation"])]:
            if r.get(k) != want:
                miss.append(f"{k} = {r.get(k)} (форма {want})")
        if plug and r.get("plugin.beacon_slot"):
            if r["plugin.beacon_slot"][-40:] != p["beacon"][2:]:
                miss.append(f"plugin beacon slot = {r['plugin.beacon_slot']}")
            if r["plugin.proxy_hash"] != p["template"] or not r["plugin.proxy_has_pool"]:
                miss.append(f"proxy hash = {r['plugin.proxy_hash']} pool_at_offset={r['plugin.proxy_has_pool']}")
        r["mismatch"] = miss
        rows.append(r)
    return {"profile": p, "pools": rows}


def factory_pools(factory, start, block_number, topic):
    """Пулы фабрики Algebra по событию Pool(token0, token1, pool) — диапазон делится, пока узел не примет."""
    found, lo, step = [], start, block_number - start + 1
    while lo <= block_number:
        hi = min(block_number, lo + step - 1)
        r = rpc("eth_getLogs", [{"address": factory, "topics": [topic], "fromBlock": hex(lo), "toBlock": hex(hi)}])
        if "error" in r:
            if step <= 500:
                return found, {"error": r["error"], "from": lo, "step": step}
            step //= 2
            continue
        for log in r["result"]:
            found.append("0x" + log["data"][-40:])
        lo = hi + 1
    return found, None


def treble(block, number):
    p = dict(factory="0xac900f12fb25d514e3ccfe8572b153a9991ca4e7", deployer="0x19652b0d7ccddd35e9cc4acf418556c3dd0fd31f",
             registry="0xb9e9447885e1a432c1b99c0e8f81e4dd86370e77",
             hashes=["0x66b364a53ce71b3773749cbb7071d369103c6c7c22da7c159036bc5d634920ef",
                     "0x8cb73b7cc9740bb34873e5878914a8c922f6277e130748a092c14a8a58615cf7",
                     "0xcaf3819254743349ee04bf30a38a19cbd7b42eba19c0672efbdeeb3d055ce1d7",
                     "0x2af8a21d7e1c13861b2b0b9f6572aef9006ec196b44abbfba4e3b75f7faf442d",
                     "0x1127d09e4edd5c03cb784f157986e30db2420c6c796a8c14aeea0491cf51b5d5"], flags=0xd7)
    topic = "0x" + keccak(text="Pool(address,address,address)").hex()
    pools, err = factory_pools(p["factory"], 25118579, number, topic)
    # Пул WETH/USDC из записи первого запуска (tests/data/first_run_dex_2026-11-26/base_algebra_treble-spot.json.gz).
    if "0x82e4c6da2d953f074329481ca3c770ba74a8961a" not in pools:
        pools.append("0x82e4c6da2d953f074329481ca3c770ba74a8961a")
    rows = []

    def h(a):
        return "0x" + keccak(code(a, block)).hex()

    for pool in pools:
        r = {"pool": pool}
        r["pool.factory"] = call(pool, "factory()", block=block)
        r["token0"], r["token1"] = call(pool, "token0()", block=block), call(pool, "token1()", block=block)
        r["plugin"] = call(pool, "plugin()", block=block)
        r["registry.algebraFactory"] = call(p["registry"], "algebraFactory()", block=block)
        r["registry.pluginByPool"] = call(p["registry"], "pluginByPool(address)", ["address"], [pool], block=block)
        r["factory.poolDeployer"] = call(p["factory"], "poolDeployer()", block=block)
        r["registry.code_hash"] = h(p["registry"])
        gs = call(pool, "globalState()", out=("uint160", "int24", "uint16", "uint8", "uint16", "bool"), block=block)
        r["globalState"] = gs
        r["factory.poolByPair"] = call(p["factory"], "poolByPair(address,address)", ["address", "address"], [r["token0"], r["token1"]], block=block)
        plug = r["plugin"] if isinstance(r["plugin"], str) else None
        if plug and plug != "0x" + "0" * 40:
            r["plugin.pool"] = call(plug, "pool()", block=block)
            r["pool.fee"] = call(pool, "fee()", out=("uint16",), block=block)
            r["plugin.getCurrentFee"] = call(plug, "getCurrentFee()", out=("uint16",), block=block)
            r["plugin.limitOrderManager"] = call(plug, "limitOrderManager()", block=block)
            r["plugin.getSecurityRegistry"] = call(plug, "getSecurityRegistry()", block=block)
            r["plugin.incentive"] = call(plug, "incentive()", block=block)
            for k, i in [("plugin.limitOrderManager", 1), ("plugin.getSecurityRegistry", 2)]:
                a = r[k]
                if isinstance(a, str) and a != "0x" + "0" * 40:
                    r[k + ".code_hash"] = h(a)
                    r[k + ".hash_ok"] = r[k + ".code_hash"] == p["hashes"][i]
            sec = r["plugin.getSecurityRegistry"]
            if isinstance(sec, str) and sec != "0x" + "0" * 40:
                r["security.algebraFactory"] = call(sec, "algebraFactory()", block=block)
                r["security.getPoolStatus"] = call(sec, "getPoolStatus(address)", ["address"], [pool], out=("uint8",), block=block)
            lim = r["plugin.limitOrderManager"]
            if isinstance(lim, str) and lim != "0x" + "0" * 40:
                r["limit.factory"] = call(lim, "factory()", block=block)
                r["limit.poolDeployer"] = call(lim, "poolDeployer()", block=block)
                r["limit.basePluginFactory"] = call(lim, "basePluginFactory()", block=block)
            vp = r["plugin.incentive"]
            if isinstance(vp, str) and vp != "0x" + "0" * 40:
                r["vp.farmingAddress"] = call(vp, "farmingAddress()", block=block)
                r["vp.plugin"] = call(vp, "plugin()", block=block)
                farm = r["vp.farmingAddress"]
                if isinstance(farm, str):
                    r["farm.code_hash"] = h(farm)
                    r["farm.farmingCenter"] = call(farm, "farmingCenter()", block=block)
                    c = r["farm.farmingCenter"]
                    if isinstance(c, str):
                        r["center.code_hash"] = h(c)
                        r["center.eternalFarming"] = call(c, "eternalFarming()", block=block)
                        r["center.virtualPoolAddresses"] = call(c, "virtualPoolAddresses(address)", ["address"], [pool], block=block)
                        r["center.algebraPoolDeployer"] = call(c, "algebraPoolDeployer()", block=block)
        miss = []
        if r["pool.factory"] != p["factory"]:
            miss.append("pool.factory")
        if r["registry.algebraFactory"] != p["factory"]:
            miss.append("registry.algebraFactory")
        if r["registry.pluginByPool"] != r["plugin"]:
            miss.append(f"registry.pluginByPool {r['registry.pluginByPool']} != plugin {r['plugin']}")
        if r["factory.poolDeployer"] != p["deployer"]:
            miss.append("factory.poolDeployer")
        if r["registry.code_hash"] != p["hashes"][0]:
            miss.append(f"registry code hash {r['registry.code_hash']}")
        if not isinstance(gs, list) or not gs[5]:
            miss.append("globalState.unlocked")
        elif gs[3] != p["flags"]:
            miss.append(f"pluginConfig {gs[3]} != {p['flags']}")
        if r["factory.poolByPair"] != pool:
            miss.append(f"factory.poolByPair = {r['factory.poolByPair']} (custom deployer?)")
        if "plugin.pool" in r:
            if r["plugin.pool"] != pool:
                miss.append("plugin.pool")
            if r["pool.fee"] != r["plugin.getCurrentFee"]:
                miss.append(f"pool.fee {r['pool.fee']} != plugin.getCurrentFee {r['plugin.getCurrentFee']}")
            for k in ["plugin.limitOrderManager.hash_ok", "plugin.getSecurityRegistry.hash_ok"]:
                if r.get(k) is False:
                    miss.append(k)
            if "limit.factory" in r and (r["limit.factory"], r["limit.poolDeployer"], r["limit.basePluginFactory"]) != (p["factory"], p["deployer"], p["registry"]):
                miss.append("limit order manager roles")
            if "security.algebraFactory" in r and (r["security.algebraFactory"] != p["factory"] or r["security.getPoolStatus"] != 0):
                miss.append(f"security {r['security.algebraFactory']} status {r['security.getPoolStatus']}")
            if "vp.plugin" in r:
                if r["vp.plugin"] != r["plugin"]:
                    miss.append("virtual pool plugin")
                if r.get("farm.code_hash") != p["hashes"][3]:
                    miss.append(f"farm code hash {r.get('farm.code_hash')}")
                if r.get("center.code_hash") != p["hashes"][4]:
                    miss.append(f"center code hash {r.get('center.code_hash')}")
                if (r.get("center.eternalFarming"), r.get("center.virtualPoolAddresses"), r.get("center.algebraPoolDeployer")) != (r.get("vp.farmingAddress"), r.get("plugin.incentive"), p["deployer"]):
                    miss.append("farming center roles")
        r["mismatch"] = miss
        rows.append(r)
    return {"profile": p, "pools": rows, "logs_error": err}


def pancake_gas(block):
    pool, lens, mc = ("0x72ab388e2e2f6facef59e3c3fa2c4e29011c2d38", "0x9a489505a00ce272eaa5e07dba6491314cae3796",
                      "0xca11bde05977b3631167028862be2a173976ca11")
    s0 = call(pool, "slot0()", out=("uint160", "int24", "uint16", "uint16", "uint16", "uint32", "bool"), block=block)
    spacing = call(pool, "tickSpacing()", out=("int24",), block=block)
    fee = call(pool, "fee()", out=("uint24",), block=block)
    tick = s0[1]
    pct = 0.70
    up = math.ceil(math.log(1 + pct) / math.log(1.0001))
    down = math.ceil(-math.log(1 - pct) / math.log(1.0001))
    per_word = 256 * spacing
    n = (max(up, down) + per_word - 1) // per_word + 1
    compressed = tick // spacing
    w = compressed >> 8
    words = list(range(w - n, w + n + 1))
    calls = [(lens, True, sel("getPopulatedTicksInWord(address,int16)") + encode(["address", "int16"], [pool, x])) for x in words]

    def agg(part):
        data = "0x" + (sel("aggregate3((address,bool,bytes)[])") + encode(["(address,bool,bytes)[]"], [part])).hex()
        e = rpc("eth_estimateGas", [{"to": mc, "data": data}, block])
        c = rpc("eth_call", [{"to": mc, "data": data, "gas": hex(50_000_000)}, block])
        return {"calls": len(part), "estimateGas": e.get("result") and int(e["result"], 16), "estimate_error": e.get("error"),
                "call_50m_error": c.get("error"), "call_50m_ok": "result" in c}

    full = agg(calls)
    half = len(calls) // 2
    # Деление пополам до частей, которые влезают в 50 000 000 (как node/multicall_split.rs): [начало, конец, влезла].
    parts, todo = [], [(0, len(calls))]
    while todo:
        a, b = todo.pop(0)
        r = agg(calls[a:b])
        if r["call_50m_ok"] or b - a < 2:
            parts.append({"from": a, "to": b, "ok": r["call_50m_ok"], "estimateGas": r["estimateGas"],
                          "error": r["call_50m_error"]})
        else:
            m = a + (b - a) // 2
            todo += [(a, m), (m, b)]
    return {"pool": pool, "fee": fee, "tickSpacing": spacing, "tick": tick, "band_pct": 70, "words_each_side": n,
            "words": len(words), "full": full, "first_half": agg(calls[:half]), "second_half": agg(calls[half:]),
            "split_parts": parts}


def extra(block):
    """Хеши runtime новых реализаций Nami (beacon обновлён после блока 62262756) и пулы Treble Spot из GeckoTerminal."""
    out = {}
    for a in ["0x1dec404fd7431b2a05b9c57600e44f2969a8cf2e", "0x3c39da2fa3c0319e7bef3b556a2e2bf3bd1c33b1",
              "0xd1dfa0aede1dd17153457d8d8c7c042b8e37a642", "0x1ba180dba695cf489a111f1d4cb71d262ce44d8b"]:
        c = code(a, block)
        out[a] = {"code_hash": "0x" + keccak(c).hex(), "size": len(c)}
    for dex in ["treble-spot", "treble", "treble-v4", "treble-swap"]:
        out["gecko:" + dex] = gecko_pools(dex)
    return out


def main():
    if len(sys.argv) > 2 and sys.argv[2] == "extra":
        number, bhash = head()
        OUT.update({"block": number, "block_hash": bhash, "extra": extra(hex(number))})
        open(sys.argv[1], "w", encoding="utf-8").write(json.dumps(OUT, ensure_ascii=False, indent=1))
        return
    number, bhash = head()
    tag = hex(number)
    OUT["block"] = number
    OUT["block_hash"] = bhash
    OUT["chain_id"] = int(rpc("eth_chainId", [])["result"], 16)
    for name, f in [("pancake_v3_gas", lambda: pancake_gas(tag)), ("nami", lambda: nami(tag)),
                    ("quickswap_v4_base", lambda: quickswap(tag)), ("treble_spot", lambda: treble(tag, number))]:
        try:
            OUT[name] = f()
        except Exception as e:  # noqa: BLE001 — часть не записалась: причина в итоге
            OUT[name] = {"error": repr(e)}
    text = json.dumps(OUT, ensure_ascii=False, indent=1, default=str)
    if len(sys.argv) > 1:
        open(sys.argv[1], "w", encoding="utf-8").write(text)
    print(text)


if __name__ == "__main__":
    main()
