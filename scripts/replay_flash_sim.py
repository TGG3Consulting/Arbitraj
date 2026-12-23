#!/usr/bin/env python3
"""Файл: scripts/replay_flash_sim.py
Что делает: решение 579, этап 4 (суд: повтор записи на втором узле) — дословный повтор каждой пробы eth_simulateV1 записи
  flash_v1_* на другом узле и том же блоке, только чтение (узел Paced из record_flash_sim.py: белый список, предел --rps).
  Сверяет хеш блока и у каждого вызова пробы — статус, газ, returnData и логи (адрес, темы, данные). Итог —
  <каталог>/replay.json: {rpc, block, block_hash, sims, equal, diffs}. Узел не выполнил запрос (нет состояния блока) —
  RuntimeError, итог не пишется.
Запуск: python3 scripts/replay_flash_sim.py --rpc <второй узел> --rps 5 <каталог записи> …
Кто вызывает: разработчик или серверный ИИ сразу после записи.
От чего зависит: scripts/record_flash_sim.py (Paced), raw_rpc.json записи.
Ошибки: код выхода 1 — есть расхождения.
"""
import argparse
import json
import sys
from pathlib import Path

import record_flash_sim


def essence(sim):
    """Сравнимая часть ответа: по вызовам — статус, газ, returnData, логи."""
    return [[c.get("status"), c.get("gasUsed"), c.get("returnData"),
             [[lg["address"].lower(), lg["topics"], lg["data"]] for lg in c.get("logs", [])]]
            for c in sim["result"][0]["calls"]]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--rpc", required=True)
    a.add_argument("--rps", type=float, required=True)
    a.add_argument("dirs", nargs="+")
    o = a.parse_args()
    record_flash_sim.Paced.rps = o.rps
    node, bad = record_flash_sim.Paced(o.rpc), 0
    for d in map(Path, o.dirs):
        raw = json.loads((d / "raw_rpc.json").read_text())
        head = next(e for e in raw if e["method"] == "eth_getBlockByNumber")
        want, got = head["response"]["result"]["hash"], node.ok("eth_getBlockByNumber", head["params"])["hash"]
        diffs = [] if want == got else [f"хеш блока {got} ≠ {want}"]
        sims = [e for e in raw if e["method"] == "eth_simulateV1"]
        for i, e in enumerate(sims):
            if essence(node.call(e["method"], e["params"])) != essence(e["response"]):
                diffs.append(f"проба {i}")
        res = {"rpc": o.rpc, "block": int(head["params"][0], 16), "block_hash": got, "sims": len(sims),
               "equal": len(sims) - sum(x.startswith("проба") for x in diffs), "diffs": diffs}
        (d / "replay.json").write_text(json.dumps(res, ensure_ascii=False, indent=1) + "\n")
        print(f"{d.name}: {o.rpc} равны {res['equal']} из {res['sims']} {diffs or ''}", flush=True)
        bad += len(diffs)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
