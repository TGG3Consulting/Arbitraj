"""Карточка неподписанного CREATE PmmExecutor в BSC (ui/src/assets/pmm-bsc.json, решение 504).

Что делает: берёт сборку contracts/PmmExecutor.sol (contracts/build-hanji.mjs, с immutableNames по AST), кодирует
аргументы конструктора из config/pmm_bsc.json (chainId, роутер и хранилище ElfomoFi, монеты ElfomoFi, пул LunarBase,
встречная монета, обёртка нативной монеты), подставляет значения immutable в runtime и считает keccak256 runtime и PC
инструкций PUSH32 ролей ELFOMO / VAULT / LUNAR — строки dex.pmm_module_bindings (pools/pmm_binding.rs).
Если в config/pmm_bsc.json уже записаны module_runtime_hashes / pmm_module_bindings — сверяет их с расчётом.
Кто вызывает: GitHub Actions (задание pmm-bsc-card: карточка + diff с ui/src/assets/pmm-bsc.json) и
scripts/record_pmm_executor_bsc.py. От чего зависит: eth_abi, eth_utils; формат — ui/src/lib/pmmDeploy.js.
"""
import argparse
import hashlib
import json
from pathlib import Path

from eth_abi import encode
from eth_utils import keccak

ROOT = Path(__file__).resolve().parents[1]
ROLES = {"CHAIN": "chain", "ELFOMO": "elfomo", "VAULT": "vault", "LUNAR": "lunar", "COUNTER": "counter", "WRAPPED": "wrapped"}


def roles(cfg):
    """Принимает config/pmm_bsc.json. Возвращает аргументы конструктора по именам. Ошибки: KeyError/ValueError."""
    e, l = cfg["profiles"]["elfomofi-bsc"], cfg["profiles"]["lunarbase-bsc"]
    if e["dex.pmm_counter"] != l["dex.pmm_counter"] or l["dex.pmm_base_tokens"] != [cfg["wrapped"]]:
        raise ValueError("встречная монета рынков или нативная сторона LunarBase расходятся")
    return dict(chain=cfg["chain_id"], elfomo=e["dex.pmm_pool"], vault=e["dex.vault"], bases=e["dex.pmm_base_tokens"],
                lunar=l["dex.pmm_pool"], counter=e["dex.pmm_counter"], wrapped=cfg["wrapped"])


def card(compiled, cfg, check=True):
    """Принимает сборку solc и config/pmm_bsc.json. Возвращает карточку. Ошибки: ValueError при расхождении."""
    r = roles(cfg)
    args = encode(["uint256", "address", "address", "address[]", "address", "address", "address"],
                  [r["chain"], r["elfomo"], r["vault"], r["bases"], r["lunar"], r["counter"], r["wrapped"]])
    deploy = bytes.fromhex(compiled["creation"]) + args
    code = bytearray.fromhex(compiled["runtime"])
    names = compiled["immutableNames"]
    first = {}
    if sorted(names[k] for k in compiled["immutableReferences"]) != sorted(ROLES):
        raise ValueError("набор immutable сборки отличается от ролей PmmExecutor")
    for key, refs in compiled["immutableReferences"].items():
        name = names[key]
        value = r[ROLES[name]]
        word = encode(["uint256"], [value]) if name == "CHAIN" else encode(["address"], [value])
        for ref in refs:
            start, length = ref["start"], ref["length"]
            if length != 32 or any(code[start:start + 32]) or code[start - 1] != 0x7F:
                raise ValueError(f"неожиданная ячейка immutable {name}")
            code[start:start + 32] = word
        first[name] = min(ref["start"] for ref in refs) - 1
    runtime = "0x" + keccak(bytes(code)).hex()
    bindings = {"elfomofi-bsc": f"{runtime} {first['ELFOMO']} {first['VAULT']}", "lunarbase-bsc": f"{runtime} {first['LUNAR']}"}
    for dex, row in bindings.items():
        p = cfg["profiles"][dex]
        if check and "dex.module_runtime_hashes" in p and (runtime not in p["dex.module_runtime_hashes"] or row not in p["dex.pmm_module_bindings"]):
            raise ValueError(f"{dex}: runtime или привязка сборки не совпали с config/pmm_bsc.json")
    return dict(kind="pmm_executor", chainId=r["chain"], elfomo=r["elfomo"], vault=r["vault"], lunar=r["lunar"],
                counter=r["counter"], wrapped=r["wrapped"], bases=r["bases"],
                elfomoHash=cfg["profiles"]["elfomofi-bsc"]["dex.pmm_runtime_hashes"][0],
                lunarProxyHash=cfg["profiles"]["lunarbase-bsc"]["dex.pmm_runtime_hashes"][0],
                lunarImplementation=cfg["profiles"]["lunarbase-bsc"]["dex.pool_implementation"],
                lunarImplementationHash=cfg["profiles"]["lunarbase-bsc"]["dex.pmm_runtime_hashes"][1],
                compiler=compiled["solc"], data="0x" + deploy.hex(), runtimeKeccak=runtime, bindings=bindings,
                creationSha256=hashlib.sha256(deploy).hexdigest(), runtimeSha256=hashlib.sha256(bytes(code)).hexdigest(),
                runtime="0x" + bytes(code).hex())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiled", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--fresh", action="store_true", help="не сверять с записанными в config/pmm_bsc.json хешем и привязками")
    a = parser.parse_args()
    cfg = json.loads((ROOT / "config/pmm_bsc.json").read_text("utf8"))
    result = card(json.loads(a.compiled.read_bytes()), cfg, check=not a.fresh)
    result.pop("runtime")
    a.output.write_text(json.dumps(result, indent=2) + "\n", encoding="utf8")
    print(result["runtimeKeccak"], result["bindings"])
