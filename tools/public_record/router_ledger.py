"""Файл: tools/public_record/router_ledger.py
Что делает: П14 — две записи решения 580 (RouterLedger, SashimiSwap Ethereum) с публичного архивного узла:
  R3 (тест Т8) — на блоке прежних записей кошельков (sashimi_ethereum_wallets, 26 494 988) для каждой покупки кошелька —
    одна eth_simulateV1 без stateOverrides: CREATE адаптера RouterLedgerAdapter (код карточки ui/src/assets/
    router-ledger-ethereum.json) от плательщика, approve, swapFrom покупки; у оплаченных продаж — ещё approve и swapFrom
    обратно (цикл с зачётом базы); отдельно — получатель = пара. Плательщик — держатель монеты из записи, балансы его.
  R2 (тест Т7) — два соседних блока, где касса Router02 изменилась: ответы пачки per_block_ledger.rs (код держателя,
    getReserves, getTokenInPair×2, balanceOf) по всем парам с этой монетой на обоих блоках и логи Sync этих пар.
  Пишет tests/data/router_ledger_ethereum_<дата>/{adapter.json.gz, cash.json.gz, README.md}.
Кто вызывает: python3 tools/public_record/router_ledger.py --block N [--rpc URL]. N — блок, где касса изменилась.
От чего зависит: pub.py, tools/arbitrum_record/camelot_v2.py (keccak256), записи first_run_dex_2026-11-26/sashimi_ethereum_*.
Ошибки: отказ узла — наружу; откат внутри симуляции — данные записи.
"""

import argparse
import gzip
import json
import sys

import pub

sys.path.insert(0, str(pub.ROOT / "tools/arbitrum_record"))
from camelot_v2 import keccak256  # noqa: E402

SYNC = "0x1c411e9a96e071241c2f21f7726b17ae89e3cab4c78be50e062b03a9fffbbad1"
W = pub.word


def sel(sig):
    return "0x" + keccak256(sig.encode()).hex()[:8]


def archive(name):
    path = pub.ROOT / f"tests/data/first_run_dex_2026-11-26/sashimi_ethereum_{name}.json.gz"
    return json.loads(gzip.decompress(path.read_bytes()))


def created(sender, nonce):
    """Адрес контракта CREATE: keccak(rlp([sender, nonce]))[12..]. Ошибок нет."""
    n = b"\x80" if nonce == 0 else nonce.to_bytes((nonce.bit_length() + 7) // 8, "big")
    if len(n) > 1 or n[0] > 0x80:
        n = bytes([0x80 + len(n)]) + n
    body = b"\x94" + bytes.fromhex(sender[2:]) + n
    return "0x" + keccak256(bytes([0xC0 + len(body)]) + body).hex()[-40:]


def adapter(node, tag, card, deadline):
    """R3: строки симуляций по записи кошельков. Возвращает: список {pool, payer, …, calls: ответы узла}."""
    swap = sel("swapFrom(address,address,uint256,uint256,address,uint256)")
    rows, pools = [], {p["pool"]: p for p in archive("registry")["pools"]}

    def run(row, to_pair):
        who, tin = row["payer"], row["input"]
        tout = next(t for t in pools[row["pool"]]["tokens"] if t != tin)
        at = created(who, int(node.ok("eth_getTransactionCount", [who, tag]), 16))
        amount, back = int(row["amount"]), row["sell"] if row.get("sell") and not to_pair else None
        to = row["pool"] if to_pair else who
        calls = [{"data": card["data"]}, {"to": tin, "data": sel("approve(address,uint256)") + W(at) + W(amount)},
                 {"to": at, "data": swap + W(tin) + W(tout) + W(amount) + W(1) + W(to) + W(deadline)}]
        if back and row["buy"]["stage"] == "paid" and back["stage"] == "paid":
            got = int(row["buy"]["credit"])
            calls += [{"to": tout, "data": sel("approve(address,uint256)") + W(at) + W(got)},
                      {"to": at, "data": swap + W(tout) + W(tin) + W(got) + W(1) + W(who) + W(deadline)}]
        ask = [{"from": who, "input": c["data"], "gas": "0xa00000", **({"to": c["to"]} if "to" in c else {})} for c in calls]
        res = node.ok("eth_simulateV1", [{"blockStateCalls": [{"calls": ask}], "validation": False}, tag])[0]["calls"]
        for i, c in enumerate(res):  # логи не нужны тесту; код адаптера одинаков — первая строка целиком, дальше — хеш
            c.pop("logs", None)
            if i == 0 and rows:
                c["returnData"] = "keccak:" + keccak256(bytes.fromhex(c["returnData"][2:])).hex()
        rows.append({"pool": row["pool"], "payer": who, "input": tin, "output": tout, "amount": str(amount), "recipient": to,
                     "adapter": at, "asked": [{k: v for k, v in c.items() if k != "data" or i} for i, c in enumerate(calls)],
                     "calls": res})

    wallets = [r for r in archive("wallets")["wallets"] if r["buy"]["stage"] in ("paid", "settlement") and int(r["buy"].get("nominal") or 0)]
    for r in wallets:
        run(r, False)
    run(next(r for r in wallets if r["buy"]["stage"] == "paid"), True)
    return rows


def cash(node, block):
    """R2: ответы пачки держателя на блоках block − 1 и block по парам монеты, чья касса изменилась."""
    d = archive("registry")
    holder, blocks = d["origin"]["router"], []
    bal = lambda t, tag: node.ok("eth_call", [{"to": t, "data": sel("balanceOf(address)") + W(holder)}, tag])
    heads = [node.ok("eth_getBlockByNumber", [hex(n), False]) for n in (block - 1, block)]
    tags = [{"blockHash": h["hash"], "requireCanonical": True} for h in heads]
    moved = [t for t in d["router_balances"] if bal(t, tags[0]) != bal(t, tags[1])]
    pairs = [p for p in d["pools"] if set(p["tokens"]) & set(moved)]
    for h, tag in zip(heads, tags):
        view = lambda to, data: node.ok("eth_call", [{"to": to, "data": data}, tag])
        read = {p["pool"]: {"tokens": p["tokens"], "reserves": view(p["pool"], sel("getReserves()")),
                            "ledger": [view(holder, sel("getTokenInPair(address,address)") + W(p["pool"]) + W(t)) for t in p["tokens"]]}
                for p in pairs}
        toks = sorted({t for p in pairs for t in p["tokens"]})
        blocks.append({"number": int(h["number"], 16), "hash": h["hash"], "timestamp": int(h["timestamp"], 16),
                       "holder_code": node.ok("eth_getCode", [holder, tag]), "pairs": read, "cash": {t: bal(t, tag) for t in toks}})
    sync = node.ok("eth_getLogs", [{"address": [p["pool"] for p in pairs], "topics": [SYNC], "blockHash": heads[1]["hash"]}])
    return {"holder": holder, "moved": moved, "blocks": blocks, "sync": sync}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--block", type=int, required=True)
    ap.add_argument("--rpc", default="https://eth.drpc.org")
    ap.add_argument("--rps", type=float, default=3.0)
    a = ap.parse_args()
    node = pub.Rpc(1, a.rps, a.rpc)
    card = json.loads((pub.ROOT / "ui/src/assets/router-ledger-ethereum.json").read_text("utf-8"))
    head = node.ok("eth_getBlockByNumber", [hex(archive("registry")["height"]), False])
    if head["stateRoot"] != archive("registry")["state_root"]:
        raise SystemExit("блок записи кошельков у узла другой")
    node.block = {"number": int(head["number"], 16), "hash": head["hash"], "timestamp": int(head["timestamp"], 16)}
    tag = {"blockHash": head["hash"], "requireCanonical": True}
    moved = cash(node, a.block)
    rows = adapter(node, tag, card, node.block["timestamp"] + 3600)
    d = pub.save(f"router_ledger_ethereum_{pub.today()}",
                 {"adapter.json": {"block": node.block, "rows": rows}, "cash.json": moved},
                 "RouterLedger (SashimiSwap Ethereum): адаптер и касса держателя (580-R2, R3; П14)",
                 [pub.source(node) + " Это блок adapter.json (stateRoot = запись sashimi_ethereum_registry).",
                  f"cash.json: блоки {moved['blocks'][0]['number']} ({moved['blocks'][0]['hash']}) и {moved['blocks'][1]['number']} "
                  f"({moved['blocks'][1]['hash']}).", "Скрипт: tools/public_record/router_ledger.py. Подмен состояния нет.",
                  "Тесты: tests/router_ledger_adapter.rs."], gz=("adapter.json", "cash.json"))
    print(d, len(rows), moved["moved"], len(moved["blocks"][0]["pairs"]), len(moved["sync"]))


if __name__ == "__main__":
    main()
