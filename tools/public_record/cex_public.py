"""Файл: tools/public_record/cex_public.py
Что делает: П3, П4, П5 — публичные ответы бирж без ключей: справочники пар и сетей, стаканы REST, кадры WebSocket, коридоры цен.
  Имена файлов — как в tests/README.md (их ждут tests/*_real_data.rs и тесты окон); всё пишется как ответила биржа, сжато (.gz).
  Двоичные кадры: MEXC (protobuf) — строками hex; BingX и HTX (GZIP) — распакованный текст, BingX — строки {"m": текст}.
  Снимки MEXC и XT берутся по REST ПОСЛЕ первых кадров изменений — иначе их не соединить.
  Пишет tests/data/cex_public_<дата>/…gz и README.md. Binance, Bybit, CoinEx отсюда закрыты — не записываются.
  CAKE/USDT на 24.12.2026 нет у OKX и у Kraken (там CAKE/USD, CAKE/EUR) — у них взята SOL.
Кто вызывает: python3 tools/public_record/cex_public.py [биржа …]. От чего зависит: pub.py, ws.py.
Ошибки: отказ одной биржи печатается и называется в README, остальные пишутся; кадров нет — тоже отказ.
"""

import gzip
import json
import sys
import time

import pub
from ws import Socket

PACE = pub.Pace(3)
OUT = {}


def rest(name, url, body=None):
    """Ответ REST как есть → файл name. Возвращает разобранный JSON."""
    raw = pub.fetch(url, PACE, body, tries=3)
    OUT[name] = raw
    return json.loads(raw)


def stream(url, asks, seconds, ping=None, every=15, decode=lambda m: m, reply=None, during=None, deflate=False):
    """Кадры потока за seconds секунд. asks — тексты подписок; ping — текст раз в every с; reply(кадр) → текст ответа или None;
    during — действие после пятого кадра (снимок REST). Возвращает: список кадров. Ошибки: ConnectionError, пусто."""
    s, got, stop, beat = Socket(url, deflate=deflate), [], time.time() + seconds, time.time() + every
    for a in asks:
        s.send(a)
    while time.time() < stop:
        if ping and time.time() > beat:
            s.send(ping)
            beat = time.time() + every
        if not s.ready(min(stop, beat) - time.time()):
            continue
        m = decode(s.recv())
        got.append(m)
        answer = reply(m) if reply else None
        if answer:
            s.send(answer)
        if during and len(got) >= 5:
            during()
            during = None
    s.close()
    if len(got) <= len(asks):
        raise ConnectionError(f"{url}: кадров {len(got)}")
    return got


def text(name, frames):
    OUT[name] = ("\n".join(f.hex() if isinstance(f, bytes) else f for f in frames) + "\n").encode()
    print(name, len(frames), "кадров", len(OUT[name]), "байт", flush=True)


def unzip(m):
    return gzip.decompress(m).decode() if isinstance(m, bytes) else m


def bitget():
    a = "https://api.bitget.com/api/v2/spot"
    rest("bitget_symbols.json", a + "/public/symbols")
    rest("bitget_coins.json", a + "/public/coins")
    rest("bitget_coins_CAKE.json", a + "/public/coins?coin=CAKE")
    rest("bitget_orderbook_CAKEUSDT.json", a + "/market/orderbook?symbol=CAKEUSDT&type=step0&limit=150")
    sub = json.dumps({"op": "subscribe", "args": [{"instType": "SPOT", "channel": "books15", "instId": "CAKEUSDT"}]})
    text("bitget_ws_books15.jsonl", stream("wss://ws.bitget.com/v2/ws/public", [sub], 25, "ping", 8))


def htx():
    a = "https://api.huobi.pro"
    rest("htx_market_symbols.json", a + "/v1/settings/common/market-symbols")
    rest("htx_currencies_cake.json", a + "/v2/reference/currencies?currency=cake")
    rest("htx_chains_cake.json", a + "/v1/settings/common/chains?currency=cake")
    rest("htx_trade_cakeusdt.json", a + "/market/trade?symbol=cakeusdt")
    pong = lambda m: json.dumps({"pong": json.loads(m)["ping"]}) if '"ping"' in m else None
    sub = json.dumps({"sub": "market.cakeusdt.mbp.refresh.20", "id": "rec"})
    text("htx_ws_mbp.jsonl", stream(a.replace("https", "wss") + "/ws", [sub], 15, decode=unzip, reply=pong))


def kraken():
    a = "https://api.kraken.com/0/public"
    rest("kraken_asset_pairs.json", a + "/AssetPairs")
    rest("kraken_assets.json", a + "/Assets")
    sub = json.dumps({"method": "subscribe", "params": {"channel": "book", "symbol": ["SOL/USDT"], "depth": 10, "snapshot": True}, "req_id": 1})
    text("kraken_book.jsonl", stream("wss://ws.kraken.com/v2", [sub], 15))


def kucoin():
    a = "https://api.kucoin.com"
    t = json.loads(pub.fetch(a + "/api/v1/bullet-public", PACE, b""))["data"]  # публичный токен потока — не ключ, в запись не идёт
    sub = json.dumps({"id": "1", "type": "subscribe", "topic": "/market/match:BTC-USDT", "response": True})
    got = stream(f"{t['instanceServers'][0]['endpoint']}?token={t['token']}&connectId=rec", [sub], 12)
    text("kucoin_match.jsonl", [m for m in got if '"message"' in m][:60])
    rest("kucoin_symbol_CAKE.json", a + "/api/v2/symbols/CAKE-USDT")
    rest("kucoin_symbols.json", a + "/api/v2/symbols")


def okx():
    a, w = "https://www.okx.com/api/v5", "wss://ws.okx.com/ws/v5/public"
    rest("okx_instruments_spot.json", a + "/public/instruments?instType=SPOT")
    rest("okx_price_limit_SOL.json", a + "/public/price-limit?instId=SOL-USDT")
    for ch, name in (("books5", "okx_books5.jsonl"), ("books", "okx_books.jsonl")):
        text(name, stream(w, [json.dumps({"op": "subscribe", "args": [{"channel": ch, "instId": "SOL-USDT"}]})], 12, "ping", 5))


def phemex():
    rest("phemex_products.json", "https://api.phemex.com/public/products")
    sub = json.dumps({"id": 1, "method": "orderbook.subscribe", "params": ["sCAKEUSDT"]})
    text("phemex_ws_orderbook_sCAKEUSDT.jsonl", stream("wss://ws.phemex.com", [sub], 60, json.dumps({"id": 9, "method": "server.ping", "params": []}), 5))


def poloniex():
    a, w = "https://api.poloniex.com", "wss://ws.poloniex.com/ws/public"
    rest("poloniex_markets.json", a + "/markets")
    rest("poloniex_currencies_v2.json", a + "/v2/currencies")
    rest("poloniex_currencies_v2_CAKE.json", a + "/v2/currencies/CAKE")
    sub = lambda c, s: json.dumps({"event": "subscribe", "channel": [c], "symbols": [s], **({"depth": 20} if c == "book" else {})})
    ping = json.dumps({"event": "ping"})
    text("poloniex_ws_book.jsonl", stream(w, [sub("book", "BTC_USDT")], 15, ping, 5))
    text("poloniex_ws_book_lv2.jsonl", stream(w, [sub("book", "BTC_USDT"), sub("book_lv2", "BTC_USDT")], 15, ping, 5))


def xt():
    a, w = "https://sapi.xt.com/v4/public", "wss://stream.xt.com/public"
    rest("xt_symbol_cake_usdt.json", a + "/symbol?symbol=cake_usdt")
    rest("xt_support_currency.json", a + "/wallet/support/currency")
    rest("xt_currencies.json", a + "/currencies")
    snap = lambda: rest("xt_depth_btc_usdt.json", a + "/depth?symbol=btc_usdt&limit=500")
    sub = lambda c: json.dumps({"method": "subscribe", "params": [c], "id": "1"})
    text("xt_ws_depth_update.jsonl", stream(w, [sub("depth_update@btc_usdt")], 8, "ping", during=snap, deflate=True))
    text("xt_ws_depth.jsonl", stream(w, [sub("depth@cake_usdt,20")], 15, "ping", 5, deflate=True))


def mexc():
    a, w = "https://api.mexc.com/api/v3", "wss://wbs-api.mexc.com/ws"
    rest("mexc_ticker_price_all.json", a + "/ticker/price")
    snap = lambda: rest("mexc_depth_snapshot.json", a + "/depth?symbol=BTCUSDT&limit=1000")
    sub = lambda c: json.dumps({"method": "SUBSCRIPTION", "params": [c]})
    only = lambda got: [m for m in got if isinstance(m, bytes)]
    text("mexc_depth_diff.hex", only(stream(w, [sub("spot@public.aggre.depth.v3.api.pb@10ms@BTCUSDT")], 4, during=snap)))
    text("mexc_deals.hex", only(stream(w, [sub("spot@public.aggre.deals.v3.api.pb@10ms@BTCUSDT")], 8))[:60])
    text("mexc_depth.hex", only(stream(w, [sub("spot@public.limit.depth.v3.api.pb@CAKEUSDT@20")], 20))[:60])


def bingx():
    w = "wss://open-api-ws.bingx.com/market"
    pong = lambda m: "Pong" if m == "Ping" else json.dumps({"pong": json.loads(m)["ping"], "time": json.loads(m).get("time")}) if '"ping"' in m else None
    for c, name in (("trade", "bingx_trades.jsonl"), ("incrDepth", "bingx_incr.jsonl")):
        got = stream(w, [json.dumps({"id": "rec", "reqType": "sub", "dataType": f"BTC-USDT@{c}"})], 10, decode=unzip, reply=pong)
        text(name, [json.dumps({"m": m}, ensure_ascii=False) for m in got if f"@{c}" in m and '"data"' in m][:120])


def gate():
    a = "https://api.gateio.ws/api/v4/spot"
    rest("gate_currency_pair_CAKE.json", a + "/currency_pairs/CAKE_USDT")
    rest("gate_currency_pairs.json", a + "/currency_pairs")


ALL = {f.__name__: f for f in (bitget, htx, kraken, kucoin, okx, phemex, poloniex, xt, mexc, bingx, gate)}


def main():
    facts, start = [], time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime())
    for name in sys.argv[1:] or ALL:
        at = time.strftime("%H:%M:%S", time.gmtime())
        try:
            ALL[name]()
            facts.append(f"{name}: {at} UTC.")
        except (pub.Refused, OSError, ConnectionError, ValueError, KeyError) as e:
            facts.append(f"{name}: {at} UTC — ОТКАЗ: {type(e).__name__}: {str(e)[:160]}; файлы этой биржи неполные.")
        print(facts[-1], flush=True)
    d = pub.save(f"cex_public_{pub.today()}", OUT, "Публичные ответы бирж (П3, П4, П5)",
                 [f"Начато {start}; адреса и подписки — tools/public_record/cex_public.py. Ключей нет."] + facts, gz=tuple(OUT))
    print(d)


if __name__ == "__main__":
    main()
