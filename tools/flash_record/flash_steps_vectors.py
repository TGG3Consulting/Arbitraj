#!/usr/bin/env python3
"""Файл: tools/flash_record/flash_steps_vectors.py
Что делает: решение 579, этап 4 (М4 критики) — ЗАПИСЬ эталонных векторов кодирования шагов коллектора займа
  эталонным кодировщиком eth_abi (pip eth-abi==5.2.0): execute(address,uint256,address,uint256,uint256,
  (uint8,address,address,address,uint16,bytes)[]) с шагами v4key (в т. ч. отрицательный tickSpacing), infkey и сырыми
  байтами, и пустой список. Пишет <каталог>/vectors.json и vectors.sha256 (sha256 vectors.json). Проверку без eth_abi
  делает flash_steps_check.py (CI, задача rec579). Входы векторов — произвольные адреса-образцы (не сеть).
Запуск: python3 tools/flash_record/flash_steps_vectors.py tests/data/flash_steps_eth_abi_2026-12-19
Кто вызывает: человек (один раз; повтор — при смене формата шагов).
От чего зависит: eth_abi, tools/flash_record/flash_abi.py (sel, abi_sig — селектор execute из contracts/out).
Ошибки: ImportError — нет eth_abi.
"""
import hashlib
import json
import sys
from pathlib import Path

from eth_abi import encode

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/arbitrum_record"))
sys.path.insert(0, str(ROOT / "tools/flash_record"))
from flash_abi import abi_sig, sel  # noqa: E402

STEP = "(uint8,address,address,address,uint16,bytes)[]"


def a(b):
    """Адрес-образец из одного байта."""
    return "0x" + b * 20


def main():
    out = Path(sys.argv[1])
    zero = a("00")
    v4 = (zero, a("cc"), 500, -10, a("dd"))
    inf = (zero, a("cc"), a("dd"), a("ee"), 2500, bytes.fromhex("0f" * 32))
    raw = bytes.fromhex("0102030405")
    steps = [
        (f"19:{a('aa')}:{a('bb')}:{a('cc')}:10000:v4key={','.join(str(x) for x in v4)}",
         (19, a("aa"), a("bb"), a("cc"), 10000, encode(["(address,address,uint24,int24,address)"], [v4]))),
        (f"20:{a('ab')}:{a('bb')}:{a('cc')}:5000:infkey={','.join(str(x) for x in inf[:5])},0x{'0f' * 32}",
         (20, a("ab"), a("bb"), a("cc"), 5000, encode(["(address,address,address,address,uint24,bytes32)"], [inf]))),
        (f"3:{a('ac')}:{a('cc')}:{a('bb')}:10000:0x0102030405", (3, a("ac"), a("cc"), a("bb"), 10000, raw)),
    ]
    head = sel(abi_sig(ROOT / "contracts/out/ArbExecutor.abi", "execute"))
    token, amount, deadline = a("11"), 10 ** 21, 1796234205
    vectors = []
    for name, picked, min_out in (("пусто", [], amount), ("три шага", steps, 1), ("v4key", steps[:1], amount - 1)):
        data = encode(["address", "uint256", "address", "uint256", "uint256", STEP],
                      [token, amount, token, min_out, deadline, [s[1] for s in picked]])
        vectors.append({"name": name, "token": token, "amount": str(amount), "min_out": str(min_out),
                        "deadline": deadline, "head": head, "steps": [s[0] for s in picked],
                        "step_data": ["0x" + s[1][5].hex() for s in picked], "expected": "0x" + head + data.hex()})
    out.mkdir(parents=True, exist_ok=True)
    text = json.dumps({"eth_abi": "5.2.0", "vectors": vectors}, ensure_ascii=False, indent=1) + "\n"
    (out / "vectors.json").write_text(text)
    sha = hashlib.sha256(text.encode()).hexdigest()
    (out / "vectors.sha256").write_text(f"{sha}  vectors.json\n")
    print(sha)


if __name__ == "__main__":
    main()
