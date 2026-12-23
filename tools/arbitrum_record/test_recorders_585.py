#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/test_recorders_585.py
Что проверяет: решение 585 — сборщики записи Arbitrum, которые ждут узла, на уже записанных ответах (без сети):
  1. exec_v67_conf.build("v6") — код исполнителя и движка, слот движка и адрес CREATE(X, 1) совпадают с подменой
     состояния записанной приёмки v6 на BSC (tests/data/executor_v6_bsc_live/raw_rpc.json, eth_simulateV1);
     строка движка README записи v6 Arbitrum (executor_v6_live_2026-12-23) = строка сборщика, код в её симуляциях — он же;
  2. exec_v67_conf.addresses/apply — адреса только из справочника «Первый запуск» сети 42161 (по одной строке на вид,
     без пометки «требует проверки узлом») и обёртка из first_run.toml; v7 — сборка есть (после 584) или отказ;
  3. gas_q3_parse — тело gasEstimateComponents и разбор ответа = запись своего узла Arbitrum
     (tests/data/arbitrum_node_2026-11-19/05_*.json); сводка квитанции — на квитанции Base (first_run_operating_evidence).
  4. вопрос 3 решения 437 на записи arbitrum_gas_q3_2026-12-23 (публичный узел): газ симуляции в форме запроса бота =
     gasUsed − gasUsedForL1 квитанции (часть L1 в него НЕ входит); с ценой газа в запросе — больше на часть L1.
Кто вызывает: GitHub Actions «Tests (parallel)», часть lib (python3 tools/arbitrum_record/test_recorders_585.py).
От чего зависит: exec_v67_conf.py, exec_v5_live.py, gas_q3_parse.py, записи tests/data. Моков нет.
Ошибки: AssertionError — расхождение (код выхода 1).
"""

import gzip
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))

import exec_v5_live as v5  # noqa: E402
import exec_v67_conf as conf  # noqa: E402
import gas_q3_parse as parse  # noqa: E402


def load(*path):
    with open(os.path.join(ROOT, *path), encoding="utf-8") as fh:
        return json.load(fh)


def v6_matches_bsc_record():
    log = load("tests", "data", "executor_v6_bsc_live", "raw_rpc.json")
    sim = next(r for r in log if r["method"] == "eth_simulateV1")
    ov = sim["params"][0]["blockStateCalls"][0]["stateOverrides"]
    x = next(a for a, v in ov.items() if "code" in v and "stateDiff" in v)
    b = conf.build("v6")
    assert ov[x]["code"].lower() == b["code"].lower(), "код исполнителя v6 ≠ записи BSC"
    mods = b["modules"](x)
    assert len(mods) == 1
    slot, addr, code = mods[0]
    assert ov[x]["stateDiff"]["0x" + format(slot, "064x")] == "0x" + addr[2:].rjust(64, "0"), "слот движка"
    assert ov[addr]["code"].lower() == code.lower(), "код движка v6 ≠ записи BSC"
    mine = {x: {"code": b["code"], "stateDiff": {}}}
    conf.place(mods, mine, x, lambda _: True)
    for at, val in mine[x]["stateDiff"].items():
        assert ov[x]["stateDiff"][at] == val, "подмена слота движка ≠ записи BSC"
    assert mine[addr]["code"].lower() == ov[addr]["code"].lower(), "подмена кода движка ≠ записи BSC"
    try:
        conf.place(mods, mine, x, lambda _: False)
        raise AssertionError("занятый адрес модуля принят")
    except ValueError as e:
        assert addr in str(e), e


def v6_readme_line_is_the_recorded_engine():
    """Запись v6 Arbitrum: строка движка README = строка сборщика; код движка в каждой симуляции raw_rpc — эта сборка."""
    d = os.path.join(ROOT, "tests", "data", "executor_v6_live_2026-12-23")
    readme = open(os.path.join(d, "README.md"), encoding="utf-8").read()
    x = readme.split("баланс 0) = ")[1].split()[0]
    b = conf.build("v6")
    lines = b["engine_lines"](x)
    assert len(lines) == 1 and [ln for ln in readme.splitlines() if "SHA-256 runtime: " in ln] == lines, lines
    (_, addr, code), = b["modules"](x)
    raw = json.loads(gzip.open(os.path.join(d, "raw_rpc.json.gz")).read())
    seen = 0
    for r in raw:
        if r["method"] == "eth_simulateV1":
            ov = r["params"][0]["blockStateCalls"][0]["stateOverrides"]
            assert ov[addr]["code"].lower() == code.lower() and ov[x]["code"].lower() == b["code"].lower()
            seen += 1
    assert seen, "симуляций в записи нет"


def addresses_from_directory():
    ad = conf.addresses(42161, "arb_dex")
    rows = load("config", "first_run_dex.json")
    listed = {v.lower() for p in rows if p["chain_id"] == 42161 for v in p["settings"].values() if isinstance(v, str)}
    a = v5.parser().parse_args(["--rpc", "http://127.0.0.1:1"])
    conf.apply(a, ad)
    for field in [f for m in conf.FIELDS.values() for f in m.values()]:
        assert getattr(a, field).lower() in listed, f"{field}: адрес не из справочника 42161"
    assert a.base == [a.wnative] and a.v3_fee and a.v2_fee_pips > 0
    try:
        conf.build("v7")
    except ValueError as e:
        assert "нет" in str(e), e


def q3_parse_on_records():
    rec = load("tests", "data", "arbitrum_node_2026-11-19", "05_nodeinterface_gasEstimateComponents.json")
    call = rec["request"]["params"][0]
    assert parse.components_call(rec["to_param"], "0x") == call["data"], "тело gasEstimateComponents ≠ записи"
    parts = parse.components(rec["response"]["result"])
    assert parts and 0 < parts["gas_for_l1"] < parts["gas_estimate"] and parts["base_fee"] > 0, parts
    receipt = load("tests", "data", "first_run_dex_2026-11-26", "first_run_operating_evidence.json")["dexalot_base"]["receipt"]
    s = parse.summary(receipt, {"error": {"code": -32601}}, {"result": rec["response"]["result"]})
    assert s["receipt_gas_used"] == int(receipt["gasUsed"], 16) and s["receipt_gas_used_for_l1"] is None
    assert s["receipt_effective_gas_price"] == int(receipt["effectiveGasPrice"], 16) and s["estimate"] == parts
    assert s["sim_gas_used"] is None and s["sim_error"] == {"code": -32601}


def q3_answer_on_record():
    cases = load("tests", "data", "arbitrum_gas_q3_2026-12-23", "q3.json")["cases"]
    assert len({c["selector"] for c in cases}) == len(cases) >= 5
    exact = 0
    for c in cases:
        s, f = c["summary"], c["sim_with_fee"]
        assert s["sim_status"] == "0x1" and s["receipt_gas_used_for_l1"] > 0, c["tx"]
        l2 = s["receipt_gas_used"] - s["receipt_gas_used_for_l1"]
        # Не равно — вызов, чей газ зависит от цены газа (у бота её в симуляции нет): такие в exact не считаются.
        exact += s["sim_gas_used"] == l2
        assert s["sim_gas_used"] < s["receipt_gas_used"], c["tx"]
        assert f["sim_status"] != "0x1" or f["sim_gas_used"] > l2, c["tx"]
    assert exact >= 0.8 * len(cases), f"{exact} из {len(cases)}"
    print(f"   газ симуляции = gasUsed − gasUsedForL1 у {exact} из {len(cases)}")


if __name__ == "__main__":
    for t in (v6_matches_bsc_record, v6_readme_line_is_the_recorded_engine, addresses_from_directory, q3_parse_on_records, q3_answer_on_record):
        t()
        print("ok", t.__name__)
