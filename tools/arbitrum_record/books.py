#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/books.py
Что делает: решение 585 ч. 4, запись R2 (проект newfam §4, §10) — книги заявок ончейн своим узлом, только чтение
  (newfam_rec.py: белый список методов, --rps), одним блоком головы:
  --which clober: код MarketFactory (keccak → dex.factory_runtime_hash); рынки — события CreateVolatileMarket /
    CreateStableMarket фабрики (окна --from…голова); по рынку: quoteToken, baseToken, quoteUnit, takerFee, decimals,
    уровни asks / bids (bestPriceIndex, getDepth окнами --window, indexToPrice) и view-квотер getExpectedAmount на
    суммах --sizes обеих сторон (Б1: расчёт = квотер — tests/arbitrum_books_clober.rs);
  --which lighter: код Factory и Router (keccak → dex.factory_runtime_hash / dex.quoter_runtime_hash), factory.router(),
    книги getOrderBookFromId(0…255); по книге: token0/1, sizeTick, priceMultiplier, Router.getLimitOrders(id);
  --which mangrove: код ядра и MgvReader, MGV(), globalUnpacked, openMarkets(false); по рынку и стороне: localUnpacked,
    offerList(olKey, 0, maxRecursionDepth), simulateMarketOrderByVolume(olKey, 0, сумма, false) на --sizes (VolumeData:
    totalGot за комиссией, totalGave, totalGasreq).
  Пишет tests/data/arbitrum_books_<which>_<дата>/book.json, raw_rpc.json, meta.json.
Кто вызывает: record_all.py (--only books_clober,books_lighter,books_mangrove) или вручную.
От чего зависит: newfam_rec.py. Адреса по умолчанию — официальные: Clober v1.1.0 README (clober-dex/core); Lighter V1 —
  Factory (адаптер DefiLlama, Sourcify exact_match), Router — factory.router(); Mangrove 2.0.1 / MgvReader 2.1.0 —
  @mangrovedao/mangrove-deployments 2.2.4-6.
Ошибки: код выхода 0; сбой вызова пишется в запись как {"error"}.
"""

import argparse

import newfam_rec as r

CLOBER = "0x24aC0938C010Fb520F1068e96d78E0458855111D"
LIGHTER = "0x35642792abc96fa1e9ffe5f2f62a539bb80a8af4"
MANGROVE = {"core": "0x109d9CDFA4aC534354873EF634EF63C235F93f61", "reader": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875"}
U64 = (1 << 64) - 1


def arr(h, head_i, k):
    """Динамический массив статических элементов по k слов из ответа h (смещение — слово head_i). Пусто при ошибке."""
    if not h:
        return []
    at = r.word(h, head_i) // 32
    n = r.word(h, at)
    return [[r.word(h, at + 1 + i * k + j) for j in range(k)] for i in range(n)]


def val(res):
    """Первое слово ответа или None."""
    return r.word(res["result"], 0) if "result" in res else None


def decimals(node, t, tag):
    """decimals() монеты или None."""
    return val(r.call(node, t, "decimals()", "", tag))


def clober_side(node, m, bid, tag, window, idx):
    """Уровни стороны [индекс, raw, цена] окнами от лучшего индекса до пустого окна --window подряд."""
    out, empty = [], 0
    while 0 <= idx <= 0xFFFF and empty < 2:
        found = 0
        for k in range(window):
            i = idx - k if bid else idx + k
            if not 0 <= i <= 0xFFFF:
                break
            d = val(r.call(node, m, "getDepth(bool,uint16)", r.w(int(bid)) + r.w(i), tag)) or 0
            if d:
                found += 1
                out.append([i, d, val(r.call(node, m, "indexToPrice(uint16)", r.w(i), tag))])
        empty = 0 if found else empty + 1
        idx = idx - window if bid else idx + window
    return out


def clober(node, a, tag):
    """Запись Clober V1 (см. шапку)."""
    f = a.factory or CLOBER
    rec = {"factory": f, "factory_code": r.code(node, f, tag), "markets": []}
    tops = [r.topic(s) for s in (
        "CreateVolatileMarket(address,address,address,address,uint256,uint256,int24,uint24,uint128,uint128)",
        "CreateStableMarket(address,address,address,address,uint256,uint256,int24,uint24,uint128,uint128)")]
    found = []
    for lo in range(a.from_block, int(tag, 16) + 1, a.log_span):  # одна тема на запрос: предел окна узла больше
        for t in tops:
            found += node.ok("eth_getLogs", [{"address": f, "topics": [t], "fromBlock": hex(lo),
                                              "toBlock": hex(min(lo + a.log_span - 1, int(tag, 16)))}])
    rec["created"] = [{"block": int(x["blockNumber"], 16), "market": "0x" + x["topics"][1][-40:]} for x in found]
    for lg in found:
        m = "0x" + lg["topics"][1][-40:]
        q, b = (r.call(node, m, s, "", tag) for s in ("quoteToken()", "baseToken()"))
        if "result" not in q or "result" not in b:
            continue
        q, b = r.adr(q["result"], 0), r.adr(b["result"], 0)
        qu = val(r.call(node, m, "quoteUnit()", "", tag))
        row = {"market": m, "quote": q, "base": b, "quote_unit": qu, "taker_fee": val(r.call(node, m, "takerFee()", "", tag)),
               "decimals": {q: decimals(node, q, tag), b: decimals(node, b, tag)}, "quotes": []}
        for bid, key in ((False, "asks"), (True, "bids")):
            empty = val(r.call(node, m, "isEmpty(bool)", r.w(int(bid)), tag))
            best = val(r.call(node, m, "bestPriceIndex(bool)", r.w(int(bid)), tag))
            row[key] = [] if empty or best is None else clober_side(node, m, bid, tag, a.window, best)
        for t, dec in ((q, row["decimals"][q]), (b, row["decimals"][b])):
            for amt in r.amounts(dec or 18, a.sizes.split(",")):
                if t == q and qu:  # вход котируемой: bid | expendInput, rawAmount = вход / quoteUnit
                    args = r.w(0xFFFF) + r.w(min(amt // qu, U64)) + r.w(0) + r.w(3)
                else:  # вход базы: ask | expendInput, baseAmount = вход
                    args = r.w(0) + r.w(0) + r.w(amt) + r.w(2)
                row["quotes"].append({"token_in": t, "amount": amt,
                                      "expected": r.call(node, m, "getExpectedAmount(uint16,uint64,uint256,uint8)", args, tag)})
        rec["markets"].append(row)
    return rec


def lighter(node, a, tag):
    """Запись Lighter V1 (см. шапку)."""
    f = a.factory or LIGHTER
    rt = r.call(node, f, "router()", "", tag)
    router = r.adr(rt["result"], 0) if "result" in rt else None
    rec = {"factory": f, "factory_code": r.code(node, f, tag), "router": router,
           "router_code": r.code(node, router, tag) if router else None, "books": []}
    for i in range(256):
        b = r.call(node, f, "getOrderBookFromId(uint8)", r.w(i), tag)
        if "result" not in b or r.word(b["result"], 0) == 0:
            continue
        bk = r.adr(b["result"], 0)
        row = {"book": bk, "id": i}
        for s in ("token0()", "token1()"):
            x = r.call(node, bk, s, "", tag)
            row[s[:-2]] = r.adr(x["result"], 0) if "result" in x else None
        row["size_tick"] = val(r.call(node, bk, "sizeTick()", "", tag))
        row["price_mult"] = val(r.call(node, bk, "priceMultiplier()", "", tag))
        o = r.call(node, router, "getLimitOrders(uint8)", r.w(i), tag) if router else {}
        h = o.get("result")
        cols = [arr(h, j, 1) for j in range(5)]
        row["orders"] = [[c[k][0] for c in cols] for k in range(len(cols[0]))] if h else o
        rec["books"].append(row)
    return rec


def mangrove(node, a, tag):
    """Запись Mangrove (см. шапку)."""
    core, reader = a.core or MANGROVE["core"], a.reader or MANGROVE["reader"]
    rec = {"core": core, "reader": reader, "core_code": r.code(node, core, tag), "reader_code": r.code(node, reader, tag),
           "mgv": r.call(node, reader, "MGV()", "", tag), "markets": []}
    g = r.call(node, reader, "globalUnpacked()", "", tag)
    rec["global"] = [r.word(g["result"], i) for i in range(8)] if "result" in g else g
    depth = rec["global"][6] if isinstance(rec["global"], list) else 0
    om = r.call(node, reader, "openMarkets(bool)", r.w(0), tag)
    for t0, t1, ts in arr(om.get("result"), 0, 3):
        t0, t1 = "0x" + hex(t0)[2:].rjust(40, "0"), "0x" + hex(t1)[2:].rjust(40, "0")
        row = {"tkn0": t0, "tkn1": t1, "tick_spacing": ts, "sides": []}
        for inb, outb in ((t0, t1), (t1, t0)):
            key = r.ad(outb) + r.ad(inb) + r.w(ts)
            loc = r.call(node, reader, "localUnpacked((address,address,uint256))", key, tag)
            ol = r.call(node, reader, "offerList((address,address,uint256),uint256,uint256)", key + r.w(0) + r.w(depth), tag)
            h = ol.get("result")
            ids, offs, dets = arr(h, 1, 1), arr(h, 2, 4), arr(h, 3, 4)
            side = {"inbound": inb, "outbound": outb, "local": [r.word(loc["result"], i) for i in range(11)] if "result" in loc else loc,
                    "offers": [[i[0], o[2] - (1 << 256) if o[2] >> 255 else o[2], o[3], d[1], d[2]] for i, o, d in zip(ids, offs, dets)],
                    "sim": []}
            for amt in r.amounts(decimals(node, inb, tag) or 18, a.sizes.split(",")):
                s = r.call(node, reader, "simulateMarketOrderByVolume((address,address,uint256),uint256,uint256,bool)",
                            key + r.w(0) + r.w(amt) + r.w(0), tag)
                side["sim"].append({"amount": amt, "volume": arr(s.get("result"), 0, 3) if "result" in s else s})
            row["sides"].append(side)
        rec["markets"].append(row)
    return rec


def safe(x):
    """Целые больше 2^53 — строкой (JSON-читатели теряют точность больших чисел). Ошибок нет."""
    if isinstance(x, bool):
        return x
    if isinstance(x, int):
        return str(x) if abs(x) > (1 << 53) else x
    if isinstance(x, list):
        return [safe(v) for v in x]
    if isinstance(x, dict):
        return {k: safe(v) for k, v in x.items()}
    return x


def main():
    ap = argparse.ArgumentParser(description="Запись книг ончейн (решение 585 ч. 4, R2)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--which", choices=["clober", "lighter", "mangrove"], required=True)
    ap.add_argument("--rps", type=float, default=20.0)
    ap.add_argument("--factory")
    ap.add_argument("--core")
    ap.add_argument("--reader")
    ap.add_argument("--from-block", type=int, default=0)
    ap.add_argument("--log-span", type=int, default=10_000_000, help="окно eth_getLogs (блоков)")
    ap.add_argument("--block", type=int, help="закреплённый блок (по умолчанию — голова)")
    ap.add_argument("--window", type=int, default=64)
    ap.add_argument("--sizes", default="0.001,0.01,0.1,1,10,100,1000,10000,100000,1000000")
    a = ap.parse_args()
    node = r.ReadNode(a.rpc, a.rps)
    d = r.out_dir("books_" + a.which)
    b = a.block or r.head(node)
    rec = {"clober": clober, "lighter": lighter, "mangrove": mangrove}[a.which](node, a, hex(b))
    rec["block"] = b
    r.save(d, "book.json", safe(rec))
    r.finish(node, d, {"block": b, "which": a.which, "args": vars(a)})


if __name__ == "__main__":
    main()
