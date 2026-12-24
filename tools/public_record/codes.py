"""Файл: tools/public_record/codes.py
Что делает: П8 — код контрактов с публичных узлов для решения о допуске (docs/notes/dex-impl-verify-2026-12-07.md): прокси и
  реализации LunarBase (Base, BSC), пулы и реализации Lista StableSwap (BSC), роутер ElfomoFi (BSC, Base), BrownFiV3Factory
  (Arbitrum), хранилище PancakeSwap Infinity (BSC). У каждого: keccak, длина, слот реализации EIP-1967, селекторы PUSH4
  таблицы переходов, адреса из PUSH20 / PUSH32, у которых на цепи есть код, и есть ли проверенный исходник (Sourcify).
  Пишет tests/data/contract_codes_<дата>/{codes.json, bytecode.json.gz, README.md}.
Кто вызывает: python3 tools/public_record/codes.py. От чего зависит: pub.py, bsc_families.py (sel, adr).
Ошибки: отказ узла — наружу; Sourcify «нет контракта» — "source": null.
"""

import json
import sys

import pub
from bsc_families import adr, get, num

sys.path.insert(0, str(pub.ROOT / "tools/arbitrum_record"))
from camelot_v2 import keccak256  # noqa: E402

SLOT = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"
LIST = {8453: {"LunarBase": "0x0000efc4ec03a7c47d3a38a9be7ff1d52dd01b99", "ElfomoFi": "0xf0f0f0f0fb0d738452efd03a28e8be14c76d5f73"},
        56: {"LunarBase": "0x00007904d186680c709519e71f4dc3e2df8f1b99", "ElfomoFi": "0xf0f0f0f0fb0d738452efd03a28e8be14c76d5f73",
             "Infinity Vault": "0x238a358808379702088667322f80ac48bad5e6c4"},
        42161: {"BrownFiV3Factory": "0xe49805412edfdf4c458b297e7c1534588fa3f1f0"}}
LISTA = "0xde9c8e1536989d8c3817afdabc37c0fb44cb49b4"  # фабрика Lista StableSwap: пулы — swapPairContract(k)


def pushes(code):
    """Операнды PUSH4 перед EQ (таблица переходов) и адреса из PUSH20 / PUSH32. Ошибок нет."""
    raw, i, sels, addrs = bytes.fromhex(code[2:]), 0, [], []
    while i < len(raw):
        n = raw[i] - 0x5F if 0x60 <= raw[i] <= 0x7F else 0
        v = raw[i + 1:i + 1 + n]
        if n == 4 and 0x14 in raw[i + 5:i + 8]:
            sels.append("0x" + v.hex())
        if len(v) == n and (n == 20 or n == 32 and v[:12] == bytes(12) and any(v[12:20])):
            addrs.append("0x" + v[-20:].hex())
        i += 1 + n
    return sorted(set(sels)), sorted(set(addrs))


def main():
    pace, out, codes = pub.Pace(2), {"chains": {}}, {}

    def source(chain, a):
        try:
            d = json.loads(pub.fetch(f"https://sourcify.dev/server/v2/contract/{chain}/{a}", pace, tries=2))
            return {k: d.get(k) for k in ("match", "creationMatch", "runtimeMatch")}
        except pub.Refused as e:
            if "HTTP 404" in str(e):
                return None
            raise

    facts = []
    for chain, book in LIST.items():
        node = pub.Rpc(chain, 3.0)
        node.pin()
        facts.append(f"chainId {chain}: " + pub.source(node))
        rows = {}

        def add(name, a):
            code = node.ok("eth_getCode", [a, node.tag])
            if code == "0x":
                rows[name] = {"address": a, "bytes": 0}
                return
            impl = adr(node.ok("eth_getStorageAt", [a, SLOT, node.tag]))
            sels, addrs = pushes(code)
            has = [x for x in addrs if x != a and node.ok("eth_getCode", [x, node.tag]) != "0x"]
            rows[name] = {"address": a, "bytes": len(code) // 2 - 1, "keccak": "0x" + keccak256(bytes.fromhex(code[2:])).hex(),
                          "implementation": impl if int(impl, 16) else None, "selectors": sels, "contracts_in_code": has,
                          "source": source(chain, a)}
            codes[f"{chain}:{a}"] = code
            if int(impl, 16) and not name.endswith("реализация"):
                add(name + " реализация", impl)

        for name, a in book.items():
            add(name, a)
        if chain == 56:
            for k in range(num(get(node, LISTA, "pairLength()"))):
                p = adr(get(node, LISTA, "swapPairContract(uint256)", k))
                impl = adr(node.ok("eth_getStorageAt", [p, SLOT, node.tag]))
                known = next((n for n, r in rows.items() if r["address"] == impl), None)
                if known:
                    rows[known].setdefault("pools", []).append(p)
                else:
                    add(f"Lista пул {k} реализация", impl)
                    rows[f"Lista пул {k} реализация"]["pools"] = [p]
        out["chains"][chain] = {"block": node.block, "contracts": rows}
        for n, r in rows.items():
            print(chain, n, r["address"], r["bytes"], r.get("keccak", "")[:12], len(r.get("selectors", [])), r.get("contracts_in_code"),
                  (r.get("source") or {}).get("match"), len(r.get("pools", [])), flush=True)
    pub.save(f"contract_codes_{pub.today()}", {"codes.json": out, "bytecode.json": codes}, "Код контрактов DEX (П8)",
             facts + ["Скрипт: tools/public_record/codes.py. source — ответ Sourcify (null — исходника там нет)."], gz=("bytecode.json",))


if __name__ == "__main__":
    main()
