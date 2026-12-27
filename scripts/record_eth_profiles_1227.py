"""Решение 702: действующий код ролей Nami, LambdaClass и расширений Ekubo V3 на финализированном блоке Ethereum.

Пишет tests/data/eth_profiles_2026-12-27.json: блок, ответы beacon.implementation() / plugin.extension(), слот реализации
EIP-1967 роутера LambdaClass, размер и keccak256 кода каждого адреса. Узел — любой публичный RPC Ethereum (аргумент).
"""
import json
import pathlib
import sys

import requests
from eth_utils import keccak

ROOT = pathlib.Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/data/eth_profiles_2026-12-27.json"
SLOT = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"
NAMI_POOL = "0x152cfc187a0c0695eb946c3a2f0a8c6604f0026d"  # tests/data/first_run_dex_2026-11-26/nami_ethereum.json


def main(url):
    def rpc(method, params):
        r = requests.post(url, json={"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, timeout=30)
        r.raise_for_status()
        body = r.json()
        if "result" not in body:
            raise SystemExit(f"{method}: {body}")
        return body["result"]

    head = rpc("eth_getBlockByNumber", ["finalized", False])
    if int(rpc("eth_chainId", []), 16) != 1:
        raise SystemExit("узел не Ethereum")
    at = {"blockHash": head["hash"], "requireCanonical": True}
    contracts = {}

    def code(address):
        raw = bytes.fromhex(rpc("eth_getCode", [address, at])[2:])
        if not raw:
            raise SystemExit("нет кода " + address)
        contracts[address] = {"bytes": len(raw), "keccak256": "0x" + keccak(raw).hex()}
        return address

    def view(to, signature):
        data = "0x" + keccak(text=signature)[:4].hex()
        return "0x" + rpc("eth_call", [{"to": to, "data": data}, at])[-40:]

    advice = json.loads((ROOT / "config/first_run_dex.json").read_text())
    mine = {r["id"]: r["settings"] for r in advice if r["chain_id"] == 1}
    nami = mine["nami"]
    plugin = view(NAMI_POOL, "plugin()")
    roles = {
        "nami": {
            "beacon": nami["dex.plugin_beacon"],
            "plugin": plugin,
            "implementation": code(view(nami["dex.plugin_beacon"], "implementation()")),
            "extension": code(view(plugin, "extension()")),
        },
        "lambda": {},
    }
    for name in ("goliath", "kaliber", "taurus"):
        rows = {}
        for line in mine[f"{name}-lambda-ethereum"]["dex.propamm_roles"]:
            role, address = line.split()[:2]
            code(address)
            live = "0x" + rpc("eth_getStorageAt", [address, SLOT, at])[-40:]
            rows[role] = {"address": address, "implementation": code(live) if int(live, 16) else None}
        roles["lambda"][name] = rows
    ekubo = mine["ekubo-v3-ethereum"]
    roles["ekubo"] = [
        code(a)
        for a in [ekubo["dex.ekubo_core"], ekubo["dex.ekubo_mev_capture"], ekubo["dex.ekubo_oracle"]]
        + ekubo["dex.ekubo_boosted_fees"] + ekubo["dex.ekubo_twamm"]
    ]
    out = {"chain_id": 1, "block": int(head["number"], 16), "selector": at, "roles": roles, "contracts": contracts}
    OUT.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")


if __name__ == "__main__":
    main(sys.argv[1])
