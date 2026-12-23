#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/gas_l1_q3.py
Что делает: решение 585 (суд 19.12.2026) — запись для вопроса 3 решения 437 (docs/TASKS.md): входит ли часть L1 в газ
  симуляции eth_simulateV1 у Arbitrum One. Только чтение, без отправки: берёт УЖЕ включённую транзакцию (--tx или
  первую успешную транзакцию-вызов контракта последнего блока), её квитанцию (gasUsed, gasUsedForL1,
  effectiveGasPrice) и на родительском блоке B−1 повторяет тот же вызов: eth_simulateV1 (validation false) и
  NodeInterface.gasEstimateComponents(to, false, data) от того же отправителя. Адрес NodeInterface — из
  config/first_run.toml (dex.node_interface, Venue arb_dex), не из кода. Не чаще --rps запросов в секунду.
  Пишет tests/data/arbitrum_gas_q3_<дата>/q3.json: ответы узла как есть (raw) и сводку: газ симуляции, gasEstimate,
  gasEstimateForL1, gasUsed и gasUsedForL1 квитанции. Вывод (входит ли L1 в газ симуляции) делает человек/тест по
  числам; скрипт его не выносит. Оговорка: состояние B−1 — до всех транзакций блока B (индекс транзакции записан).
Кто вызывает: tools/arbitrum_record/record_all.py (шаг gas_l1_q3) или вручную:
  python3 tools/arbitrum_record/gas_l1_q3.py --rpc http://УЗЕЛ:8547 --rps 20 [--tx 0x…]
От чего зависит: exec_v67_live.py (PacedNode), gas_q3_parse.py (разбор), стандартная библиотека.
Ошибки: не сеть 42161, нет подходящей транзакции, узел без eth_simulateV1 — выход с кодом 2 и причиной.
"""

import argparse
import datetime
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import gas_q3_parse as parse  # noqa: E402
from exec_v67_live import PacedNode  # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
CHAIN = 42161
VENUE = "arb_dex"


def fail(msg):
    print("ОШИБКА:", msg, file=sys.stderr)
    sys.exit(2)


def node_interface():
    """dex.node_interface площадки из config/first_run.toml. Ошибки: fail — нет значения."""
    toml = open(os.path.join(ROOT, "config", "first_run.toml"), encoding="utf-8").read()
    for rec in toml.split("[[section.rec]]")[1:]:
        if re.search(r'^name = "dex\.node_interface"$', rec, re.M) and re.search(rf'^area = "Venue {VENUE}"$', rec, re.M):
            return re.search(r'^value = "(0x[0-9a-fA-F]{40})"$', rec, re.M).group(1)
    fail(f"first_run.toml: нет dex.node_interface у Venue {VENUE}")


def pick_tx(node, given):
    """Транзакция: заданная или первая успешная вызов-контракта последнего блока. Возвращает: (tx, квитанция)."""
    if given:
        tx = node.ok("eth_getTransactionByHash", [given])
        return tx, node.ok("eth_getTransactionReceipt", [given])
    block = node.ok("eth_getBlockByNumber", ["latest", True])
    for tx in block["transactions"]:
        if tx.get("to") and tx.get("input", "0x") != "0x":
            r = node.ok("eth_getTransactionReceipt", [tx["hash"]])
            if r and r.get("status") == "0x1":
                return tx, r
    fail(f"в блоке {block['number']} нет успешного вызова контракта — задайте --tx")


def main():
    ap = argparse.ArgumentParser(description="Запись для вопроса 3 решения 437 (газ L1 в симуляции Arbitrum)")
    ap.add_argument("--rpc", required=True, help="HTTP JSON-RPC своего узла Arbitrum One")
    ap.add_argument("--rps", type=float, required=True, help="предел запросов к узлу в секунду")
    ap.add_argument("--tx", help="хеш уже включённой транзакции (по умолчанию — из последнего блока)")
    ap.add_argument("--out", help="папка (по умолчанию tests/data/arbitrum_gas_q3_<дата блока>)")
    a = ap.parse_args()
    node = PacedNode(a.rpc, a.rps)
    if int(node.ok("eth_chainId", []), 16) != CHAIN:
        fail(f"узел не Arbitrum One (chainId ≠ {CHAIN})")
    ni = node_interface()
    tx, receipt = pick_tx(node, a.tx)
    parent = hex(int(receipt["blockNumber"], 16) - 1)
    call = {"from": tx["from"], "to": tx["to"], "input": tx["input"], "value": tx.get("value", "0x0"), "gas": tx["gas"]}
    sim = node.rpc("eth_simulateV1", [{"blockStateCalls": [{"calls": [call]}], "validation": False}, parent], 300)
    comp = node.rpc("eth_call", [{"from": tx["from"], "to": ni,
                                  "data": parse.components_call(tx["to"], tx["input"])}, parent])
    header = node.ok("eth_getBlockByNumber", [receipt["blockNumber"], False])
    summary = parse.summary(receipt, sim, comp)
    date = datetime.datetime.fromtimestamp(int(header["timestamp"], 16), datetime.timezone.utc).strftime("%Y-%m-%d")
    out = a.out or os.path.join(ROOT, "tests", "data", f"arbitrum_gas_q3_{date}")
    os.makedirs(out, exist_ok=True)
    doc = {"chain_id": CHAIN, "node_interface": ni, "tx": tx["hash"], "transaction_index": receipt["transactionIndex"],
           "block": receipt["blockNumber"], "parent": parent, "block_base_fee": header.get("baseFeePerGas"),
           "summary": summary, "raw_rpc": node.log}
    with open(os.path.join(out, "q3.json"), "w", encoding="utf-8") as fh:
        json.dump(doc, fh, ensure_ascii=False, indent=1)
    print("записано:", out, json.dumps(summary, ensure_ascii=False), file=sys.stderr)


if __name__ == "__main__":
    main()
