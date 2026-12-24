#!/usr/bin/env python3
"""Файл: scripts/record_hook_idents.py
Что делает: решение 617 — что за код стоит за крючками пулов записей executor_v7_hooks_*: на блоке каждой записи keccak256
  кода крючка, слоты EIP-1967 реализации и beacon, keccak256 кода реализации (то же, что фоном читает бот —
  src/venues/bsc_dex/check/hook_code.rs). Только чтение, публичные узлы. Пишет tests/data/hook_idents_<дата>/: idents.json,
  README.md, raw_rpc.json.gz, SHA256SUMS.
Кто вызывает: разработчик: python3 scripts/record_hook_idents.py --date 2026-12-24.
От чего зависит: tools/native_record/nnode.py, curve_crypto_rpc.py (keccak256).
Ошибки: другая сеть, другой хеш блока — ValueError; сетевые — наружу; папка уже есть — FileExistsError.
"""

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "tools/native_record"), str(ROOT / "scripts")]
import nnode  # noqa: E402
from curve_crypto_rpc import keccak256  # noqa: E402

NODES = {"ethereum": "https://rpc.sentio.xyz/mainnet", "base": "https://rpc.sentio.xyz/base",
         "arbitrum": "https://rpc.sentio.xyz/arbitrum-one", "bsc": "https://rpc.sentio.xyz/bsc"}


def slot(name):
    """Слот EIP-1967: keccak256(имя) − 1."""
    return f"0x{int.from_bytes(keccak256(name.encode()), 'big') - 1:064x}"


IMPL, BEACON = slot("eip1967.proxy.implementation"), slot("eip1967.proxy.beacon")


def ident(node, hook, tag):
    """Отпечаток крючка на блоке."""
    codehash = lambda a: "0x" + keccak256(bytes.fromhex(node.ok("eth_getCode", [a, tag])[2:])).hex()  # noqa: E731
    impl, beacon = ("0x" + node.ok("eth_getStorageAt", [hook, s, tag])[-40:] for s in (IMPL, BEACON))
    zero = "0x" + "0" * 40
    return {"hook": hook, "code": codehash(hook), "implementation": impl, "beacon": beacon,
            "logic": codehash(impl) if impl != zero else "0x" + "0" * 64}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--date", required=True)
    a = ap.parse_args()
    out, log, text = {}, [], []
    for net, url in NODES.items():
        folder = ROOT / f"tests/data/executor_v7_hooks_{net}_live_{a.date}"
        number, want = re.search(r"^- Блок (\d+), хеш `(0x[0-9a-f]{64})`", (folder / "README.md").read_text("utf-8"), re.M).groups()
        node = nnode.Node(url, 5, stale_tries=60)
        tag = hex(int(number))
        if node.ok("eth_getBlockByNumber", [tag, False])["hash"] != want:
            raise ValueError(f"{net}: хеш блока не тот, что в записи")
        hooks = sorted({p["hooks"] for p in json.loads((folder / "pools.json").read_text("utf-8"))["chosen"]})
        out[net] = [ident(node, h, tag) for h in hooks]
        log += node.log
        text.append(f"- {net}: {url}, блок {number}, хеш `{want}`, крючков {len(hooks)}, прокси "
                    f"{sum(int(i['implementation'], 16) + int(i['beacon'], 16) > 0 for i in out[net])}")
    readme = (f"# Код крючков пулов записей executor_v7_hooks_* · {a.date} (решение 617)\n\n" + "\n".join(text) +
              "\n\nПоля idents.json — как у бота (src/venues/bsc_dex/check/hook_code.rs Ident). Источник: `scripts/record_hook_idents.py`. "
              "Все запросы и ответы — raw_rpc.json.gz. Транзакций нет. Читает tests/v4native_617_hooks.rs.\n")
    nnode.write(ROOT / f"tests/data/hook_idents_{a.date}", {"idents": out}, readme, log)
    print(readme)


if __name__ == "__main__":
    main()
