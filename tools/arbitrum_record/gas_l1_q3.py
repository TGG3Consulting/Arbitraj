#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/gas_l1_q3.py
Что делает: решение 585 (суд 19.12.2026) — запись для вопроса 3 решения 437 (docs/TASKS.md): входит ли часть L1 в газ
  симуляции eth_simulateV1 у Arbitrum One. Только чтение, без отправки: берёт УЖЕ включённые транзакции (--tx, можно
  несколько, или --count успешных вызовов контрактов с разными селекторами из свежих блоков — первая транзакция
  пользователя в блоке, transactionIndex 1: перед ней только служебная startBlock типа 0x6a, поэтому состояние B−1 для
  неё — точное), их квитанции (gasUsed, gasUsedForL1, effectiveGasPrice) и на родительском блоке B−1 повторяет тот же вызов: eth_simulateV1 (validation false) и
  NodeInterface.gasEstimateComponents(to, false, data) от того же отправителя. Адрес NodeInterface — из
  config/first_run.toml (dex.node_interface, Venue arb_dex), не из кода. Не чаще --rps запросов в секунду.
  Пишет tests/data/arbitrum_gas_q3_<дата>/q3.json: cases — по транзакции сводка (газ симуляции, gasEstimate,
  gasEstimateForL1, gasUsed и gasUsedForL1 квитанции), raw_rpc — ответы узла как есть. Вывод (входит ли L1 в газ симуляции) делает человек/тест по
  числам; скрипт его не выносит. Оговорка для --tx: состояние B−1 — до всех транзакций блока B (индекс транзакции записан).
Кто вызывает: tools/arbitrum_record/record_all.py (шаг gas_l1_q3) или вручную:
  python3 tools/arbitrum_record/gas_l1_q3.py --rpc http://УЗЕЛ:8547 --rps 5 [--count 8 | --tx 0x… --tx 0x…]
От чего зависит: exec_v67_live.py (PacedNode), gas_q3_parse.py (разбор), стандартная библиотека.
Ошибки: не сеть 42161, нет подходящей транзакции, узел без eth_simulateV1 — выход с кодом 2 и причиной.
"""

import argparse
import datetime
import json
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import gas_q3_parse as parse  # noqa: E402
import nodepace  # noqa: E402
from exec_v67_live import PacedNode  # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
CHAIN = 42161
VENUE = "arb_dex"
# Типы транзакций пользователя (EIP-2718 0, 1, 2, 4); 0x64–0x6a — служебные ArbOS (docs.arbitrum.io, ArbitrumTxType).
USER_TYPES = ("0x0", "0x1", "0x2", "0x4")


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


def pick(node, count, seconds=300):
    """--count транзакций свежих блоков: transactionIndex 1, вызов контракта с данными, тип пользователя, квитанция
    успешная, селекторы разные. Возвращает: [(tx, квитанция)]. Ошибки: fail — за seconds секунд не набралось."""
    out, seen, last, end = [], set(), None, time.monotonic() + seconds
    while len(out) < count and time.monotonic() < end:
        block = node.ok("eth_getBlockByNumber", ["latest", True])
        if block["number"] == last or len(block["transactions"]) < 2:
            continue
        last, tx = block["number"], block["transactions"][1]
        key = tx.get("input", "0x")[:10]
        if tx["type"] not in USER_TYPES or not tx.get("to") or len(key) < 10 or key in seen:
            continue
        r = node.ok("eth_getTransactionReceipt", [tx["hash"]])
        if r and r.get("status") == "0x1":
            seen.add(key)
            out.append((tx, r))
    if len(out) < count:
        fail(f"за {seconds} с набрано {len(out)} из {count} транзакций")
    return out


def simulate(node, parent, overrides, call):
    """eth_simulateV1 одного вызова поверх parent (validation false). overrides — blockOverrides или None. Ответ как есть."""
    block = dict({"calls": [call]}, **({"blockOverrides": overrides} if overrides else {}))
    return node.rpc("eth_simulateV1", [{"blockStateCalls": [block], "validation": False}, parent], 300)


def case(node, ni, tx, receipt):
    """Одна транзакция: симуляция и оценка на B−1, сводка. Ошибки: узел без заголовка — RuntimeError."""
    parent = hex(int(receipt["blockNumber"], 16) - 1)
    call = {"from": tx["from"], "to": tx["to"], "input": tx["input"], "value": tx.get("value", "0x0"), "gas": tx["gas"]}
    header = node.ok("eth_getBlockByNumber", [receipt["blockNumber"], False])
    fee = {k: tx[k] for k in ("maxFeePerGas", "maxPriorityFeePerGas") if k in tx} or {"gasPrice": tx["gasPrice"]}
    time_ = {"time": header["timestamp"]}
    base = dict(time_, baseFeePerGas=header["baseFeePerGas"])
    sim = simulate(node, parent, time_, call)
    fee_sim = simulate(node, parent, base, dict(call, **fee))
    default = simulate(node, parent, None, call)
    comp = node.rpc("eth_call", [{"from": tx["from"], "to": ni, "value": tx.get("value", "0x0"),
                                  "data": parse.components_call(tx["to"], tx["input"])}, parent])
    return {"tx": tx["hash"], "to": tx["to"], "selector": tx["input"][:10], "input_bytes": len(tx["input"]) // 2 - 1,
            "transaction_index": receipt["transactionIndex"], "block": receipt["blockNumber"], "parent": parent,
            "timestamp": header["timestamp"], "block_base_fee": header.get("baseFeePerGas"),
            "summary": parse.summary(receipt, sim, comp), "sim_with_fee": parse.summary(receipt, fee_sim, None),
            "sim_default_time": parse.summary(receipt, default, None)}


def main():
    ap = argparse.ArgumentParser(description="Запись для вопроса 3 решения 437 (газ L1 в симуляции Arbitrum)")
    ap.add_argument("--rpc", required=True, help="HTTP JSON-RPC своего узла Arbitrum One")
    ap.add_argument("--rps", type=float, required=True, help="предел запросов к узлу в секунду")
    ap.add_argument("--tx", action="append", help="хеш уже включённой транзакции (можно несколько)")
    ap.add_argument("--count", type=int, default=8, help="без --tx: сколько транзакций взять из свежих блоков")
    ap.add_argument("--out", help="папка (по умолчанию tests/data/arbitrum_gas_q3_<дата блока>)")
    a = ap.parse_args()
    node = PacedNode(a.rpc, a.rps)
    if int(node.ok("eth_chainId", []), 16) != CHAIN:
        fail(f"узел не Arbitrum One (chainId ≠ {CHAIN})")
    ni = node_interface()
    txs = [(node.ok("eth_getTransactionByHash", [h]), node.ok("eth_getTransactionReceipt", [h])) for h in a.tx or []]
    cases = [case(node, ni, tx, receipt) for tx, receipt in txs or pick(node, a.count)]
    date = datetime.datetime.fromtimestamp(int(cases[0]["timestamp"], 16), datetime.timezone.utc).strftime("%Y-%m-%d")
    out = a.out or os.path.join(ROOT, "tests", "data", f"arbitrum_gas_q3_{date}")
    os.makedirs(out, exist_ok=True)
    doc = {"chain_id": CHAIN, "endpoint": nodepace.label(a.rpc), "node_interface": ni, "cases": cases, "raw_rpc": node.log}
    with open(os.path.join(out, "q3.json"), "w", encoding="utf-8") as fh:
        json.dump(doc, fh, ensure_ascii=False, indent=1)
    print("записано:", out, json.dumps([c["summary"] for c in cases]), file=sys.stderr)


if __name__ == "__main__":
    main()
