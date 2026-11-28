#!/usr/bin/env python3
"""Проверка формы всех пулов Treble Spot и Treble V4 на Base (29.11.2026, ветка claude/settle-base-treble-memebox).

Что делает (только чтение: eth_call, eth_getCode, eth_getLogs, eth_getTransactionCount, без отправки):
- полный реестр пулов двух фабрик Treble берётся тем же способом, что scripts/record_treble_spot_registry.py
  (счётчик CREATE у AlgebraPoolDeployer + события Pool/CustomPool фабрики, каждое подтверждено getter фабрики);
- по каждому пулу Treble Spot повторяет шаги pools/treble_spot.rs fee() по порядку, по каждому пулу Treble V4 —
  шаги pools/base_plugin_v1.rs check() (вариант TrebleIntegral); пишет все прочитанные значения и все расхождения
  с профилем config/first_run_dex.json (не только первое);
- для расходящихся ролей пишет хеш runtime и размер кода, чтобы сверить с верифицированным исходником.
Узел — секрет BASE_ARCHIVE_RPC (значение не печатается). Итог — JSON в файл первого аргумента.
Кто вызывает: временный workflow probe (ветка claude/probe-*), вручную.
От чего зависит: scripts/record_treble_spot_registry.py (registry), config/first_run_dex.json (профили).
"""
import base64
import gzip
import json
import os
import sys
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import requests
from eth_abi import decode, encode
from eth_utils import keccak, to_checksum_address

sys.path.insert(0, str(Path(__file__).resolve().parent))
import record_treble_spot_registry as reg  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
RPC = os.environ["BASE_ARCHIVE_RPC"]
# Чтения состояния реестра — тем же узлом (публичный запасной отвечал 429 на втором реестре).
reg.STATE = RPC
_batch = reg.batch


def patient_batch(session, method, args):
    """reg.batch с повтором после отказа узла (429 и сетевые сбои). Ошибки: последняя после шести попыток."""
    for attempt in range(6):
        try:
            return _batch(session, method, args)
        except Exception:  # noqa: BLE001
            if attempt == 5:
                raise
            time.sleep(5 + attempt * 5)


reg.batch = patient_batch
ZERO = "0x" + "00" * 20


def rpc(method, params):
    """Один запрос JSON-RPC с повтором при сетевой ошибке. Возвращает тело ответа (result или error)."""
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    last = ""
    for attempt in range(6):
        try:
            req = urllib.request.Request(RPC, body, {"content-type": "application/json"})
            with urllib.request.urlopen(req, timeout=60) as r:
                out = json.loads(r.read())
            if "error" in out and out["error"].get("code") == 429:
                time.sleep(2 + attempt * 2)
                continue
            return out
        except urllib.error.HTTPError as e:
            last = f"HTTP {e.code}"
            time.sleep(2 + attempt * 2)
        except Exception as e:  # noqa: BLE001 — сеть: повтор
            last = type(e).__name__
            time.sleep(2 + attempt * 2)
    return {"error": {"message": "сеть: " + last}}


def call(to, sig, types=(), args=(), out=("address",), block=None):
    """eth_call по сигнатуре. Возвращает значение (адреса — в нижнем регистре) или {"error": ...}."""
    data = "0x" + (keccak(text=sig)[:4] + encode(list(types), list(args))).hex()
    r = rpc("eth_call", [{"to": to, "data": data}, block])
    if "error" in r:
        return {"error": r["error"]}
    raw = bytes.fromhex(r["result"][2:])
    try:
        v = decode(list(out), raw)
    except Exception as e:  # noqa: BLE001
        return {"error": {"message": "не по ABI: " + str(e), "raw": r["result"]}}
    v = [to_checksum_address(x).lower() if t == "address" else x for t, x in zip(out, v)]
    return v[0] if len(v) == 1 else v


def code_info(addr, block):
    """Хеш runtime и размер кода адреса. Возвращает {"hash", "size"}."""
    r = rpc("eth_getCode", [addr, block])
    c = bytes.fromhex(r.get("result", "0x")[2:])
    return {"hash": "0x" + keccak(c).hex(), "size": len(c)}


def create2(deployer, a, b, h):
    """Адрес пула Algebra по CREATE2 (pools/verify_algebra_dir.rs pool_address)."""
    t0, t1 = sorted([a, b])
    salt = keccak(encode(["address", "address"], [t0, t1]))
    raw = keccak(b"\xff" + bytes.fromhex(deployer[2:]) + salt + bytes.fromhex(h[2:]))
    return "0x" + raw[12:].hex()


def addr(v):
    return v if isinstance(v, str) else None


def extras(r, pool, plug, f, blk):
    """Происхождение плагина (для отличающейся формы): фабрика плагина, её код и привязки, ликвидность пула."""
    r["plugin.pluginFactory"] = call(plug, "pluginFactory()", block=blk)
    r["factory.defaultPluginFactory"] = call(f, "defaultPluginFactory()", block=blk)
    r["pool.liquidity"] = call(pool, "liquidity()", out=("uint128",), block=blk)
    r["plugin.feeConfig"] = call(plug, "feeConfig()", out=("uint16", "uint16", "uint32", "uint32", "uint16", "uint16", "uint16"), block=blk)
    r["plugin.isPluginInitialized"] = call(plug, "isPluginInitialized()", out=("bool",), block=blk)
    pf = addr(r["plugin.pluginFactory"])
    if pf and pf != ZERO:
        r["pluginFactory.code"] = code_info(pf, blk)
        r["pluginFactory.algebraFactory"] = call(pf, "algebraFactory()", block=blk)
        r["pluginFactory.pluginByPool"] = call(pf, "pluginByPool(address)", ["address"], [pool], block=blk)
        r["pluginFactory.farmingAddress"] = call(pf, "farmingAddress()", block=blk)


def spot(pool, row, p, blk):
    """Шаги pools/treble_spot.rs fee(); пишет значения и список расхождений в порядке кода."""
    f, regy, dep = p["dex.factory"], p["dex.plugin_factory"], p["dex.algebra_pool_deployer"]
    hs = p["dex.plugin_runtime_hashes"]
    r, miss = {"pool": pool, "registry": row}, []
    r["registry.code"] = code_info(regy, blk)
    if r["registry.code"]["hash"] != hs[0]:
        miss.append("plain(registry) хеш")
    for k, to, sig, a in [("owner", pool, "factory()", ()), ("token0", pool, "token0()", ()), ("token1", pool, "token1()", ()),
                          ("plugin", pool, "plugin()", ()), ("registry.algebraFactory", regy, "algebraFactory()", ()),
                          ("registry.pluginByPool", regy, "pluginByPool(address)", (pool,)),
                          ("factory.poolDeployer", f, "poolDeployer()", ())]:
        r[k] = call(to, sig, ["address"] * len(a), a, block=blk)
    r["globalState"] = call(pool, "globalState()", out=("uint160", "int24", "uint16", "uint8", "uint16", "bool"), block=blk)
    gs = r["globalState"] if isinstance(r["globalState"], list) else None
    x, y, plug = addr(r["token0"]), addr(r["token1"]), addr(r["plugin"])
    for cond, name in [(r["owner"] != f, "pool.factory"), (not x or x == ZERO or not y or x >= y, "token0/token1"),
                       (r["registry.algebraFactory"] != f, "registry.algebraFactory"),
                       (r["registry.pluginByPool"] != plug, "registry.pluginByPool != plugin"),
                       (not plug or plug == ZERO, "plugin = 0"), (r["factory.poolDeployer"] != dep, "factory.poolDeployer"),
                       (not gs or not gs[5], "globalState.unlocked"),
                       (gs is not None and gs[3] != 0xD7, f"pluginConfig {gs[3] if gs else None} != 215")]:
        if cond:
            miss.append(name)
    if x and y:
        r["create2_default"] = any(create2(dep, x, y, h) == pool for h in p["dex.pool_code_hashes"])
        if not r["create2_default"]:
            miss.append("CREATE2 не по deployer по умолчанию (custom deployer)")
        r["factory.poolByPair"] = call(f, "poolByPair(address,address)", ["address"] * 2, [x, y], block=blk)
        if row.get("deployer", ZERO) != ZERO:
            r["factory.customPoolByPair"] = call(f, "customPoolByPair(address,address,address)", ["address"] * 3,
                                                 [row["deployer"], x, y], block=blk)
        if r["create2_default"] and r["factory.poolByPair"] != pool:
            miss.append("factory.poolByPair != pool")
    if plug and plug != ZERO:
        r["plugin.code"] = code_info(plug, blk)
        extras(r, pool, plug, f, blk)
        r["plugin.pool"] = call(plug, "pool()", block=blk)
        r["pool.fee"] = call(pool, "fee()", out=("uint16",), block=blk)
        r["plugin.getCurrentFee"] = call(plug, "getCurrentFee()", out=("uint16",), block=blk)
        for k, sig in [("limit", "limitOrderManager()"), ("security", "getSecurityRegistry()"), ("incentive", "incentive()")]:
            r["plugin." + k] = call(plug, sig, block=blk)
        if r["plugin.pool"] != pool:
            miss.append("plugin.pool != pool")
        if r["pool.fee"] != r["plugin.getCurrentFee"]:
            miss.append(f"pool.fee {r['pool.fee']} != getCurrentFee {r['plugin.getCurrentFee']}")
        lim, sec, vp = addr(r["plugin.limit"]), addr(r["plugin.security"]), addr(r["plugin.incentive"])
        if lim is None or sec is None or vp is None:
            miss.append("роль плагина не читается")
        if lim and lim != ZERO:
            r["limit.code"] = code_info(lim, blk)
            r["limit.roles"] = [call(lim, s, block=blk) for s in ("factory()", "poolDeployer()", "basePluginFactory()")]
            if r["limit.code"]["hash"] != hs[1]:
                miss.append("limit хеш")
            if r["limit.roles"] != [f, dep, regy]:
                miss.append("limit роли")
        if sec and sec != ZERO:
            r["security.code"] = code_info(sec, blk)
            r["security.algebraFactory"] = call(sec, "algebraFactory()", block=blk)
            r["security.getPoolStatus"] = call(sec, "getPoolStatus(address)", ["address"], [pool], out=("uint8",), block=blk)
            if r["security.code"]["hash"] != hs[2]:
                miss.append("security хеш")
            if r["security.algebraFactory"] != f or r["security.getPoolStatus"] != 0:
                miss.append(f"security роли/статус {r['security.getPoolStatus']}")
        if vp and vp != ZERO:
            r["vp.code"] = code_info(vp, blk)
            r["vp.farmingAddress"] = call(vp, "farmingAddress()", block=blk)
            r["vp.plugin"] = call(vp, "plugin()", block=blk)
            if r["vp.plugin"] != plug:
                miss.append("virtual pool plugin")
            farm = addr(r["vp.farmingAddress"])
            if farm:
                r["farm.code"] = code_info(farm, blk)
                if r["farm.code"]["hash"] != hs[3]:
                    miss.append("farm хеш")
                r["farm.farmingCenter"] = call(farm, "farmingCenter()", block=blk)
                c = addr(r["farm.farmingCenter"])
                if c:
                    r["center.code"] = code_info(c, blk)
                    if r["center.code"]["hash"] != hs[4]:
                        miss.append("center хеш")
                    r["center.roles"] = [call(c, "eternalFarming()", block=blk),
                                         call(c, "virtualPoolAddresses(address)", ["address"], [pool], block=blk),
                                         call(c, "algebraPoolDeployer()", block=blk)]
                    if r["center.roles"] != [farm, vp, dep]:
                        miss.append("center роли")
    r["mismatch"] = miss
    return r


def v4(pool, row, p, blk):
    """Шаги pools/base_plugin_v1.rs check() для варианта TrebleIntegral; значения и расхождения."""
    f, regy = p["dex.factory"], p["dex.plugin_factory"]
    hs = p["dex.plugin_runtime_hashes"]
    r, miss = {"pool": pool, "registry": row}, []
    r["registry.code"] = code_info(regy, blk)
    if r["registry.code"]["hash"] != hs[0]:
        miss.append("plain(registry) хеш")
    for k, to, sig, a in [("owner", pool, "factory()", ()), ("factory.defaultPluginFactory", f, "defaultPluginFactory()", ()),
                          ("registry.algebraFactory", regy, "algebraFactory()", ()), ("deployer", f, "poolDeployer()", ()),
                          ("token0", pool, "token0()", ()), ("token1", pool, "token1()", ()), ("plugin", pool, "plugin()", ()),
                          ("registry.pluginByPool", regy, "pluginByPool(address)", (pool,))]:
        r[k] = call(to, sig, ["address"] * len(a), a, block=blk)
    r["globalState"] = call(pool, "globalState()", out=("uint160", "int24", "uint16", "uint8", "uint16", "bool"), block=blk)
    gs = r["globalState"] if isinstance(r["globalState"], list) else None
    x, y, plug, dep = addr(r["token0"]), addr(r["token1"]), addr(r["plugin"]), addr(r["deployer"])
    c2 = bool(x and y and dep and any(create2(dep, x, y, h) == pool for h in p["dex.pool_code_hashes"]))
    for cond, name in [(r["owner"] != f, "pool.factory"), (r["registry.algebraFactory"] != f, "registry.algebraFactory"),
                       (r["factory.defaultPluginFactory"] != regy, "factory.defaultPluginFactory"),
                       (not plug or plug == ZERO, "plugin = 0"), (r["registry.pluginByPool"] != plug, "registry.pluginByPool"),
                       (not gs or not gs[5], "globalState.unlocked"),
                       (gs is not None and gs[3] != 0xD7, f"pluginConfig {gs[3] if gs else None} != 215"),
                       (not x or x == ZERO or not y or x >= y, "token0/token1"), (not c2, "CREATE2")]:
        if cond:
            miss.append(name)
    if x and y and plug and plug != ZERO:
        r["plugin.code"] = code_info(plug, blk)
        r["factory.poolByPair"] = call(f, "poolByPair(address,address)", ["address"] * 2, [x, y], block=blk)
        r["plugin.pool"] = call(plug, "pool()", block=blk)
        r["plugin.incentive"] = call(plug, "incentive()", block=blk)
        r["plugin.getCurrentFee"] = call(plug, "getCurrentFee()", out=("uint16",), block=blk)
        r["pool.fee"] = call(pool, "fee()", out=("uint16",), block=blk)
        for k, sig in [("rebalance", "rebalanceManager()"), ("limit", "limitOrderManager()"), ("security", "getSecurityRegistry()")]:
            r["plugin." + k] = call(plug, sig, block=blk)
        for cond, name in [(r["factory.poolByPair"] != pool, "factory.poolByPair"), (r["plugin.pool"] != pool, "plugin.pool"),
                           (r["plugin.incentive"] != ZERO, f"incentive {r['plugin.incentive']}"),
                           (r["plugin.getCurrentFee"] != r["pool.fee"], f"getCurrentFee {r['plugin.getCurrentFee']} != fee {r['pool.fee']}"),
                           (r["plugin.rebalance"] != ZERO, f"rebalanceManager {r['plugin.rebalance']}")]:
            if cond:
                miss.append(name)
        lim, sec = addr(r["plugin.limit"]), addr(r["plugin.security"])
        if lim and lim != ZERO:
            r["limit.code"] = code_info(lim, blk)
            r["limit.roles"] = [call(lim, s, block=blk) for s in ("factory()", "poolDeployer()", "basePluginFactory()")]
            if r["limit.code"]["hash"] != hs[1] or r["limit.roles"] != [f, dep, regy]:
                miss.append("limit хеш/роли")
        if sec and sec != ZERO:
            r["security.code"] = code_info(sec, blk)
            r["security.algebraFactory"] = call(sec, "algebraFactory()", block=blk)
            r["security.getPoolStatus"] = call(sec, "getPoolStatus(address)", ["address"], [pool], out=("uint8",), block=blk)
            if r["security.code"]["hash"] != hs[2] or r["security.algebraFactory"] != f or r["security.getPoolStatus"] != 0:
                miss.append(f"security хеш/роли/статус {r['security.getPoolStatus']}")
    r["mismatch"] = miss
    return r


def sourcify(out):
    """Статус верификации Sourcify (официальный реестр исходников) по одному адресу на каждый хеш кода плагина и
    каждой фабрике плагина. Возвращает {адрес: {status, name, hash}}."""
    seen, res = {}, {}
    for d in (out.get("treble-spot", {}), out.get("treble-v4", {})):
        for r in d.get("pools", []):
            for a, h in [(r.get("plugin"), (r.get("plugin.code") or {}).get("hash")),
                         (r.get("plugin.pluginFactory"), (r.get("pluginFactory.code") or {}).get("hash"))]:
                if isinstance(a, str) and h and h not in seen:
                    seen[h] = a
    for h, a in seen.items():
        try:
            j = requests.get(f"https://sourcify.dev/server/v2/contract/8453/{a}?fields=compilation", timeout=30).json()
            res[a] = {"hash": h, "match": j.get("match"), "runtimeMatch": j.get("runtimeMatch"),
                      "name": (j.get("compilation") or {}).get("name"), "path": (j.get("compilation") or {}).get("fullyQualifiedName")}
        except Exception as e:  # noqa: BLE001
            res[a] = {"hash": h, "error": type(e).__name__}
    return res


def main():
    profiles = {(x["id"], x.get("chain_id")): x["settings"] for x in json.loads((ROOT / "config/first_run_dex.json").read_text())}
    head = rpc("eth_getBlockByNumber", ["latest", False])["result"]
    number = int(head["number"], 16) - 3
    blk_h = rpc("eth_getBlockByNumber", [hex(number), False])["result"]["hash"]
    tag = {"blockHash": blk_h, "requireCanonical": True}
    out = {"chain_id": int(rpc("eth_chainId", [])["result"], 16), "block": number, "block_hash": blk_h}
    def one(item):
        key, dex, check = item
        p = profiles[(dex, 8453)]
        try:
            directory = reg.registry(requests.Session(), tag, number, reg.DEPLOYMENTS[key])
        except Exception as e:  # noqa: BLE001 — реестр не собран: причина в итоге, дальше нечего проверять
            return dex, {"registry_error": reg.hide(repr(e))[:600]}
        rows = directory["rows"]
        with ThreadPoolExecutor(6) as pool_:
            checked = list(pool_.map(lambda row: check(row["pool"], row, p, {"blockHash": blk_h}), rows))
        return dex, {"profile": p, "creations": directory["creations"], "pool_deployer": directory["pool_deployer"],
                     "pools": checked, "failing": [r["pool"] for r in checked if r["mismatch"]]}
    with ThreadPoolExecutor(2) as both:
        out.update(dict(both.map(one, [("5659", "treble-spot", spot), ("7587", "treble-v4", v4)])))
    out["sourcify"] = sourcify(out)
    text = json.dumps(out, ensure_ascii=False, indent=1, default=str)
    Path(sys.argv[1]).write_text(text, encoding="utf-8")
    print("B64GZ:" + base64.b64encode(gzip.compress(text.encode(), mtime=0)).decode())
    for dex in ("treble-spot", "treble-v4"):
        d = out.get(dex, {})
        print(dex, "pools", len(d.get("pools", [])), "failing", len(d.get("failing", [])), d.get("registry_error", ""))
        for r in d.get("pools", []):
            if r["mismatch"]:
                print(" ", r["pool"], r["mismatch"])


if __name__ == "__main__":
    main()
