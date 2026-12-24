#!/usr/bin/env python3
"""Файл: tools/bsc_record/dexdex_universe.py
Что делает: запись для tests/dexdex_universe.rs (решение 563, этап 2 DEX ↔ DEX — вселенная пулов сети): перечисление
  пар V2-фабрики по СОСТОЯНИЮ своего узла точно как бот (pools/universe_enum.rs), всё на одном блоке (голова при
  запуске), только чтение (eth_chainId, eth_blockNumber, eth_call, web3_sha3); ключей и транзакций нет:
  - allPairsLength() фабрики;
  - aggregate3 Multicall3 allPairs(i) для i в [--from, --from + --n) — ответ узла целиком;
  - aggregate3 getReserves() найденных пар — ответ целиком; «alive» — сколько пар с обоими резервами > 0;
  - aggregate3 token0()/token1() живых пар — ответ целиком;
  - aggregate3 getPair(x, y) фабрики для всех пар хабов --hub (волна 0) — ответ целиком; «hub_found» — ненулевых;
  - этап 2б: eth_getLogs событий создания за последние --logs-blocks блоков (куском не больше предела узла) у каждого
    --created «вид адрес событие» (вид — dex.kind бота, событие — подпись, например
    «balancer_v2 0xBA12… TokensRegistered(bytes32,address[],address[])», «uniswap_v4 0x… Initialize(bytes32,address,address,uint24,int24,address,uint160,int24)»,
    «algebra 0x… Pool(address,address,address)») — ответ узла как есть, для разбора хвоста вселенной
    (pools/universe_tail.rs parse, universe_balancer.rs);
  - этап 2в: --registry «вид фабрика» — aggregate3 счётчиков перечисления в порядке pools/universe_registry.rs FORMS
    (allPairsLength, allPoolsLength, pool_count, getNumberOfLBPairs, poolCount, poolsLength, pairLength) — ответ целиком, и какой
    ответил первым (answered — имя формы как в коде, count); --state «вид адрес подпись аргумент…» — eth_call геттера
    состояния (например «uniswap_v4 <StateView> getSlot0(bytes32) <PoolId>», «pancakeswap_infinity_bin <менеджер>
    getBin(bytes32,uint24) <PoolId> <корзина>», «balancer_v2 <Vault> getPoolTokens(bytes32) <poolId>») — ответ как есть
    (pools/universe_state.rs).
  Селекторы считает узел (web3_sha3), числа в скрипт не зашиваются.
Что пишет: tests/data/dexdex_universe_<сеть>_<дата>/record.json (--out): chainId, блок, фабрика, Multicall3, хабы,
  по каждому шагу {calls, input, result}; последней строкой — сводка.
Запуск (из корня репозитория, машина с узлом сети; фабрика и хабы — из настроек DEX бота этой сети):
  python3 tools/bsc_record/dexdex_universe.py --rpc http://127.0.0.1:8545 --net bsc --factory 0x… --hub 0x… --hub 0x…
Кто вызывает: человек / серверный ИИ по промпту судьи. От чего зависит: стандартная библиотека,
  tools/arbitrum_record/stdhttp.py, tools/bsc_record/rec_rpc.py.
Источники: IUniswapV2Factory / IUniswapV2Pair — https://github.com/Uniswap/v2-core/tree/master/contracts/interfaces ;
  Multicall3 aggregate3 — https://github.com/mds1/multicall3 (src/Multicall3.sol); ABI —
  https://docs.soliditylang.org/en/latest/abi-spec.html .
"""
import argparse
import datetime
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(ROOT, "tools", "arbitrum_record"))
sys.path.insert(0, HERE)
from rec_rpc import Node, addr, word, words  # noqa: E402


def args():
    """Параметры запуска."""
    p = argparse.ArgumentParser(description="Запись для tests/dexdex_universe.rs (решение 563)")
    p.add_argument("--rpc", required=True, help="HTTP своего узла сети")
    p.add_argument("--net", required=True, help="имя сети для каталога записи: bsc, base, ethereum")
    p.add_argument("--factory", required=True, help="адрес V2-фабрики (dex.factory DEX бота)")
    p.add_argument("--multicall", required=True, help="адрес Multicall3 (= dex.multicall3 бота)")
    p.add_argument("--hub", action="append", default=[], help="токен-хаб волны 0 (несколько раз)")
    p.add_argument("--from", dest="start", type=int, default=0, help="первый индекс allPairs")
    p.add_argument("--n", type=int, default=100, help="сколько индексов (= dex_dex.universe_batch)")
    p.add_argument("--created", action="append", default=[], help="«вид адрес подпись_события» (несколько раз)")
    p.add_argument("--logs-blocks", type=int, default=5000, help="сколько последних блоков для --created")
    p.add_argument("--registry", action="append", default=[], help="«вид фабрика» (несколько раз)")
    p.add_argument("--state", action="append", default=[], help="«вид адрес подпись аргумент…» (несколько раз)")
    p.add_argument("--out", default="")
    return p.parse_args()


def tuple_array(calls):
    """ABI aggregate3((address,bool,bytes)[]) без селектора: allowFailure = true."""
    n = len(calls)
    head, tails, off = [], [], 32 * n
    for target, data in calls:
        body = data[2:]
        ln = len(body) // 2
        pad = body + "0" * ((64 - len(body) % 64) % 64)
        t = word(target) + word(1) + word(96) + word(ln) + pad
        head.append(word(off))
        tails.append(t)
        off += len(t) // 2
    return word(32) + word(n) + "".join(head) + "".join(tails)


def aggregate(node, mc, sel_agg, calls, block):
    """Один eth_call aggregate3 на блоке. Возвращает {calls, input, result|error} — ответ узла как есть."""
    data = sel_agg + tuple_array(calls)
    j = node.call("eth_call", [{"to": mc, "input": data}, block])
    return {"calls": len(calls), "input": data, **({"result": j["result"]} if "result" in j else {"error": j.get("error")})}


def results(rec):
    """Разбор ответа aggregate3: [(success, returnData hex)]."""
    w = words(rec["result"])
    n = int(w[1], 16)
    out = []
    for i in range(n):
        at = (int(w[2 + i], 16) + 64) // 32
        ok = int(w[at], 16) == 1
        ln = int(w[at + 2], 16)
        data = "".join(w[at + 3:at + 3 + (ln + 31) // 32])[:ln * 2]
        out.append((ok, data))
    return out


def main():
    a = args()
    node = Node(a.rpc)
    chain = int(node.ok("eth_chainId", []), 16)
    block = node.ok("eth_blockNumber", [])
    s = {k: node.sel(k) for k in ["aggregate3((address,bool,bytes)[])", "allPairsLength()", "allPairs(uint256)",
                                  "getReserves()", "token0()", "token1()", "getPair(address,address)"]}
    total = node.call("eth_call", [{"to": a.factory, "input": s["allPairsLength()"]}, block])
    agg = s["aggregate3((address,bool,bytes)[])"]
    rec = {"chain_id": chain, "block": int(block, 16), "factory": a.factory, "multicall": a.multicall, "hubs": a.hub,
           "all_pairs_length": total}
    rec["all_pairs"] = aggregate(node, a.multicall, agg,
                                 [(a.factory, s["allPairs(uint256)"] + word(i)) for i in range(a.start, a.start + a.n)],
                                 block)
    pairs = [addr(d) for ok, d in results(rec["all_pairs"]) if ok and len(d) == 64]
    rec["reserves"] = aggregate(node, a.multicall, agg, [(p, s["getReserves()"]) for p in pairs], block)
    alive = [p for p, (ok, d) in zip(pairs, results(rec["reserves"]))
             if ok and len(d) >= 128 and int(d[:64], 16) > 0 and int(d[64:128], 16) > 0]
    rec["alive"] = len(alive)
    rec["tokens"] = aggregate(node, a.multicall, agg,
                              [c for p in alive for c in [(p, s["token0()"]), (p, s["token1()"])]], block)
    hubs = sorted(set(h.lower() for h in a.hub))
    hp = [(x, y) for i, x in enumerate(hubs) for y in hubs[i + 1:]]
    rec["hub_pairs"] = aggregate(node, a.multicall, agg,
                                 [(a.factory, s["getPair(address,address)"] + word(x) + word(y)) for x, y in hp], block)
    rec["hub_found"] = sum(1 for ok, d in results(rec["hub_pairs"]) if ok and int(d or "0", 16) != 0) if hp else 0
    rec["created"] = []
    for line in a.created:
        kind, where, sig = line.split(None, 2)
        topic = node.ok("web3_sha3", ["0x" + sig.encode().hex()])
        head = int(block, 16)
        logs = node.call("eth_getLogs", [{"address": where, "topics": [topic],
                                          "fromBlock": hex(max(0, head - a.logs_blocks + 1)), "toBlock": block}])
        rec["created"].append({"kind": kind, "address": where, "event": sig, "topic": topic, "logs": logs})
    forms = [("AllPairs", "allPairsLength()"), ("AllPools", "allPoolsLength()"), ("PoolList", "pool_count()"),
             ("LbPairs", "getNumberOfLBPairs()"), ("Lookup", "poolCount()"), ("Slice", "poolsLength()"), ("SwapPairs", "pairLength()")]
    rec["registry"] = []
    for line in a.registry:
        kind, fac = line.split()
        counts = aggregate(node, a.multicall, agg, [(fac, node.sel(sig)) for _, sig in forms], block)
        got = [(name, int(d, 16)) for (name, _), (ok, d) in zip(forms, results(counts)) if ok and len(d) == 64]
        rec["registry"].append({"kind": kind, "factory": fac, "counts": counts,
                                "answered": got[0][0] if got else None, "count": got[0][1] if got else None})
    rec["state"] = []
    for line in a.state:
        kind, to, sig, *rest = line.split()
        data = node.sel(sig) + "".join(word(int(x, 0)) for x in rest)
        rec["state"].append({"kind": kind, "to": to, "sig": sig, "args": rest,
                             "answer": node.call("eth_call", [{"to": to, "input": data}, block])})
    day = datetime.date.today().isoformat()
    out = a.out or os.path.join(ROOT, "tests", "data", f"dexdex_universe_{a.net}_{day}", "record.json")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w") as f:
        json.dump(rec, f, indent=1)
    print(json.dumps({"out": out, "block": rec["block"], "pairs": len(pairs), "alive": rec["alive"],
                      "hub_found": rec["hub_found"]}, ensure_ascii=False))


if __name__ == "__main__":
    main()
