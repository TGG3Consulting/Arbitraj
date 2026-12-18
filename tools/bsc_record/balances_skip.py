#!/usr/bin/env python3
"""Файл: tools/bsc_record/balances_skip.py
Что делает: запись для tests/balances_skip.rs (решение 568, С9, К16 — сбой одного токена не роняет балансы кошелька).
  Только чтение своего узла (eth_chainId, eth_getBlockByNumber, eth_getCode, eth_call, web3_sha3); транзакций, ключей и
  подписей нет, кошелёк бота не нужен (владелец — --owner, по умолчанию 0x…dEaD). Всё — на одном блоке (голова при
  запуске):
  - eth_getCode каждого токена (длина кода; 0 — адрес без кода);
  - aggregate3 Multicall3 точно как бот (wallet/balances_mc.rs all_units): первым getEthBalance(owner) к Multicall3,
    дальше balanceOf(owner) каждого токена, allowFailure = true — ответ узла целиком;
  - aggregate3_gas_fail — те же вызовы, но getEthBalance отправлен не Multicall3, а первому токену-контролю (у
    ERC-20 такой функции нет: откат первого вызова — газ, ошибка всего вызова);
  - single — по каждому токену отдельные eth_call balanceOf(owner) и decimals() (путь без dex.multicall3 и
    tokens.rs decimals) — ответ узла целиком (result или error с кодом и текстом).
Токены по умолчанию — живой случай сети Ethereum (chainId 1): TRBOLD и SENSO откатывают decimals(), у ASTRADAOOLD нет
  кода; контроль — USDT (0xdAC1…1ec7); проба отката balanceOf — сам Multicall3 (функции balanceOf у него нет, fallback
  нет — success = false, ответ записанный, а не придуманный). Свои токены — --token ИМЯ=0x… (можно несколько; тогда
  умолчания не берутся, первый — контроль).
Что пишет: tests/data/balances_skip/record.json (--out) — chainId, блок, время блока, Multicall3, владелец, токены с
  длиной кода, запросы и ответы узла как есть; последней строкой — сводка (у кого откат, пусто, отказ decimals).
Запуск (из корня репозитория, машина с узлом Ethereum): python3 tools/bsc_record/balances_skip.py --rpc http://127.0.0.1:8545
Кто вызывает: человек / серверный ИИ по промпту судьи. От чего зависит: стандартная библиотека,
  tools/arbitrum_record/stdhttp.py, tools/bsc_record/rec_rpc.py.
Источники: Multicall3 aggregate3 / getEthBalance — https://github.com/mds1/multicall3 (src/Multicall3.sol); адрес
  0xcA11bde05977b3631167028862bE2a173976CA11 — README того же репозитория; balanceOf / decimals —
  https://eips.ethereum.org/EIPS/eip-20 ; ABI-кодирование — https://docs.soliditylang.org/en/latest/abi-spec.html .
"""
import argparse
import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(ROOT, "tools", "arbitrum_record"))
sys.path.insert(0, HERE)
from rec_rpc import Node, word, words  # noqa: E402

MULTICALL3 = "0xcA11bde05977b3631167028862bE2a173976CA11"
DEAD = "0x000000000000000000000000000000000000dEaD"
# Живой случай (сеть Ethereum, chainId 1) и контроль. Первый — контроль (у него всё должно читаться).
LIVE = [("USDT", "0xdAC17F958D2ee523a2206206994597C13D831ec7"),
        ("TRBOLD", "0x0ba45a8b5d5575935b8158a88c631e9f9c95a2e5"),
        ("SENSO", "0xc19b6a4ac7c7cc24459f08984bbd09664af17bd1"),
        ("ASTRADAOOLD", "0x7e9c15c43f0d6c4a12e6bdff7c7d55d0f80e3e23")]


def args():
    """Параметры запуска."""
    p = argparse.ArgumentParser(description="Запись для tests/balances_skip.rs (решение 568)")
    p.add_argument("--rpc", required=True, help="HTTP своего узла, например http://127.0.0.1:8545")
    p.add_argument("--chain-id", type=int, default=1, help="ожидаемый chainId (токены по умолчанию — Ethereum, 1)")
    p.add_argument("--multicall", default=MULTICALL3, help="адрес Multicall3 (= dex.multicall3 бота)")
    p.add_argument("--owner", default=DEAD, help="владелец для balanceOf / getEthBalance (не кошелёк бота)")
    p.add_argument("--token", action="append", default=[], help="ИМЯ=0x… (первый — контроль); без них — живой случай")
    p.add_argument("--out", default=os.path.join(ROOT, "tests", "data", "balances_skip", "record.json"))
    return p.parse_args()


def aggregate3(sel, calls):
    """Данные вызова aggregate3((address,bool,bytes)[]) — allowFailure = true у всех (как node/multicall.rs encode)."""
    heads, tails, at = [], [], 32 * len(calls)
    for to, data in calls:
        raw = data[2:]
        size = len(raw) // 2
        tail = word(to) + word(1) + word(0x60) + word(size) + raw.ljust((size + 31) // 32 * 64, "0")
        heads.append(word(at))
        tails.append(tail)
        at += len(tail) // 2
    return sel + word(0x20) + word(len(calls)) + "".join(heads) + "".join(tails)


def results(raw):
    """Сводка ответа aggregate3 для человека: [(success, returnData)]. Тест разбирает ответ кодом бота, не этим."""
    w = words(raw)
    n, out = int(w[1], 16), []
    for k in range(n):
        base = 2 + int(w[2 + k], 16) // 32
        ok, off = int(w[base], 16) == 1, base + int(w[base + 1], 16) // 32
        size = int(w[off], 16)
        out.append((ok, "0x" + "".join(w[off + 1:off + 1 + (size + 31) // 32])[:size * 2]))
    return out


def main():
    a = args()
    node = Node(a.rpc)
    chain = int(node.ok("eth_chainId", []), 16)
    tokens = [(t.split("=", 1)[0], t.split("=", 1)[1]) for t in a.token] or LIVE
    if not a.token and chain != a.chain_id:
        sys.exit(f"узел сети {chain}, а токены по умолчанию — сети {a.chain_id}: задайте --token или другой --rpc")
    head = node.ok("eth_getBlockByNumber", ["latest", False])
    block = head["number"]
    sel = {s: node.sel(s) for s in ["aggregate3((address,bool,bytes)[])", "getEthBalance(address)",
                                     "balanceOf(address)", "decimals()"]}
    gas = sel["getEthBalance(address)"] + word(a.owner)
    of = sel["balanceOf(address)"] + word(a.owner)
    listed = tokens + [("MULTICALL3_PROBE", a.multicall)]
    rec = {"about": "решение 568 (С9, К16): tools/bsc_record/balances_skip.py", "chain_id": chain, "block": block,
           "block_time": int(head["timestamp"], 16), "date": time.strftime("%Y-%m-%d", time.gmtime(int(head["timestamp"], 16))),
           "multicall": a.multicall, "owner": a.owner, "selectors": sel, "tokens": [], "single": {}}
    for name, t in listed:
        code = node.ok("eth_getCode", [t, block])
        rec["tokens"].append({"name": name, "address": t, "code_len": (len(code) - 2) // 2})
    for key, first in [("aggregate3", a.multicall), ("aggregate3_gas_fail", tokens[0][1])]:
        calls = [(first, gas)] + [(t, of) for _, t in listed]
        data = aggregate3(sel["aggregate3((address,bool,bytes)[])"], calls)
        params = [{"to": a.multicall, "input": data}, block]
        rec[key] = {"calls": calls, "params": params, "response": node.call("eth_call", params)}
    for name, t in listed:
        rec["single"][t] = {k: node.call("eth_call", [{"to": t, "input": d}, block])
                            for k, d in [("balanceOf", of), ("decimals", sel["decimals()"])]}
    os.makedirs(os.path.dirname(a.out), exist_ok=True)
    with open(a.out, "w", encoding="utf-8") as f:
        json.dump(rec, f, ensure_ascii=False, indent=1)
    got = results(rec["aggregate3"]["response"]["result"])[1:]
    for (name, t), (ok, ret), c in zip(listed, got, rec["tokens"]):
        dec = rec["single"][t]["decimals"]
        print(f"{name:16} код {c['code_len']:6} байт; balanceOf: {'ok' if ok else 'откат'} {len(ret) // 2 - 1} байт; "
              f"decimals: {'ошибка ' + str(dec['error']) if 'error' in dec else dec['result']}")
    print(f"Запись: {a.out} (блок {int(block, 16)}, chainId {chain})")


if __name__ == "__main__":
    main()
