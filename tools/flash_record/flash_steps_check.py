#!/usr/bin/env python3
"""Файл: tools/flash_record/flash_steps_check.py
Что делает: решение 579, этап 4 (М4 критики) — проверка кодирования шагов коллектора займа (flash_steps.py) на
  записанных векторах eth_abi 5.2.0 (flash_steps_vectors.py): sha256 vectors.json = vectors.sha256 (иначе векторы не
  действуют), затем для каждого вектора байты каждого шага (parse) и данные execute побайтно равны эталону. Без eth_abi
  и без сети — шаг CI задачи rec579 (.github/workflows/tests.yml).
Запуск: python3 tools/flash_record/flash_steps_check.py tests/data/flash_steps_eth_abi_2026-12-19
Кто вызывает: CI (Tests (parallel), задача rec579), человек.
От чего зависит: tools/flash_record/{flash_steps, flash_abi}.py.
Ошибки: SystemExit с причиной — хеш или вектор не совпал.
"""
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/arbitrum_record"))
sys.path.insert(0, str(ROOT / "tools/flash_record"))
import flash_steps  # noqa: E402
from flash_abi import bytes_arg, word  # noqa: E402


def main():
    d = Path(sys.argv[1])
    text = (d / "vectors.json").read_bytes()
    want = (d / "vectors.sha256").read_text().split()[0]
    if hashlib.sha256(text).hexdigest() != want:
        sys.exit(f"{d}/vectors.json: sha256 ≠ vectors.sha256 — векторы не действуют")
    for v in json.loads(text)["vectors"]:
        steps = [flash_steps.parse(s, word) for s in v["steps"]]
        if len(steps) != len(v["step_data"]):
            sys.exit(f"{v['name']}: шагов {len(steps)}, данных шагов {len(v['step_data'])} — вектор не годен")
        for got, exp in zip(steps, v["step_data"]):
            if "0x" + got[5] != exp:
                sys.exit(f"{v['name']}: байты шага {got[0]} ≠ eth_abi")
        data = flash_steps.execute(v["head"], v["token"], int(v["amount"]), int(v["min_out"]), v["deadline"], steps,
                                   word, bytes_arg)
        if data != v["expected"]:
            sys.exit(f"{v['name']}: execute ≠ eth_abi")
        print(f"ok: {v['name']} ({len(steps)} шаг.)")


if __name__ == "__main__":
    main()
