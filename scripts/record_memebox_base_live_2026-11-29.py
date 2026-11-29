"""Memebox Base: приёмка MemeboxAdapter свежими свопами на двух пулах живого бота (29.11.2026).

Что делает (только eth_call / eth_simulateV1, без отправки): на одном каноническом блоке Base берёт пулы
memebox-base@base из справочника живого бота (ZRO/ETH 0xa2b1…30fe, BRETT/ETH 0xd63b…dfdd), читает токены,
резервы и poolFee, затем по каждому пулу — та же процедура, что scripts/record_memebox_base.py legs (покупка WETH →
токен и продажа обратно прямым swap пары, граница выплаты найдена на EVM) и scripts/record_memebox_module.py capture
(прямой вызов MemeboxAdapter.execute и шаг 29 V5 с getAmountOut, минимум +1 — откат). Пул, на котором процедура не
прошла (например, нет резервов), пишется с причиной, без выдуманных чисел.
Вход: путь вывода и сборка contracts/MemeboxAdapter.sol (contracts/build-hanji.mjs).
Кто вызывает: временный workflow probe, вручную. Итог — tests/data/memebox_base_live_2026-11-29.json.
"""
import argparse
import json
from pathlib import Path

import requests
from eth_abi import decode

import record_memebox_base as base
import record_memebox_module as module
from record_balancer_markets import Capture, posts
from record_base_slipstream_executor import rpc

URL = "https://mainnet.base.org"
# Пулы из справочника живого бота /api/venues/base_dex/pool-directory, 29.11.2026 (поиск по фабрикам).
POOLS = ["0xa2b19417861c75ffc0ac68eb3e6a783f519130fe", "0xd63b9fe3bd001431bc61c043a71a9b75669adfdd"]


def head(number):
    """Заголовок блока по номеру или "latest" (перечень методов rpc() его не включает). Возвращает dict блока."""
    body = dict(jsonrpc="2.0", id=1, method="eth_getBlockByNumber", params=[number, False])
    return requests.post(URL, json=body, timeout=25).json()["result"]


def market_rows(c):
    """Токены, резервы и poolFee каждого пула на блоке c.selector. Возвращает список строк рынка."""
    ops = [op for p in POOLS for op in [(p, "token0()", [], []), (p, "token1()", [], []), (p, "getReserves()", [], []),
                                        (p, "poolFee()", [], []), (p, "factory()", [], [])]]
    raw = iter(posts(c, ops))
    rows = []
    for p in POOLS:
        t0, t1 = [decode(["address"], next(raw))[0].lower() for _ in range(2)]
        r = decode(["uint112", "uint112", "uint32"], next(raw))
        fee = decode(["uint16"], next(raw))[0]
        owner = decode(["address"], next(raw))[0].lower()
        if owner != base.FACTORY:
            raise ValueError("пул не принадлежит фабрике Memebox")
        rows.append(dict(pool=p, tokens=[t0, t1], reserves=[str(r[0]), str(r[1])], fee=fee))
    return rows


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("output", type=Path)
    ap.add_argument("module", type=Path)
    a = ap.parse_args()
    number = int(head("latest")["number"], 16) - 2
    tag = {"blockHash": head(hex(number))["hash"], "requireCanonical": True}
    if int(rpc(URL, "eth_chainId", []), 16) != 8453 or rpc(URL, "eth_getBlockByHash", [tag["blockHash"], False])["hash"] != tag["blockHash"]:
        raise ValueError("ожидается канонический блок Base")
    c = Capture(dict(selector=tag, endpoint=URL))
    rows = market_rows(c)
    cases, skipped = [], []
    for m in rows:
        i = m["tokens"].index(base.WETH)
        rin = int(m["reserves"][i])
        for size in (min(10 ** 15, rin // 1000), min(10 ** 16, rin // 25)):
            if size == 0:
                skipped.append(dict(pool=m["pool"], size=str(size), reason="резерв WETH пары слишком мал", reserves=m["reserves"]))
                continue
            try:
                buy, fund = base.legs(c, m, [base.tx(base.WETH, "deposit()", value=size)], base.WETH, size)
                sell, _ = base.legs(c, m, fund, m["tokens"][1 - i], int(buy["net"]))
            except Exception as e:  # noqa: BLE001 — пул не прошёл процедуру: причина в итог
                skipped.append(dict(pool=m["pool"], size=str(size), reason=repr(e)[:300], reserves=m["reserves"]))
                continue
            cases.append(dict(pool=m["pool"], buy=buy, sell=sell))
    market = dict(selector=tag, markets=rows, cases=cases, imbalanced=[])
    result = module.capture(market, json.loads(a.module.read_bytes()), URL) if cases else {}
    out = dict(chain=8453, block=number, selector=tag, factory=base.FACTORY, markets=rows, skipped=skipped,
               pair_cases=cases, module=result)
    a.output.write_text(json.dumps(out, indent=2, default=str) + "\n", encoding="utf8")
    print(json.dumps(dict(block=number, cases=len(cases), skipped=skipped,
                          module=[(x["mode"], x["pool"], x["buy"]["paid"], x["sell"]["paid"]) for x in result.get("cases", [])])))


if __name__ == "__main__":
    main()
