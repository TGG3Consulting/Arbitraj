#!/usr/bin/env python3
"""Treble Spot: привязка пулов с AlgebraBasePluginV1 к фабрике плагинов по умолчанию (29.11.2026).

Что делает (только чтение eth_call / eth_getCode): берёт из tests/data/base_treble_shapes_2026-11-29.json.gz пулы
Treble Spot, не прошедшие форму pools/treble_spot.rs, и на свежем блоке читает defaultPluginFactory() фабрики, код и
algebraFactory() этой фабрики плагинов, её pluginByPool(pool) по каждому пулу, а у плагина — pool(), getCurrentFee(),
incentive(), feeConfig(), код; у пула — fee(), globalState(), liquidity(). Плюс Sourcify (официальный реестр
исходников) по фабрике плагинов и одному плагину: имя контракта, неизменяемые значения (immutables).
Узел — секрет BASE_ARCHIVE_RPC (значение не печатается). Итог — JSON (первый аргумент).
"""
import gzip
import json
import sys
from pathlib import Path

import requests

import importlib.util

sys.path.insert(0, str(Path(__file__).resolve().parent))
_spec = importlib.util.spec_from_file_location("shapes", Path(__file__).resolve().parent / "record_base_treble_shapes_2026-11-29.py")
shapes_mod = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(shapes_mod)
call, code_info, rpc = shapes_mod.call, shapes_mod.code_info, shapes_mod.rpc

ROOT = Path(__file__).resolve().parents[1]


def sourcify(a):
    """Sourcify v2: имя, совпадение и immutables адреса. Ошибка — {"error": тип}."""
    try:
        j = requests.get(f"https://sourcify.dev/server/v2/contract/8453/{a}?fields=compilation,immutableReferences,"
                         "runtimeBytecode.transformationValues", timeout=30).json()
        return {"match": j.get("match"), "name": (j.get("compilation") or {}).get("fullyQualifiedName"),
                "immutables": ((j.get("runtimeBytecode") or {}).get("transformationValues") or {}).get("immutables")}
    except Exception as e:  # noqa: BLE001
        return {"error": type(e).__name__}


def main():
    shapes = json.loads(gzip.decompress((ROOT / "tests/data/base_treble_shapes_2026-11-29.json.gz").read_bytes()))
    spot = shapes["treble-spot"]
    factory = spot["profile"]["dex.factory"]
    number = int(rpc("eth_getBlockByNumber", ["latest", False])["result"]["number"], 16) - 3
    bh = rpc("eth_getBlockByNumber", [hex(number), False])["result"]["hash"]
    blk = {"blockHash": bh}
    out = {"block": number, "block_hash": bh}
    pf = call(factory, "defaultPluginFactory()", block=blk)
    out["defaultPluginFactory"] = pf
    out["pluginFactory.code"] = code_info(pf, blk)
    out["pluginFactory.algebraFactory"] = call(pf, "algebraFactory()", block=blk)
    out["pluginFactory.farmingAddress"] = call(pf, "farmingAddress()", block=blk)
    out["pluginFactory.defaultFeeConfiguration"] = call(
        pf, "defaultFeeConfiguration()", out=("uint16", "uint16", "uint32", "uint32", "uint16", "uint16", "uint16"), block=blk)
    rows = []
    for r in spot["pools"]:
        if not r["mismatch"]:
            continue
        pool, plug = r["pool"], r["plugin"]
        x = {"pool": pool, "plugin": plug}
        x["pluginFactory.pluginByPool"] = call(pf, "pluginByPool(address)", ["address"], [pool], block=blk)
        x["plugin.code"] = code_info(plug, blk)
        x["plugin.pool"] = call(plug, "pool()", block=blk)
        x["plugin.getCurrentFee"] = call(plug, "getCurrentFee()", out=("uint16",), block=blk)
        x["plugin.incentive"] = call(plug, "incentive()", block=blk)
        x["pool.fee"] = call(pool, "fee()", out=("uint16",), block=blk)
        x["pool.globalState"] = call(pool, "globalState()", out=("uint160", "int24", "uint16", "uint8", "uint16", "bool"), block=blk)
        x["pool.liquidity"] = call(pool, "liquidity()", out=("uint128",), block=blk)
        rows.append(x)
    out["pools"] = rows
    first = next((x["plugin"] for x in rows if x["plugin.code"]["size"]), None)
    out["sourcify"] = {pf: sourcify(pf), **({first: sourcify(first)} if first else {})}
    Path(sys.argv[1]).write_text(json.dumps(out, ensure_ascii=False, indent=1, default=str), encoding="utf-8")
    bound = sum(1 for x in rows if x["pluginFactory.pluginByPool"] == x["plugin"])
    print(json.dumps({"block": number, "defaultPluginFactory": pf, "code": out["pluginFactory.code"],
                      "algebraFactory": out["pluginFactory.algebraFactory"], "pools": len(rows), "bound": bound,
                      "sourcify": out["sourcify"]}, default=str)[:4000])
    for x in rows:
        if x["pluginFactory.pluginByPool"] != x["plugin"]:
            print("unbound", x["pool"], x["plugin"], x["pluginFactory.pluginByPool"], x["plugin.code"])


if __name__ == "__main__":
    main()
