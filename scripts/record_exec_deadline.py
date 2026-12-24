#!/usr/bin/env python3
"""Решение 620 (К7): откат исполнителя v7 по вышедшему сроку — ответ eth_simulateV1 двух узлов на одном блоке.

Запуск: python3 scripts/record_exec_deadline.py --net bsc|ethereum --rpc URL --rpc2 URL --out ПАПКА
Только чтение: eth_chainId, web3_clientVersion, eth_getBlockByNumber, eth_simulateV1. Код фронта, движка и модуля v7 и слоты фронта —
подмена из записи tests/data/executor_v7_<сеть>_live_2026-12-23/raw_rpc.json.gz (как у приёмки). Вызов — execute владельца с нулевым
входом и без шагов, время блока — голова + шаг сети, как у проб бота (check/sim_base.rs). Случаи: «в срок» (срок = время блока),
«срок вышел» (срок = время головы, как при dex.deadline_s = 0), «минимум» (в срок, minOut = 1 при получено 0).
"""
import argparse
import gzip
import hashlib
import json
import pathlib
import sys
import time
import urllib.error
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools/arbitrum_record"))
from v4live_rpc import enc_execute  # noqa: E402

NETS = {"bsc": (1, "0x55d398326f99059ff775485246999027b3197955", "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c"),
        "ethereum": (12, "0xdac17f958d2ee523a2206206994597c13d831ec7", "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2")}


def ask(url, method, params):
    body = json.dumps(dict(jsonrpc="2.0", id=1, method=method, params=params)).encode()
    req = urllib.request.Request(url, body, {"content-type": "application/json", "user-agent": "rpc-client"})
    for pause in (2, 5, 10, 20, None):
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                got = json.load(r)
            break
        except urllib.error.HTTPError as e:  # предел частоты публичного узла — ждём
            if e.code != 429 or pause is None:
                raise
            time.sleep(pause)
    if "result" not in got:
        raise SystemExit(f"{url}: {method}: {got}")
    return got["result"]


def block_hash(url, number):
    """Хеш блока на втором узле; блок ещё не дошёл — до 20 с ожидания."""
    for _ in range(20):
        got = ask(url, "eth_getBlockByNumber", [number, False])
        if got:
            return got["hash"]
        time.sleep(1)
    raise SystemExit(f"{url}: блока {number} нет")


def parts(net):
    """Подмены кода v7 и владелец из записи приёмки."""
    path = ROOT / f"tests/data/executor_v7_{net}_live_2026-12-23/raw_rpc.json.gz"
    row = next(x for x in json.load(gzip.open(path)) if x["method"] == "eth_simulateV1")
    over = row["params"][0]["blockStateCalls"][0]["stateOverrides"]
    over = {a: o for a, o in over.items() if len(o.get("code", "0x")) > 2}
    front = next(a for a, o in over.items() if len(o.get("stateDiff", o.get("state", {}))) == 4)
    slots = over[front].get("stateDiff", over[front].get("state"))
    return over, front, "0x" + slots["0x" + "0" * 64][-40:]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--net", required=True, choices=NETS)
    a.add_argument("--rpc", required=True)
    a.add_argument("--rpc2", required=True)
    a.add_argument("--out", required=True)
    a = a.parse_args()
    step, tin, tout = NETS[a.net]
    over, front, owner = parts(a.net)
    head = ask(a.rpc, "eth_getBlockByNumber", ["latest", False])
    n, now = int(head["number"], 16), int(head["timestamp"], 16)
    if block_hash(a.rpc2, head["number"]) != head["hash"]:
        raise SystemExit("узлы видят разные блоки — запись не склеивается")
    cases = {}
    for name, deadline, least in [("в срок", now + step, 0), ("срок вышел", now, 0), ("минимум", now + step, 1)]:
        call = dict(to=front, input=enc_execute(tin, 0, tout, least, deadline, []))
        call["from"] = owner
        block = dict(blockOverrides=dict(time=hex(now + step)), stateOverrides=over, calls=[call])
        req = [dict(blockStateCalls=[block], validation=False), head["number"]]
        got = [ask(u, "eth_simulateV1", req)[0]["calls"][0] for u in (a.rpc, a.rpc2)]
        cases[name] = dict(call=call, deadline=deadline, answers=got)
    out = dict(chain=int(ask(a.rpc, "eth_chainId", []), 16), block=n, hash=head["hash"], head_time=now, step=step,
               nodes=[dict(url=u, client=ask(u, "web3_clientVersion", [])) for u in (a.rpc, a.rpc2)],
               code_sha256={x: hashlib.sha256(bytes.fromhex(o["code"][2:])).hexdigest() for x, o in over.items()}, cases=cases)
    path = pathlib.Path(a.out) / f"{a.net}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    print(path, hashlib.sha256(path.read_bytes()).hexdigest())


if __name__ == "__main__":
    main()
