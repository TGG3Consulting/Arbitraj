#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/tristero_fills.py
Что делает: решение 585 ч. 4 (шлюз подписи Tristero) — роутер Tristero V3 и состоявшиеся исполнения ЧУЖИХ ордеров,
  только чтение: код роутера (keccak, сам код), исходник Sourcify (сеть 8453, exact_match; отличия кода Arbitrum —
  только в immutable), и на каждую транзакцию из --tx: input, nonce, квитанция, время блока, Permit2 nonceBitmap слова
  этого ордера на блоках [b − span, b + span] (кто и когда погасил nonce).
  Историю состояния отдаёт только архивный узел (--archive); остальное — --rpc.
  Пишет tests/data/arbitrum_tristero_<дата>/{router.json, fills.json, blocks.json (хеши
  блоков у обоих узлов совпали), meta.json, raw_rpc.json}.
  Тесты — src/venues/bsc_dex/tristero/{fills_tests, settle_tests, accepted_tests}.rs.
Кто вызывает: вручную (python3 tools/arbitrum_record/tristero_fills.py --rpc URL --archive URL --tx 0x… --tx 0x…).
От чего зависит: newfam_rec.py (белый список методов); Sourcify — urllib. Ключей, подписей,
  публикаций нет.
Ошибки: код 2 — у роутера нет кода; отличие кода вне immutable, чужой селектор или ошибка узла — исключение.
"""

import argparse
import json
import sys
import urllib.request

import newfam_rec as r

ROUTER = "0x3341f2d46441118e3fb819e5b0166e25cfc4b3a1"
PERMIT2 = "0x000000000022d473030f116ddee9f6b43ac78ba3"
SOURCIFY = "https://sourcify.dev/server/v2/contract/8453/{}?fields=sources,runtimeBytecode,compilation"
ORDER = ("(address,(address,address,uint256,uint256,uint256,uint128),uint256,address,address,string,bytes)")
SEND = ("send(" + ORDER + ",(uint256,bytes),(address,(address,bool,uint256,bytes)[],address,address),uint256,"
        "(address,((address,uint256),uint256,uint256),bytes))")


def source(code):
    """Исходник роутера и сверка кода: вне immutable код Arbitrum = проверенному коду Base. Ошибки: расхождение."""
    j = json.load(urllib.request.urlopen(SOURCIFY.format(ROUTER), timeout=60))
    rb = j["runtimeBytecode"]
    base = bytes.fromhex(rb["onchainBytecode"][2:])
    skip = {i for v in rb["immutableReferences"].values() for x in v for i in range(x["start"], x["start"] + x["length"])}
    diff = [i for i in range(max(len(base), len(code))) if i not in skip and base[i:i + 1] != code[i:i + 1]]
    assert not diff, f"код вне immutable отличается: {diff[:5]}"
    imm = {k: {"base": "0x" + base[v[0]["start"]:][:32].hex(), "arbitrum": "0x" + code[v[0]["start"]:][:32].hex()}
           for k, v in rb["immutableReferences"].items()}
    own = {k: v["content"] for k, v in j["sources"].items() if k.startswith("src/")}
    return {"url": SOURCIFY.format(ROUTER), "match": j.get("match"), "compiler": j["compilation"]["compilerVersion"],
            "name": j["compilation"]["fullyQualifiedName"], "immutables": imm, "sources": own}


def head_words(data):
    """Отправитель и nonce из input send(). Ошибки: чужой селектор — AssertionError."""
    b = bytes.fromhex(data[2:])
    assert b[:4].hex() == r.sel(SEND), "транзакция не send()"
    word = lambda i: int.from_bytes(b[4 + i:36 + i], "big")
    return "0x" + format(word(word(0)), "040x"), word(word(32))


def fill(node, old, h, span):
    """Одна запись исполнения. Ошибки: ответ узла с ошибкой — RuntimeError."""
    tx = node.ok("eth_getTransactionByHash", [h])
    rc = old.ok("eth_getTransactionReceipt", [h])  # публичный arb1 часть старых квитанций не читает
    owner, nonce = head_words(tx["input"])
    b = int(tx["blockNumber"], 16)
    arg = r.ad(owner) + r.w(nonce >> 8)
    bits = {}
    for n in range(b - span, b + span + 1):
        res = r.call(old, PERMIT2, "nonceBitmap(address,uint256)", arg, hex(n))
        bits[str(n)] = res["result"]
    t = node.ok("eth_getBlockByNumber", [hex(b), False])["timestamp"]
    return {"hash": h, "block": b, "timestamp": int(t, 16), "owner": owner, "nonce": str(nonce), "bitmaps": bits,
            "tx": {k: tx.get(k) for k in ("from", "to", "input", "value", "nonce", "blockNumber")},
            "receipt": {k: rc.get(k) for k in ("status", "blockHash", "blockNumber", "transactionHash", "gasUsed", "logs")}}


def blocks(node, old, fills, d):
    """Хеши блоков, на которых читалось состояние: архивный узел против --rpc. Пишет blocks.json. Ошибки: расхождение."""
    rows = {}
    for n in sorted({int(b) for f in fills for b in f["bitmaps"]}):
        a, b = (x.ok("eth_getBlockByNumber", [hex(n), False]) for x in (node, old))
        assert (a["hash"], a["stateRoot"]) == (b["hash"], b["stateRoot"]), f"блок {n}: узлы расходятся"
        rows[str(n)] = {"hash": a["hash"], "stateRoot": a["stateRoot"]}
    for f in fills:
        assert f["receipt"]["blockHash"] == rows[str(f["block"])]["hash"], f"{f['hash']}: квитанция из другого блока"
    r.save(d, "blocks.json", {"rpc": node.url, "archive": old.url, "blocks": rows})


def main():
    ap = argparse.ArgumentParser(description="Роутер и исполнения Tristero V3 (решение 585 ч. 4)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--archive", required=True, help="узел с историей состояния (nonceBitmap на старых блоках)")
    ap.add_argument("--tx", action="append", required=True, help="хеш транзакции send() роутера")
    ap.add_argument("--span", type=int, default=4, help="блоков nonceBitmap до и после исполнения")
    ap.add_argument("--rps", type=float, default=5.0)
    ap.add_argument("--archive-rps", type=float, default=0.5, help="предел архивного узла (публичный отвечает 429)")
    a = ap.parse_args()
    node, old = r.ReadNode(a.rpc, a.rps), r.ReadNode(a.archive, a.archive_rps)
    b = r.head(node)
    code = node.ok("eth_getCode", [ROUTER, hex(b)])
    if code == "0x":
        sys.exit(2)
    d = r.out_dir("tristero")
    r.save(d, "router.json", {"chain": 42161, "block": b, "address": ROUTER, "permit2": PERMIT2, "send": SEND,
                              "code": code, **r.code(node, ROUTER, hex(b)), "sourcify": source(bytes.fromhex(code[2:]))})
    rows = [fill(node, old, h, a.span) for h in a.tx]
    r.save(d, "fills.json", {"router": ROUTER, "permit2": PERMIT2, "fills": rows})
    blocks(node, old, rows, d)
    node.log += old.log
    r.finish(node, d, {"block": b, "txs": len(a.tx), "archive_requests": old.n})


if __name__ == "__main__":
    main()
