"""Карточка неподписанного CREATE RouterLedgerAdapter в Ethereum (ui/src/assets/router-ledger-ethereum.json), решение 580.

Что делает: берёт сборку contracts/RouterLedgerAdapter.sol (contracts/build-hanji.mjs, с именами immutable по AST),
подставляет четыре неизменяемых — FACTORY, ROUTER, VAULT, ROUTER_HASH — из профиля sashimiswap
(config/first_run_dex.json: dex.factory, dex.router = Router02 вида наблюдения, dex.router_runtime_hash) и записи реестра
(tests/data/first_run_dex_2026-11-26/sashimi_ethereum_registry.json.gz: фабрика, Router02, код Router02, хранилище vault),
сверяет профиль с записью и полученный runtime — с dex.module_runtime_hashes профиля. Совпало — пишет карточку;
не совпало — ошибка с вычисленным хешем, карточки нет.
Кто вызывает: работа CI router-ledger-card (.github/workflows/tests.yml) — сравнивает карточку с файлом; вручную.
От чего зависит: eth_abi, eth_utils; формат карточки — ui/src/lib/routerLedgerDeploy.js.
"""
import argparse
import gzip
import hashlib
import json
from pathlib import Path

from eth_abi import encode
from eth_utils import keccak

ROOT = Path(__file__).resolve().parents[1]
RECORD = "tests/data/first_run_dex_2026-11-26/sashimi_ethereum_registry.json.gz"
ROLES = ("FACTORY", "ROUTER", "VAULT", "ROUTER_HASH")


def manifest(record, compiled, profile):
    """Принимает запись реестра, сборку solc и профиль DEX. Возвращает карточку. Ошибки: ValueError при расхождении."""
    low = lambda v: v.lower()
    factory, router, vault = low(record["factory"]), low(record["origin"]["router"]), low(record["vault"])
    router_hash = low(record["origin"]["router_runtime"])
    if (low(profile["dex.factory"]), low(profile["dex.router"]), low(profile["dex.router_runtime_hash"])) != (
            factory, router, router_hash):
        raise ValueError("фабрика, Router02 или код Router02 записи и профиля расходятся")
    values = {"FACTORY": encode(["address"], [factory]), "ROUTER": encode(["address"], [router]),
              "VAULT": encode(["address"], [vault]), "ROUTER_HASH": bytes.fromhex(router_hash[2:])}
    names = compiled["immutableNames"]
    refs = compiled["immutableReferences"]
    if sorted(names.get(k) for k in refs) != sorted(ROLES):
        raise ValueError("ожидаются ровно четыре immutable: " + ", ".join(ROLES))
    code = bytearray.fromhex(compiled["runtime"])
    for key, entries in refs.items():
        word = values[names[key]]
        for entry in entries:
            start, length = entry["start"], entry["length"]
            if length != 32 or any(code[start:start + length]):
                raise ValueError("неожиданная ячейка immutable")
            code[start:start + length] = word
    args = encode(["address", "address", "address", "bytes32"], [factory, router, vault, bytes.fromhex(router_hash[2:])])
    deploy = bytes.fromhex(compiled["creation"]) + args
    runtime = "0x" + keccak(bytes(code)).hex()
    if runtime not in [low(h) for h in profile.get("dex.module_runtime_hashes", [])]:
        raise ValueError(f"runtime сборки {runtime} не входит в dex.module_runtime_hashes профиля sashimiswap")
    return dict(kind="v2_router_ledger_v5", chainId=1, factory=factory, router=router, vault=vault,
                routerHash=router_hash, sourceBlock=record["selector"]["blockHash"], data="0x" + deploy.hex(),
                runtimeKeccak=runtime, creationSha256=hashlib.sha256(deploy).hexdigest(),
                runtimeSha256=hashlib.sha256(bytes(code)).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiled", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    profiles = json.loads((ROOT / "config/first_run_dex.json").read_text("utf8"))
    settings = next(r["settings"] for r in profiles if r["id"] == "sashimiswap" and r.get("chain_id") == 1)
    record = json.loads(gzip.decompress((ROOT / RECORD).read_bytes()))
    card = manifest(record, json.loads(args.compiled.read_bytes()), settings)
    args.output.write_text(json.dumps(card, indent=2) + "\n", encoding="utf8")
