"""Файл: tools/arbitrum_record/books_makers.py
Что делает: решение 585 ч. 4, запись R2 — сцены протоколов для books_scene.py: рынок, заявки условного мейкера обычными
  функциями протокола (код протокола не меняется), чтения книги (те же вызовы, что у загрузчика бота), квотер и суммы
  входа обеих сторон: меньше шага, часть лучшего уровня, ровно лучший уровень («уровень снят»), два уровня, втрое
  больше всей книги («остатка не хватает»).
  • clober_v11 — USDC/USDT фабрики v1.1.0; clober_v10 — WETH/USDC.e фабрики v1.0.0 (в книге есть живая заявка);
  • mangrove — WETH/USDC, tickSpacing 1; lighter — книга 0 WETH/USDC.e (в книге есть живые заявки).
Кто вызывает: tools/arbitrum_record/books_scene.py. От чего зависит: newfam_rec.py. Числа заявок — данные теста.
Ошибки: ответ узла с ошибкой — RuntimeError.
"""

import newfam_rec as r

WETH, USDC, USDT, USDCE = ("0x82af49447d8a07e3bd95bd0d56f35241523fbab1", "0xaf88d065e77c8cc2239327c5edb3a432268e5831",
                           "0xfd086bc7cd5c481dcc9c85ebe478a1c0b69fcbb9", "0xff970a61a04b1ca14834a43f5de4533ebddb5cc8")
E18 = 10 ** 18
MAX = (1 << 256) - 1


def data(sig, *words):
    """Данные вызова: селектор и слова ABI (адрес строкой, целое, bool). Ошибок нет."""
    return "0x" + r.sel(sig) + "".join(r.ad(w) if isinstance(w, str) else r.w(int(w)) for w in words)


def get(node, tag, to, sig, *words, i=0):
    """Слово i ответа eth_call. Ошибки: RuntimeError."""
    return r.word(node.ok("eth_call", [{"to": to, "input": data(sig, *words)}, tag]), i)


def approve(token, spender):
    """Разрешение мейкера протоколу."""
    return {"to": token, "input": data("approve(address,uint256)", spender, MAX)}


def nearest(node, tag, market, price):
    """Первый индекс с ценой не ниже price: цены indexToPrice растут (у v1.0.0 внешней priceToIndex нет). Индекс вне
    книги цен контракт откатывает — он считается выше. Ошибок нет."""
    lo, hi = 0, 0xFFFF
    while lo < hi:
        m = (lo + hi) // 2
        x = r.call(node, market, "indexToPrice(uint16)", r.w(m), tag).get("result")
        if x and r.word(x, 0) < price:
            lo = m + 1
        else:
            hi = m
    return lo


def clober(node, tag, name, factory, router, market, quote, base, price, asks, bids):
    """Сцена Clober: asks — [(сдвиг индекса, база)], bids — [(сдвиг, raw)] от индекса цены price (1e18)."""
    dec = {t: get(node, tag, t, "decimals()") for t in (quote, base)}
    comp = {t: 10 ** (18 - dec[t]) for t in dec}
    unit = get(node, tag, market, "quoteUnit()")
    mid = nearest(node, tag, market, price)
    if not get(node, tag, market, "isEmpty(bool)", True):
        mid = max(mid, get(node, tag, market, "bestPriceIndex(bool)", True) + 10)
    px = lambda i: get(node, tag, market, "indexToPrice(uint16)", i)  # noqa: E731
    order = "((address,uint64,uint32,address,uint16,uint64,bool,bool,uint256))"
    maker = [approve(quote, router), approve(base, router)]
    from modules_sim import W  # адрес-владелец заявок: любой, NFT заявки ему
    for d, amount in asks:
        maker.append({"to": router, "input": data("limitAsk" + order, market, MAX >> 192, 0, W, mid + d, 0, True, False, amount)})
    for d, raw in bids:
        maker.append({"to": router, "input": data("limitBid" + order, market, MAX >> 192, 0, W, mid + d, raw, True, False, 0)})
    lev = [(0, mid + d) for d, _ in asks] + [(1, mid + d) for d, _ in bids]
    if not get(node, tag, market, "isEmpty(bool)", True):
        lev.append((1, get(node, tag, market, "bestPriceIndex(bool)", True)))
    full = "getExpectedAmount(uint16,uint64,uint256,uint8)"
    reads = [(market, data(full, 0xFFFF, (1 << 64) - 1, 0, 3)), (market, data(full, 0, (1 << 63) - 1, 0, 0))]
    reads += [(market, data("bestPriceIndex(bool)", b)) for b in (0, 1)]
    for b, i in lev:
        reads += [(market, data("getDepth(bool,uint16)", b, i)), (market, data("indexToPrice(uint16)", i))]
    ask_in = [amount * px(mid + d) * comp[base] // (E18 * comp[quote]) for d, amount in asks]
    bid_in = [-(-raw * unit * E18 * comp[quote] // (comp[base] * px(mid + d))) for d, raw in bids]

    def quoter(tin, _tout, amount):
        if tin == quote:
            return market, data(full, 0xFFFF, min(amount // unit, (1 << 64) - 1), 0, 3)
        return market, data(full, 0, 0, amount, 2)
    return {"name": name, "which": "clober", "module": "CloberV1Module", "ctor": r.ad(factory), "pool_id": "0x" + r.ad(market),
            "a": quote, "b": base, "market": market, "factory": factory, "maker": maker, "reads": reads, "quoter": quoter,
            "levels": lev, "quote_unit": str(unit), "taker_fee": get(node, tag, market, "takerFee()"),
            "decimals": {t: dec[t] for t in dec}, "quote": quote, "base": base,
            "sizes": [(quote, base, sums(ask_in)), (base, quote, sums(bid_in))]}


def sums(levels):
    """Суммы входа стороны (см. шапку) по входу уровней от лучшего."""
    return [1, levels[0] // 3, levels[0], levels[0] + levels[1] // 2, sum(levels) * 3]


def clober_v11(node, tag):
    """USDC/USDT фабрики v1.1.0 (README clober-dex/core): заявки около 1.0."""
    return clober(node, tag, "clober_v11", "0x24aC0938C010Fb520F1068e96d78E0458855111D", "0xB4be941716d4d27147D5A4d82801897877CA5906",
                  "0xfaf91758726ec306f8077ded9aaaddc3a4832d98", USDC, USDT, E18, [(1, 100_123_457), (3, 250_000_001), (10, 70_000_003)],
                  [(-1, 90_000_011), (-4, 333_333_333), (-9, 40_000_007)])


def clober_v10(node, tag):
    """WETH/USDC.e фабрики v1.0.0 (README, Deprecated): заявки около 3000."""
    return clober(node, tag, "clober_v10", "0x93A43391978BFC0bc708d5f55b0Abe7A9ede1B91", "0x6d928455050b3b71490fe3B73DD84daD094299c4",
                  "0xc3c5316ae6f1e522e65074b70608c1df01f93ae0", USDCE, WETH, 3000 * E18,
                  [(2, 123456789012345678), (5, 2 * E18 + 7), (11, 5 * 10 ** 17 + 1)], [(-2, 250_000_019), (-3, 1_000_000_007), (-8, 77_777_777)])


def mangrove(node, tag):
    """WETH/USDC: офферы мейкера-кошелька (без кода: makerExecute — пустой вызов), gasreq 30000."""
    core, reader = "0x109d9CDFA4aC534354873EF634EF63C235F93f61", "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875"
    key = lambda out, inp: (out, inp, 1)  # noqa: E731
    k = "((address,address,uint256)"
    # Тик — вход за выход в сырых единицах: 3000 USDC за WETH и обратно.
    sell, buy = [(-196257, 10 ** 17 + 3), (-196250, 5 * 10 ** 17), (-196200, 2 * E18 + 1)], [(196300, 200_000_003), (196310, 900_000_001), (196400, 50_000_000)]
    maker = [approve(WETH, core), approve(USDC, core)]
    for (out, inp), offers in (((WETH, USDC), sell), ((USDC, WETH), buy)):
        for tick, gives in offers:
            maker.append({"to": core, "value": hex(10 ** 17), "input": data(
                "newOfferByTick" + k + ",int256,uint256,uint256,uint256)", *key(out, inp), tick, gives, 30000, 0)})
    sides = [key(USDC, WETH), key(WETH, USDC)] if WETH < USDC else [key(WETH, USDC), key(USDC, WETH)]
    reads = [(reader, data("globalUnpacked()"))] + [(reader, data("localUnpacked" + k + ")", *s)) for s in sides]
    depth = get(node, tag, reader, "globalUnpacked()", i=6)
    reads += [(reader, data("offerList" + k + ",uint256,uint256)", *s, 0, depth)) for s in sides]

    def quoter(tin, tout, amount):
        return reader, data("simulateMarketOrderByVolume" + k + ",uint256,uint256,bool)", *key(tout, tin), 0, amount, False)
    cost = lambda offers: [int(g * 1.0001 ** t) + 1 for t, g in offers]  # noqa: E731
    return {"name": "mangrove", "which": "mangrove", "module": "MangroveModule", "ctor": r.ad(core), "pool_id": "0x" + r.w(1),
            "a": WETH, "b": USDC, "market": core, "reader": reader, "maker": maker, "reads": reads, "quoter": quoter, "max_offers": depth,
            "sizes": [(USDC, WETH, sums(cost(sell))), (WETH, USDC, sums(cost(buy)))]}


def lighter(node, tag):
    """Книга 0 WETH/USDC.e: к живым заявкам мейкер добавляет три продажи и две покупки около 3000."""
    router, book = "0x033c00fd922af40b6683fe5371380831a5b81d57", "0xb8df652ccb5cb39ac1cd98a899639f8463b103a8"
    size, mult = get(node, tag, book, "sizeTick()"), get(node, tag, book, "priceMultiplier()")
    lots = E18 // size
    asks = [(1000, 3000 * 10 ** 6 // lots), (12345, 3010 * 10 ** 6 // lots), (400, 3050 * 10 ** 6 // lots)]
    bids = [(700, 2990 * 10 ** 6 // lots), (5001, 2980 * 10 ** 6 // lots)]
    maker = [approve(WETH, router), approve(USDCE, router)]
    maker += [{"to": router, "input": data("createLimitOrder(uint8,uint64,uint64,bool,uint32)", 0, n, p, ask, 0)}
              for ask, side in ((True, asks), (False, bids)) for n, p in side]
    buy, sell = [n * p * mult for n, p in asks], [n * size for n, _ in bids]
    step_buy, step_sell = asks[0][1] * mult - 1, size - 1
    return {"name": "lighter", "which": "lighter", "module": "LighterV1Module", "pool_id": "0x" + r.ad(book),
            "ctor": r.ad("0x35642792abc96fa1e9ffe5f2f62a539bb80a8af4") + r.ad(router), "a": WETH, "b": USDCE, "market": book,
            "maker": maker, "reads": [(router, data("getLimitOrders(uint8)", 0))], "size_tick": str(size), "price_mult": str(mult),
            "base": WETH, "sizes": [(USDCE, WETH, [step_buy] + sums(buy)[1:]), (WETH, USDCE, [step_sell] + sums(sell)[1:])]}


SCENES = [clober_v11, clober_v10, mangrove, lighter]
