#!/usr/bin/env python3
"""Снимает запись решений 609 и 614 на BSC: ПРОДАЖА через исполнитель с minOut 1 и остатки монеты вокруг неё. Из корня:
python3 tools/bsc_record/exit_sale_614.py --rpc URL --out tests/data/exit_sale_614
Первый симулированный блок — покупка на 10 USDT (Liquidity Book — на 1) через тот же пул и разрешение; второй — ровно те вызовы, что шлёт бот
(exec/executor/sale_probe.rs): balanceOf монеты у кошелька и у пула, execute, те же чтения. Рядом — откат той же продажи с
minOut = получено + 1. Исполнители v5, v6, v7: Uniswap V4 и Infinity CL (записанные пулы); v6: такие же пулы с крючком, который
может менять дельты; v5: по пулу на вид шага и SMARS (настоящий налог) двумя парами V2 через WBNB. Код исполнителя и балансы — подмены из записей executor_v*_bsc_live.
Только чтение: ключей нет, ничего не подписывается; кошелёк условный, один закреплённый блок.
"""
import argparse
import datetime
import gzip
import json
from pathlib import Path

from buy_bound_591 import MAX, ROOT, USDT, Node, w, words
from sell_min_607 import got

SELL, U = "0x4bb8ce75", USDT[2:]
USDC, WBNB = "0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d", "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c"
FOLDERS = {"v5": "executor_v5_bsc_live_2026-11-23", "v6": "executor_v6_bsc_live", "v7": "executor_v7_bsc_live_2026-12-23"}
# Живые пулы, крючок которых может менять дельты: (вид, менеджер / Vault, монета, ключ).
HOOKED = [
    (19, "0x28e2ea090877bf75740558f6bfb36a5ffee9e9df", "0x888888f6b7570637a0c89c3290d82afdbdca6666",
     (U, "888888f6b7570637a0c89c3290d82afdbdca6666", "0", "a", "0b1e6e34965ce6ece8a0d3d8f1143edebb8168cc")),
    (20, "0x238a358808379702088667322f80ac48bad5e6c4", "0x2bdb1e297af5b5f0906c5024a1feac3099f86666",
     ("2bdb1e297af5b5f0906c5024a1feac3099f86666", U, "a4e0c64d8833a8a445af70c6bfd1be3b3ae054db",
      "a0ffb9c1ce1fe56963b0321b32e7a0302114058b", "64", "3c0cc1"))]
# По пулу на вид шага: (вид, имя, пул, монета, данные покупки, данные продажи).
KINDS = [
    (3, "Solidly (THENA)", "0x618f9eb0e1a698409621f4f487b563529f003643", USDC, (), ()),
    (5, "DODO", "0xd5f05644ef5d0a36ca8c8b5177ffbd09ec63f92f", USDC, (), ()),
    (6, "WooFi", "0x5520385bfcf07ec87c4c53a7d8d65595dff69fa4", WBNB, (), ()),
    (9, "PancakeSwap StableSwap", "0x3efebc418efb585248a0d2140cfb87afcc2c63dd", USDC, (0, 1), (1, 0)),
    (12, "Nomiswap Stable", "0x1e40450f8e21bb68490d7d91ab422888fb3d60f1", USDC, (), ()),
    (14, "iZiSwap", "0x1ce3082de766ebfe1b4db39f616426631bbb29ac", WBNB, (), ()),
    (15, "KyberSwap DMM", "0xec303ce1edbebf7e71fc7b350341bb6a6a7a6381", WBNB, (), ()),
    (16, "SmarDex", "0xe7b89cbd4e833510f393ccfbe7d433edbb137ab2", "0xfdc66a08b0d0dc44c17bbd471b88f49f50cdd20f", (), ()),
    (18, "Liquidity Book 2.1", "0xf258929a659f68ace4732e36f626d6d1544878ac", WBNB, (), ())]


def stage(version, kind):
    """Подмены, кошелёк, исполнитель и (пул, монета, ключ) записанной пары «покупка, продажа»; вид не важен — kind None."""
    folder = ROOT / "tests/data" / FOLDERS[version]
    plain, packed = folder / "raw_rpc.json", folder / "raw_rpc.json.gz"
    for r in json.loads(plain.read_bytes() if plain.exists() else gzip.decompress(packed.read_bytes())):
        if r["method"] != "eth_simulateV1":
            continue
        block = r["params"][0]["blockStateCalls"][0]
        pair = [c for c in block["calls"] if c["input"].startswith(SELL)]
        x = [words(c["input"]) for c in pair]
        if len(x) == 2 and x[0][0] == w(USDT) and x[1][2] == w(USDT) and kind in (None, int(x[0][8], 16)):
            coin = "0x" + x[1][0][-40:]
            return block["stateOverrides"], pair[0]["from"], pair[0]["to"], ("0x" + x[1][9][-40:], coin, tuple(x[1][15:]))
    raise RuntimeError(f"{version}: записи вида {kind} нет")


SMARS = "0xc0366a104b429f0806bfa98d0008daa9555b2bed"
PAIRS = ((0, "0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae", USDT, WBNB, (2500,)),
         (0, "0xfd94e36c1f84dd91df47600697484ba014862c76", WBNB, SMARS, (2500,)))


def row(node, tag, stamp, version, name, kind, spec=None, data=None, route=None):
    over, wallet, executor, own = stage(version, kind if spec is None else None)
    pool, coin, key = spec or own
    data = data or (key, key)

    def execute(tin, tout, amount, low, extra):
        steps, heads, tails = [(kind, pool, tin, tout, extra)], [], []
        if route:
            steps = route if tin == USDT else [(k, p, b, a, e) for k, p, a, b, e in reversed(route)]
        for k, p, a, b, e in steps:
            body = [w(v) if isinstance(v, int) else v.rjust(64, "0") for v in e]
            heads.append(w(32 * (len(steps) + len(tails))))
            tails += [w(k), w(p), w(a), w(b), w(10000), w(192), w(32 * len(body)), *body]
        top = [w(tin), w(amount), w(tout), w(low), w(stamp + 600), w(192), w(len(steps))]
        return {"from": wallet, "to": executor, "input": SELL + "".join(top + heads + tails)}

    def run(ready, calls):
        blocks = [{"stateOverrides": over, "calls": ready}, {"calls": calls}]
        return [b["calls"] for b in node.ok("eth_simulateV1", [{"blockStateCalls": blocks}, tag])]

    ready = [execute(USDT, coin, 10**18 if kind == 18 else 10**19, 1, data[0]),
             {"from": wallet, "to": coin, "input": "0x095ea7b3" + w(executor) + w(MAX)}]
    reads = [{"from": wallet, "to": coin, "input": "0x70a08231" + w(x)} for x in (wallet, pool)]
    first = run(ready, reads)
    amount = int(first[1][0]["returnData"], 16)
    if not amount:
        raise RuntimeError(f"{name}: покупка {first[0][0]}")
    calls = [*reads, execute(coin, USDT, amount, 1, data[1]), *reads]
    answer = run(ready, calls)[1]
    if any(r["status"] != "0x1" for r in answer):
        raise RuntimeError(f"{name}: {answer[2]}")
    received = got(answer[2], USDT, wallet)
    revert = run(ready, [execute(coin, USDT, amount, received + 1, data[1])])[1][0]
    if revert["status"] != "0x0":
        raise RuntimeError(f"{name}: отката нет")
    return {"case": name, "coin": coin, "wallet": wallet, "caller": executor, "pool": pool, "sold": str(amount),
            "received": str(received), "calls": calls, "answer": answer, "revert": revert}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--rpc", required=True)
    p.add_argument("--out", type=Path, required=True)
    a = p.parse_args()
    node = Node(a.rpc)
    tag = hex(int(node.ok("eth_blockNumber", []), 16) - 3)
    head = node.ok("eth_getBlockByNumber", [tag, False])
    at = (node, tag, int(head["timestamp"], 16))
    rows = [row(*at, v, f"{v}, вид {k}", k) for v in FOLDERS for k in (19, 20)]
    rows += [row(*at, "v6", f"крючок, вид {k}", k, (pool, coin, key)) for k, pool, coin, key in HOOKED]
    rows += [row(*at, "v5", f"вид {k}, {name}", k, (pool, coin, ()), (buy, sell))
             for k, name, pool, coin, buy, sell in KINDS]
    rows.append(row(*at, "v5", "SMARS, вид 0", 0, (PAIRS[1][1], SMARS, ()), ((), ()), PAIRS))
    if node.ok("eth_getBlockByNumber", [tag, False])["hash"] != head["hash"]:
        raise RuntimeError("сменился хеш закреплённого блока")
    body = {"chain_id": int(node.ok("eth_chainId", []), 16), "node": node.ok("web3_clientVersion", []),
            "block": int(tag, 16), "hash": head["hash"], "timestamp": at[2],
            "observed_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(), "rows": rows}
    a.out.mkdir(parents=True, exist_ok=True)
    (a.out / "executor.json").write_text(json.dumps(body, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
