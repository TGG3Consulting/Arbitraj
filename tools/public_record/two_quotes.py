"""Файл: tools/public_record/two_quotes.py
Что делает: решение 770 — публичные ответы 13 бирж по монете с парами и к USDT, и к USDC: строки справочника пар (две такие монеты и
  пара между USDT и USDC), стакан REST обеих пар одной монеты и первые кадры WebSocket обеих пар в одном соединении.
  Справочник урезан до нужных строк: строка — как ответила биржа, но JSON записан заново (пробелы, хвостовые нули чисел).
  Двоичные кадры MEXC (protobuf) — hex; BingX и HTX (GZIP) — распакованный текст.
  Пишет tests/data/two_quotes_<дата>/<биржа>_{pairs,book_usdt,book_usdc}.json, <биржа>_ws.{jsonl,hex} и README.md.
Кто вызывает: python3 tools/public_record/two_quotes.py [биржа …] — GitHub Actions, временная ветка.
От чего зависит: pub.py, ws.py, cex_public.py (stream, unzip). Только публичные адреса из шапок адаптеров, ключей и подписи нет.
Ошибки: отказ биржи печатается и называется в README, другой адрес вместо неё не берётся; остальные пишутся.
"""

import json
import sys
import time

import pub
from cex_public import stream, unzip

PACE = pub.Pace(3)
COINS = ("CAKE", "LINK", "SOL", "XRP", "ADA", "DOGE", "ETH", "BTC")
OUT = {}
KEEP = 8  # кадров на пару


def get(url, body=None):
    return json.loads(pub.fetch(url, PACE, body, tries=3))


def rows(name, doc, path, of, live=lambda r: True):
    """Урезает список справочника. of(строка) → (монета, валюта), live — пара торгуется. Возвращает: выбранную монету. Ошибки: KeyError — монеты нет."""
    box = doc
    for k in path[:-1]:
        box = box[k]
    all_ = box[path[-1]] if path else doc
    items = list(all_.items()) if isinstance(all_, dict) else [(None, r) for r in all_]
    have = {}
    for k, r in items:
        if not live(r):
            continue
        coin, quote = of(r)
        have.setdefault(coin.upper(), {})[quote.upper()] = (k, r)
    both = [c for c in COINS if {"USDT", "USDC"} <= set(have.get(c, {}))][:2]
    swap = [(a, b) for a, b in (("USDC", "USDT"), ("USDT", "USDC")) if b in have.get(a, {})]
    print(name, "монет с обеими:", sum({"USDT", "USDC"} <= set(x) for x in have.values()), "взяты", both, "обмен", swap, flush=True)
    if not both:
        raise KeyError("нет монеты с парами к USDT и USDC")
    cut = [have[c][q] for c in both for q in ("USDT", "USDC")] + [have[a][b] for a, b in swap]
    small = {k: r for k, r in cut} if isinstance(all_, dict) else [r for _, r in cut]
    if path:
        box[path[-1]] = small
    else:
        doc = small
    OUT[f"{name}_pairs.json"] = doc
    return both[0]


def books(name, url, usdt, usdc):
    for q, s in (("usdt", usdt), ("usdc", usdc)):
        OUT[f"{name}_book_{q}.json"] = pub.fetch(url.format(s=s), PACE, tries=3)


def frames(name, url, asks, marks, seconds=25, ext="jsonl", **more):
    """Первые KEEP кадров каждой пары (по куску текста marks) и ответы на подписку — в порядке прихода."""
    got, left, out, other = stream(url, asks, seconds, **more), {m: KEEP for m in marks}, [], 3
    for m in got:
        hit = [k for k in marks if (k.encode() if isinstance(m, bytes) else k) in m]
        if len(hit) == 1 and left[hit[0]]:
            left[hit[0]] -= 1
            out.append(m)
        elif not hit and other and not isinstance(m, bytes) and "ing" not in m[:12]:
            other -= 1
            out.append(m)
    print(name, "кадров", {m: KEEP - n for m, n in left.items()}, flush=True)
    OUT[f"{name}_ws.{ext}"] = ("\n".join(x.hex() if isinstance(x, bytes) else x for x in out) + "\n").encode()
    if any(n == KEEP for n in left.values()):
        raise ConnectionError(f"кадров одной из пар нет: {left}")


def dump(**k):
    return json.dumps(k)


def mexc():
    a = "https://api.mexc.com/api/v3"
    c = rows("mexc", get(a + "/exchangeInfo"), ["symbols"], lambda r: (r["baseAsset"], r["quoteAsset"]))
    s = [c + "USDT", c + "USDC"]
    books("mexc", a + "/depth?symbol={s}&limit=20", *s)
    asks = [dump(method="SUBSCRIPTION", params=[f"spot@public.limit.depth.v3.api.pb@{x}@20"]) for x in s]
    frames("mexc", "wss://wbs-api.mexc.com/ws", asks, s, ext="hex")


def kucoin():
    a = "https://api.kucoin.com"
    c = rows("kucoin", get(a + "/api/v2/symbols"), ["data"], lambda r: (r["baseCurrency"], r["quoteCurrency"]))
    s = [c + "-USDT", c + "-USDC"]
    books("kucoin", a + "/api/v1/market/orderbook/level2_20?symbol={s}", *s)
    t = get(a + "/api/v1/bullet-public", b"")["data"]  # публичный токен потока — не ключ, в запись не идёт
    sub = dump(id="1", type="subscribe", topic="/spotMarket/level2Depth50:" + ",".join(s), response=True)
    frames("kucoin", f"{t['instanceServers'][0]['endpoint']}?token={t['token']}&connectId=rec", [sub], s)


def bingx():
    a = "https://open-api.bingx.com/openApi/spot/v1"
    c = rows("bingx", get(a + "/common/symbols"), ["data", "symbols"], lambda r: tuple(r["symbol"].rsplit("-", 1)))
    s = [c + "-USDT", c + "-USDC"]
    books("bingx", a + "/market/depth?symbol={s}&limit=20", *s)
    pong = lambda m: "Pong" if m == "Ping" else None
    asks = [dump(id=x, reqType="sub", dataType=f"{x}@depth20") for x in s]
    frames("bingx", "wss://open-api-ws.bingx.com/market", asks, s, decode=unzip, reply=pong)


def gate():
    a = "https://api.gateio.ws/api/v4/spot"
    c = rows("gate", get(a + "/currency_pairs"), [], lambda r: (r["base"], r["quote"]))
    s = [c + "_USDT", c + "_USDC"]
    books("gate", a + "/order_book?currency_pair={s}&limit=20&with_id=true", *s)
    now = int(time.time())
    asks = [dump(time=now, id=i, channel="spot.order_book", event="subscribe", payload=[x, "20", "100ms"]) for i, x in enumerate(s, 1)]
    frames("gate", "wss://api.gateio.ws/ws/v4/", asks, s)


def bybit():
    a = "https://api.bybit.com/v5/market"
    c = rows("bybit", get(a + "/instruments-info?category=spot&limit=1000"), ["result", "list"], lambda r: (r["baseCoin"], r["quoteCoin"]))
    s = [c + "USDT", c + "USDC"]
    books("bybit", a + "/orderbook?category=spot&symbol={s}&limit=50", *s)
    frames("bybit", "wss://stream.bybit.com/v5/public/spot", [dump(op="subscribe", args=[f"orderbook.50.{x}" for x in s])], s)


def binance():
    a = "https://api.binance.com/api/v3"
    c = rows("binance", get(a + "/exchangeInfo?permissions=SPOT"), ["symbols"], lambda r: (r["baseAsset"], r["quoteAsset"]))
    s = [c + "USDT", c + "USDC"]
    books("binance", a + "/depth?symbol={s}&limit=20", *s)
    sub = dump(method="SUBSCRIBE", params=[f"{x.lower()}@depth20@100ms" for x in s], id=1)
    frames("binance", "wss://stream.binance.com:9443/stream", [sub], [x.lower() for x in s])


def bitget():
    a = "https://api.bitget.com/api"
    c = rows("bitget", get(a + "/v2/spot/public/symbols"), ["data"], lambda r: (r["baseCoin"], r["quoteCoin"]))
    first = OUT["bitget_pairs.json"]
    rows("bitget", get(a + "/v3/market/instruments?category=SPOT"), ["data"], lambda r: (r["baseCoin"], r["quoteCoin"]))
    OUT["bitget_instruments.json"], OUT["bitget_pairs.json"] = OUT["bitget_pairs.json"], first
    s = [c + "USDT", c + "USDC"]
    books("bitget", a + "/v2/spot/market/orderbook?symbol={s}&type=step0&limit=20", *s)
    sub = dump(op="subscribe", args=[dict(instType="SPOT", channel="books15", instId=x) for x in s])
    frames("bitget", "wss://ws.bitget.com/v2/ws/public", [sub], s, ping="ping", every=8)


def okx():
    a = "https://www.okx.com/api/v5"
    c = rows("okx", get(a + "/public/instruments?instType=SPOT"), ["data"], lambda r: (r["baseCcy"], r["quoteCcy"]))
    s = [c + "-USDT", c + "-USDC"]
    books("okx", a + "/market/books?instId={s}&sz=20", *s)
    for ch, name in (("books5", "okx"), ("books", "okx_books")):
        sub = dump(op="subscribe", args=[dict(channel=ch, instId=x) for x in s])
        frames(name, "wss://ws.okx.com/ws/v5/public", [sub], s, 12, ping="ping", every=5)


def htx():
    a = "https://api.huobi.pro"
    c = rows("htx", get(a + "/v1/settings/common/market-symbols"), ["data"], lambda r: (r["bc"], r["qc"]), lambda r: r["state"] == "online").lower()
    s = [c + "usdt", c + "usdc"]
    books("htx", a + "/market/depth?symbol={s}&type=step0&depth=20", *s)
    pong = lambda m: json.dumps({"pong": json.loads(m)["ping"]}) if '"ping"' in m else None
    asks = [json.dumps({"sub": f"market.{x}.mbp.refresh.20", "id": x}) for x in s]
    frames("htx", "wss://api.huobi.pro/ws", asks, [f"market.{x}.mbp" for x in s], decode=unzip, reply=pong)


def kraken():
    a = "https://api.kraken.com/0/public"
    fix = {"XBT": "BTC", "XDG": "DOGE"}
    c = rows("kraken", get(a + "/AssetPairs"), ["result"], lambda r: tuple(fix.get(x, x) for x in r["wsname"].split("/")))
    s = [c + "/USDT", c + "/USDC"]
    alt = {v: k for k, v in fix.items()}.get(c, c)
    books("kraken", a + "/Depth?pair={s}&count=10", alt + "USDT", alt + "USDC")
    sub = dump(method="subscribe", params=dict(channel="book", symbol=s, depth=10, snapshot=True), req_id=1)
    frames("kraken", "wss://ws.kraken.com/v2", [sub], s)


def phemex():
    a = "https://api.phemex.com"
    doc = get(a + "/public/products")
    spot = [r for r in doc["data"]["products"] if r.get("type") == "Spot"]
    coins = {x for r in spot for x in (r["baseCurrency"], r["quoteCurrency"])}
    doc = {"code": doc["code"], "msg": doc["msg"], "data": {"currencies": doc["data"]["currencies"], "products": spot}}
    c = rows("phemex", doc, ["data", "products"], lambda r: (r["baseCurrency"], r["quoteCurrency"]))
    used = {x for r in doc["data"]["products"] for x in (r["baseCurrency"], r["quoteCurrency"])} & coins
    doc["data"]["currencies"] = [r for r in doc["data"]["currencies"] if r["currency"] in used]
    s = ["s" + c + "USDT", "s" + c + "USDC"]
    books("phemex", a + "/md/orderbook?symbol={s}", *s)
    asks = [dump(id=i, method="orderbook.subscribe", params=[x]) for i, x in enumerate(s, 1)]
    frames("phemex", "wss://ws.phemex.com", asks, s, 40, ping=dump(id=9, method="server.ping", params=[]), every=5)


def poloniex():
    a = "https://api.poloniex.com"
    c = rows("poloniex", get(a + "/markets"), [], lambda r: (r["baseCurrencyName"], r["quoteCurrencyName"]))
    s = [c + "_USDT", c + "_USDC"]
    books("poloniex", a + "/markets/{s}/orderBook?limit=20", *s)
    sub = dump(event="subscribe", channel=["book"], symbols=s, depth=20)
    frames("poloniex", "wss://ws.poloniex.com/ws/public", [sub], s, ping=dump(event="ping"), every=5)


def xt():
    a = "https://sapi.xt.com/v4/public"
    c = rows("xt", get(a + "/symbol"), ["result", "symbols"], lambda r: (r["baseCurrency"], r["quoteCurrency"])).lower()
    s = [c + "_usdt", c + "_usdc"]
    books("xt", a + "/depth?symbol={s}&limit=20", *s)
    sub = dump(method="subscribe", params=[f"depth@{x},20" for x in s], id="1")
    frames("xt", "wss://stream.xt.com/public", [sub], s, ping="ping", every=5, deflate=True)


ALL = {f.__name__: f for f in (mexc, kucoin, bingx, gate, bybit, binance, bitget, okx, htx, kraken, phemex, poloniex, xt)}


def main():
    facts, start = [], time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime())
    for name in sys.argv[1:] or ALL:
        at = time.strftime("%H:%M:%S", time.gmtime())
        try:
            ALL[name]()
            facts.append(f"{name}: {at} UTC.")
        except (pub.Refused, OSError, ConnectionError, ValueError, KeyError, TypeError) as e:
            facts.append(f"{name}: {at} UTC — ОТКАЗ: {type(e).__name__}: {str(e)[:160]}; файлов этой биржи нет или они неполные.")
        print(facts[-1], flush=True)
    d = pub.save(f"two_quotes_{pub.today()}", OUT, "Пары одной монеты к USDT и к USDC, 13 бирж (решение 770)",
                 [f"Начато {start}, GitHub Actions; адреса и подписки — tools/public_record/two_quotes.py. Ключей нет.",
                  "Справочник урезан до двух монет и пары USDC/USDT; JSON справочника записан заново, прочее — как ответила биржа."] + facts)
    print(d)


if __name__ == "__main__":
    main()
