#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/curve_code.py
Что делает: код (eth_getCode, целиком) пулов и реализаций Curve StableSwap 2021 Arbitrum на одном блоке — чтобы тесты сами
  искали в нём селектор бота, а не верили признаку сборщика (критика 23.12.2026, Р2): 2pool, реализации фабрики
  (curve_plain_pools.py PLAIN / META), WBTC/renBTC и ETH/wstETH (curve_ren_wsteth.py). Только чтение.
  Пишет tests/data/arbitrum_curve_code_<дата>/: code.json.gz ({адрес: hex}), meta.json, README.md.
Кто вызывает: record_all.py (шаг curve_code) или вручную: python3 tools/arbitrum_record/curve_code.py --rpc URL.
От чего зависит: newfam_rec.py (ReadNode), curve_plain_pools.py, nodepace.py.
Ошибки: нет кода у адреса — RuntimeError; отказ узла — наружу.
"""

import argparse
import gzip
import hashlib
import json
import os

import newfam_rec as r
import nodepace
from curve_plain_pools import META, PLAIN, POOL_2

REN, WSTETH = "0x3E01dD8a5E1fb3481F0F589056b428Fc308AF0Fb", "0x6eB2dc694eB516B16Dc9FBc678C60052BbdD7d80"


def main():
    ap = argparse.ArgumentParser(description="Код пулов Curve StableSwap 2021 Arbitrum")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--rps", type=float, default=5.0)
    a = ap.parse_args()
    node = r.ReadNode(a.rpc, a.rps)
    head = node.ok("eth_getBlockByNumber", ["latest", False])
    at = {"blockHash": head["hash"], "requireCanonical": True}
    code = {}
    for x in [POOL_2] + PLAIN + META + [REN, WSTETH]:
        code[x.lower()] = node.ok("eth_getCode", [x, at])
        if len(code[x.lower()]) < 4:
            raise RuntimeError(f"{x}: кода нет")
    d = r.out_dir("curve_code")
    raw = json.dumps(code, separators=(",", ":")).encode()
    with open(os.path.join(d, "code.json.gz"), "wb") as fh:
        fh.write(gzip.compress(raw, 9, mtime=0))
    r.save(d, "meta.json", {"block": int(head["number"], 16), "hash": head["hash"], "endpoint": nodepace.label(a.rpc),
                            "code_json_sha256": hashlib.sha256(raw).hexdigest(), "contracts": len(code)})


if __name__ == "__main__":
    main()
