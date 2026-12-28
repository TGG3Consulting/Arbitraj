"""Файл: tools/public_record/deep_books.py
Что делает: решение 751 — обычный и самый полный ответ публичного стакана REST девяти бирж подряд, по каждой монете списка:
  сколько строк приходит на самом деле, в каком порядке и правда ли «строк меньше, чем просили, — стакан весь».
  Адреса и пределы — из шапок адаптеров src/venues/<биржа>/ (официальная документация), у Gate — журнал изменений API v4.
  Пишет tests/data/deep_books_<дата>/<биржа>_<монета>_<строк>.json.gz и README.md с числом строк каждого ответа.
Кто вызывает: python3 tools/public_record/deep_books.py [биржа …] (.github/workflows/record-deep-books.yml).
От чего зависит: pub.py. Только GET стакана: ключей, ордеров и других запросов нет.
Ошибки: отказ биржи или монеты печатается и называется в README, остальные пишутся.
"""

import json
import sys
import time

import pub

PACE = pub.Pace(4)
COINS = ("CAKE", "WKC", "XTER", "DEOD", "PORTO", "ATA")
# Биржа: (адрес с {s} — пара и {n} — сколько строк; как пара пишется; сколько просить — от обычного к самому полному;
# где в ответе стакан).
VENUES = {
    "mexc": ("https://api.mexc.com/api/v3/depth?symbol={s}&limit={n}", "{c}USDT", (20, 5000), ()),
    "binance": ("https://api.binance.com/api/v3/depth?symbol={s}&limit={n}", "{c}USDT", (20, 1000, 5000), ()),
    "bingx": ("https://open-api.bingx.com/openApi/spot/v1/market/depth?symbol={s}&limit={n}", "{c}-USDT", (100, 1000), ("data",)),
    "xt": ("https://sapi.xt.com/v4/public/depth?symbol={s}&limit={n}", "{l}_usdt", (50, 500), ("result",)),
    "bitget": ("https://api.bitget.com/api/v2/spot/market/orderbook?symbol={s}&type=step0&limit={n}", "{c}USDT", (15, 150), ("data",)),
    "htx": ("https://api.huobi.pro/market/depth?symbol={s}&type=step0{n}", "{l}usdt", ("&depth=20", ""), ("tick",)),
    "poloniex": ("https://api.poloniex.com/markets/{s}/orderBook?limit={n}", "{c}_USDT", (20, 150), ()),
    "kucoin": ("https://api.kucoin.com/api/v1/market/orderbook/level2_{n}?symbol={s}", "{c}-USDT", (20, 100), ("data",)),
    "gate": ("https://api.gateio.ws/api/v4/spot/order_book?currency_pair={s}&limit={n}", "{c}_USDT", (50, 100), ()),
}


def rows(venue, book, side):
    """Число строк стороны и порядок. У Poloniex список плоский: цена, количество подряд. Ошибки: KeyError, TypeError."""
    got = book[side] or []
    prices = [float(x) for x in got[::2]] if venue == "poloniex" else [float(x[0]) for x in got]
    order = "—" if len(prices) < 2 else ("↓" if prices == sorted(prices, reverse=True) else "↑" if prices == sorted(prices) else "вразброс")
    return f"{len(prices)}{order}"


def main():
    docs, facts, start = {}, [], time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime())
    for venue in sys.argv[1:] or VENUES:
        url, pair, asks, path = VENUES[venue]
        for coin in COINS:
            got = []
            try:
                for n in asks:
                    raw = pub.fetch(url.format(s=pair.format(c=coin, l=coin.lower()), n=n), PACE, tries=2, timeout=20)
                    book = json.loads(raw)
                    for k in path:
                        book = book[k]
                    name = f"{venue}_{coin}_{n or 'full'}.json".replace("&depth=", "")
                    got.append((name, raw, f"{n or 'без depth'}: покупателей {rows(venue, book, 'bids')}, продавцов {rows(venue, book, 'asks')}"))
            except (pub.Refused, OSError, ValueError, KeyError, TypeError) as e:
                facts.append(f"{venue} {coin}: ОТКАЗ {type(e).__name__}: {str(e)[:140]}")
            else:
                docs.update({name: raw for name, raw, _ in got})
                facts.append(f"{venue} {coin}: " + "; ".join(t for _, _, t in got))
            print(facts[-1], flush=True)
    d = pub.save(f"deep_books_{pub.today()}", docs, "Обычный и самый полный стакан REST девяти бирж (решение 751)",
                 [f"Начато {start}; адреса — tools/public_record/deep_books.py. «Просили: пришло строк»; ↓ / ↑ — порядок цен."] + facts,
                 gz=tuple(docs))
    print(d)


if __name__ == "__main__":
    main()
