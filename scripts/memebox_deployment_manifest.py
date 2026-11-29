"""Карточка неподписанного CREATE MemeboxAdapter на Base (ui/src/assets/memebox-base.json).

Что делает: берёт сборку contracts/MemeboxAdapter.sol (contracts/build-hanji.mjs), подставляет адрес фабрики Memebox
в единственный immutable `factory`, сверяет полученный runtime с принятой записью исполнения
(tests/data/first_run_dex_2026-11-26/memebox_base_module.json — 16 исполнений модулем и V5 на двух рынках) и с профилем
memebox-base (config/first_run_dex.json: dex.factory, dex.factory_runtime_hash, dex.module_runtime_hashes).
Совпало — пишет карточку; не совпало — ошибка, карточки нет.
Кто вызывает: вручную и тест tests/memebox_deploy_card.rs (сверка карточки со сборкой в CI).
От чего зависит: eth_abi, eth_utils; формат карточки — ui/src/lib/singleFactoryDeploy.js.
"""
import argparse
import hashlib
import json
from pathlib import Path

from eth_abi import encode
from eth_utils import keccak

ROOT = Path(__file__).resolve().parents[1]


def manifest(record, compiled, profile):
    """Принимает запись модуля, сборку solc и профиль DEX. Возвращает карточку. Ошибки: ValueError при расхождении."""
    factory = record["factory"]
    if profile["dex.factory"] != factory or record["chain"] != 8453:
        raise ValueError("фабрика или сеть записи и профиля расходятся")
    role = encode(["address"], [factory])
    deploy = bytes.fromhex(compiled["creation"]) + role
    code = bytearray.fromhex(compiled["runtime"])
    groups = list(compiled["immutableReferences"].values())
    if len(groups) != 1 or not groups[0]:
        raise ValueError("ожидается ровно один immutable: factory")
    for entry in groups[0]:
        start, length = entry["start"], entry["length"]
        if length != len(role) or any(code[start:start + length]):
            raise ValueError("неожиданная ячейка immutable")
        code[start:start + length] = role
    runtime = "0x" + keccak(bytes(code)).hex()
    if runtime != record["module_hash"] or runtime not in profile["dex.module_runtime_hashes"]:
        raise ValueError("runtime сборки не совпал с принятой записью или профилем")
    return dict(kind="memebox_v5", chainId=8453, factory=factory, factoryHash=profile["dex.factory_runtime_hash"],
                sourceBlock=record["selector"]["blockHash"], data="0x" + deploy.hex(), runtimeKeccak=runtime,
                creationSha256=hashlib.sha256(deploy).hexdigest(), runtimeSha256=hashlib.sha256(bytes(code)).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiled", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    profiles = json.loads((ROOT / "config/first_run_dex.json").read_text("utf8"))
    settings = next(r["settings"] for r in profiles if r["id"] == "memebox-base" and r.get("chain_id") == 8453)
    record = json.loads((ROOT / "tests/data/first_run_dex_2026-11-26/memebox_base_module.json").read_text("utf8"))
    card = manifest(record, json.loads(args.compiled.read_bytes()), settings)
    args.output.write_text(json.dumps(card, indent=2) + "\n", encoding="utf8")
