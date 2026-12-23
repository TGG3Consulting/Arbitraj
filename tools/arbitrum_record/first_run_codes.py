"""Файл: tools/arbitrum_record/first_run_codes.py
Что делает: решение 585 — снимок кода всех адресов строк Arbitrum One (chainId 42161) справочника «Первый запуск»
  config/first_run_dex.json: на одном свежем блоке узла (своего или публичного, --rps) eth_getCode каждого адреса (поля settings, строки
  0x + 40 знаков). Пишет tests/data/first_run_dex_arbitrum/arbitrum.json в формате снимков Base/Ethereum
  (tests/data/first_run_dex_2026-11-26/base.json): chain_id, block, selector {blockHash, requireCanonical}, endpoint,
  contracts {адрес строчными: {bytes, keccak256}}; second_node — хеш того же блока на втором узле (--rpc2). По нему
  тест src/api/first_run_dex_arb_tests.rs (arbitrum_addresses_have_recorded_code) сверяет: у каждого адреса непустой код.
  Только чтение: eth_chainId, eth_blockNumber, eth_getBlockByNumber, eth_getCode. Ключей и транзакций нет.
Кто вызывает: tools/arbitrum_record/record_all.py (шаг first_run_codes, record_steps.py) или вручную:
  python3 tools/arbitrum_record/first_run_codes.py --rpc http://АДРЕС_УЗЛА:8547
От чего зависит: stdhttp.py, camelot_v2.py (keccak256 без внешних библиотек), config/first_run_dex.json.
Ошибки: узел другой сети, ответ-ошибка узла, «historical state … not available» — выход с причиной (код 1).
"""

import argparse
import json
import os
import sys
import time

import stdhttp as requests
from camelot_v2 import keccak256

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
CHAIN = 42161


def call(rpc, method, params):
    """JSON-RPC запрос. Принимает: узел, метод, параметры. Возвращает: result. Ошибки: RuntimeError с ответом узла."""
    r = requests.post(rpc, json={"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, timeout=60)
    body = r.json()
    if "error" in body:
        raise RuntimeError(f"{method}: {body['error']}")
    return body["result"]


def addresses():
    """Адреса строк 42161 справочника (строчными, без повторов, по порядку). Ошибок нет."""
    rows = json.load(open(os.path.join(ROOT, "config", "first_run_dex.json"), encoding="utf-8"))
    out = []
    for p in rows:
        if p["chain_id"] != CHAIN:
            continue
        for v in p["settings"].values():
            for x in v if isinstance(v, list) else [v]:
                if isinstance(x, str) and x.startswith("0x") and len(x) == 42 and x.lower() not in out:
                    out.append(x.lower())
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rpc", required=True, help="HTTP JSON-RPC узла Arbitrum One")
    ap.add_argument("--rpc2", help="второй узел — сверка хеша блока")
    ap.add_argument("--rps", type=float, help="предел запросов в секунду (публичный узел)")
    a = ap.parse_args()
    got = int(call(a.rpc, "eth_chainId", []), 16)
    if got != CHAIN:
        sys.exit(f"узел другой сети: chainId {got}, нужен {CHAIN}")
    last = int(call(a.rpc, "eth_blockNumber", []), 16) - 40
    head = call(a.rpc, "eth_getBlockByNumber", [hex(last), False])
    second = call(a.rpc2, "eth_getBlockByNumber", [hex(last), False])["hash"] if a.rpc2 else None
    if second not in (None, head["hash"]):
        sys.exit(f"хеш блока {last}: {head['hash']} ≠ {second} ({a.rpc2})")
    selector = {"blockHash": head["hash"], "requireCanonical": True}
    contracts = {}
    for addr in addresses():
        time.sleep(1 / a.rps if a.rps else 0)
        code = bytes.fromhex(call(a.rpc, "eth_getCode", [addr, selector])[2:])
        contracts[addr] = {"bytes": len(code), "keccak256": "0x" + keccak256(code).hex()}
    out_dir = os.path.join(ROOT, "tests", "data", "first_run_dex_arbitrum")
    os.makedirs(out_dir, exist_ok=True)
    snap = {"chain_id": CHAIN, "block": int(head["number"], 16), "selector": selector, "endpoint": a.rpc if a.rps else "свой узел Arbitrum One",
            "second_node": {"endpoint": a.rpc2, "block_hash": second} if second else None,
            "contracts": contracts}
    with open(os.path.join(out_dir, "arbitrum.json"), "w", encoding="utf-8") as f:
        json.dump(snap, f, ensure_ascii=False, indent=2)
    empty = [k for k, v in contracts.items() if v["bytes"] == 0]
    print(f"адресов {len(contracts)}, без кода {len(empty)}: {empty}")


if __name__ == "__main__":
    main()
