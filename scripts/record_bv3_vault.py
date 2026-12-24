#!/usr/bin/env python3
"""Файл: scripts/record_bv3_vault.py
Что делает: решение 617 — привязка записи приёмки исполнителя к коду хранилища Balancer V3: на блоке записи (README: chainId,
  «Блок N, хеш») читает eth_getCode хранилища на двух узлах, сверяет хеш блока и равенство кодов и пишет vault.json в папку
  записи (адрес, keccak256 и длина кода, блок, узлы), дописывает SHA256SUMS. Только чтение. Код пулов и исполнителя — в самой записи.
  VaultExtension и VaultAdmin — неизменяемые поля кода хранилища: другой модуль — другой keccak.
Кто вызывает: разработчик: python3 scripts/record_bv3_vault.py ПАПКА --rpc URL --second URL [--vault 0x…].
От чего зависит: tools/native_record/nnode.py, curve_crypto_rpc.py (keccak256). Читает результат exec/executor/live_vault.rs.
Ошибки: другая сеть, другой хеш блока, коды узлов разные, кода нет — ValueError; сетевые — наружу.
"""

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "tools/native_record"), str(ROOT / "scripts")]
import nnode  # noqa: E402
from curve_crypto_rpc import keccak256  # noqa: E402

# Vault V3 — один адрес во всех сетях (balancer-deployments 20241204-v3-vault); он же dex.vault у balancer_v3.
VAULT = "0xba1333333333a1ba1108e8412f11850a5c319ba9"


def read(url, chain, number, want, vault):
    """Код хранилища на блоке. Ошибки — см. шапку."""
    node = nnode.Node(url, 3, stale_tries=60)
    if int(node.ok("eth_chainId", []), 16) != chain:
        raise ValueError(f"{url}: узел другой сети")
    if node.ok("eth_getBlockByNumber", [hex(number), False])["hash"] != want:
        raise ValueError(f"{url}: хеш блока {number} не тот, что в записи")
    code = bytes.fromhex(node.ok("eth_getCode", [vault, hex(number)])[2:])
    if not code:
        raise ValueError(f"{url}: кода по адресу {vault} нет")
    return code


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("folder", type=Path)
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--second", required=True)
    ap.add_argument("--vault", default=VAULT)
    a = ap.parse_args()
    readme = (a.folder / "README.md").read_text("utf-8")
    chain = int(re.search(r"^- chainId: (\d+)", readme, re.M).group(1))
    number, want = re.search(r"^- Блок (\d+), хеш `(0x[0-9a-f]{64})`", readme, re.M).groups()
    first, second = (read(u, chain, int(number), want, a.vault) for u in (a.rpc, a.second))
    if first != second:
        raise ValueError("коды хранилища у узлов разные")
    doc = {"chain_id": chain, "block": int(number), "block_hash": want, "vault": a.vault,
           "keccak256": "0x" + keccak256(first).hex(), "code_bytes": len(first), "nodes": [a.rpc, a.second]}
    out = a.folder / "vault.json"
    out.write_text(json.dumps(doc, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    sums = a.folder / "SHA256SUMS"
    lines = [x for x in sums.read_text("utf-8").splitlines() if not x.endswith("  vault.json")]
    lines.append(f"{hashlib.sha256(out.read_bytes()).hexdigest()}  vault.json")
    sums.write_text("\n".join(sorted(lines, key=lambda x: x.split("  ")[1])) + "\n", encoding="utf-8")
    print(json.dumps(doc))


if __name__ == "__main__":
    main()
