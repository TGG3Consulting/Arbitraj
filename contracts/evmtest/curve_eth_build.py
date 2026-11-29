#!/usr/bin/env python3
# Файл: contracts/evmtest/curve_eth_build.py
# Что делает: T488-03 — сборка официальных контрактов Curve (curvefi/curve-factory@f389123: contracts/Factory.vy,
#   contracts/implementations/plain-2/Plain2ETH.vy — vendor/curve-factory, без изменений) компилятором Vyper 0.2.15
#   (строка «# @version 0.2.15» в обоих файлах) в vendor/curve-factory/build/<имя>.json: версия компилятора, SHA-256
#   исходника, ABI и код создания. Режим --check — пересобрать и сверить с записанным (код выхода ≠ 0 при расхождении).
#   Node-тест (curve_eth.mjs) читает build/*.json и сверяет SHA-256 исходников, компилятор Vyper ему не нужен.
# Кто вызывает: человек или агент: `python3 -m venv v && v/bin/pip install vyper==0.2.15 "setuptools<70" &&
#   v/bin/python contracts/evmtest/curve_eth_build.py [--check]` (setuptools — pkg_resources для vyper 0.2.15).
# От чего зависит: vyper 0.2.15 (PyPI), vendor/curve-factory.
# Настройки: нет.
import hashlib
import json
import pathlib
import sys

import vyper
from vyper.compiler import compile_code

HERE = pathlib.Path(__file__).resolve().parent
VENDOR = HERE / "vendor" / "curve-factory"
FILES = ["contracts/Factory.vy", "contracts/implementations/plain-2/Plain2ETH.vy"]


def build(rel: str) -> dict:
    """Компилирует один файл. Принимает: путь от vendor/curve-factory. Возвращает: запись build/*.json."""
    text = (VENDOR / rel).read_text()
    out = compile_code(text, ["abi", "bytecode"])
    return {
        "vyper": vyper.__version__,
        "source": rel,
        "source_sha256": hashlib.sha256(text.encode()).hexdigest(),
        "abi": out["abi"],
        "bytecode": out["bytecode"],
    }


def main() -> int:
    check = "--check" in sys.argv
    bad = 0
    for rel in FILES:
        rec = build(rel)
        path = VENDOR / "build" / (pathlib.Path(rel).stem + ".json")
        if check:
            old = json.loads(path.read_text())
            same = old["bytecode"] == rec["bytecode"] and old["source_sha256"] == rec["source_sha256"]
            print(("совпало" if same else "НЕ СОВПАЛО") + f": {path.name}")
            bad += 0 if same else 1
        else:
            path.parent.mkdir(exist_ok=True)
            path.write_text(json.dumps(rec, indent=1) + "\n")
            print(f"записано: {path.name} ({len(rec['bytecode']) // 2} байт)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
