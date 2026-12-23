"""Файл: tools/arbitrum_record/verify46_facts.py
Что делает: факты одной строки справочника (решение 585, проверка 46 строк): state — код, число пар, связи на
  закреплённом блоке; swaps — обмены пулов в диапазоне и роутеры-отправители.
Кто вызывает: verify46.py. От чего зависит: verify46_rpc.py, verify46_create2.py. Ошибки: RuntimeError узла — наружу.
"""

import verify46_create2 as create2
from verify46_rpc import addr, num, sel, topic, word

# Событие обмена вида (исходники — docs/sources, venues/bsc_dex/pools/abi*.rs). Узел отдаёт ~28 суток одним запросом,
# только если адрес и подпись события — по одному, поэтому запрос — на каждый пул.
V2_SWAP = "Swap(address,uint256,uint256,uint256,uint256,address)"
V3_SWAP = "Swap(address,address,int256,int256,uint160,uint128,int24)"
SWAP = {"v3_fork_pancake": "Swap(address,address,int256,int256,uint160,uint128,int24,uint128,uint128)",
        "lb_v21": "Swap(address,address,uint24,bytes32,bytes32,uint24,bytes32,bytes32)",
        "saddle_stableswap": "TokenSwap(address,uint256,uint256,uint128,uint128)",
        **dict.fromkeys(("solidly_v3", "v3_fork", "v3_fork_ramses", "thena_fusion"), V3_SWAP)}
COUNT = {"lb_v21": ("getNumberOfLBPairs()", "getLBPairAtIndex(uint256)")}
V2 = ("allPairsLength()", "allPairs(uint256)")
# Виды без перечисления: событие создания пула, адрес — последнее слово данных.
CREATED = {"thena_fusion": "Pool(address,address,address)", **dict.fromkeys(
    ("solidly_v3", "v3_fork", "v3_fork_ramses", "v3_fork_pancake"), "PoolCreated(address,address,uint24,int24,address)")}
STEP = 9_900_000  # предел диапазона публичного узла — 10 000 000 блоков
MAX_POOLS = 400


def pool_list(node, factory, kind):
    """(число пар по фабрике или None, адреса пар — последние MAX_POOLS). Ошибок нет (нет функции — None)."""
    length, at = COUNT.get(kind, V2)
    n = num(node.many([(factory, sel(length))])[0])
    if n is None or n > 1_000_000:
        return None, []
    ids = range(max(0, n - MAX_POOLS), n)
    return n, [p for p in map(addr, node.many([(factory, sel(at) + word(i)) for i in ids])) if p]


def created(node, factory, kind):
    """Пулы из событий создания за всю историю сети. Ошибки: RuntimeError узла."""
    out = []
    for frm in range(0, node.block, STEP):
        for x in node.logs(frm, min(frm + STEP - 1, node.block), factory, [topic(CREATED[kind])]):
            out.append("0x" + x["data"][-40:])
    return out


def back(node, factory, pools, tokens, kind):
    """Пары, которые фабрика сама отдаёт по монетам: {пул: функция, вернувшая его адрес}. Ошибок нет."""
    calls, keys = [], []
    for p in pools:
        a, b = tokens[p]
        if not a or not b:
            continue
        ab = word(a) + word(b)
        variants = [("getPair(address,address)", ab), ("getPair(address,address,bool)", ab + word(0)),
                    ("getPair(address,address,bool)", ab + word(1)), ("poolByPair(address,address)", ab)]
        key = tokens[p, "key"]
        if key is not None:
            variants += [("getPool(address,address,uint24)", ab + word(key)), ("getPool(address,address,int24)", ab + word(key)),
                         ("getPair(address,address,uint16)", ab + word(key))]
            variants += [("getLBPairInformation(address,address,uint256)", ab + word(key))] if kind == "lb_v21" else []
        for sig, args in variants:
            calls.append((factory, sel(sig) + args))
            keys.append((p, sig))
    out = {}
    for (p, sig), res in zip(keys, node.many(calls)):
        if p in (addr(res), addr(res, 1)):
            out[p] = sig
    return out


def state(node, row, indexed, made, known):
    """Факты состояния строки. Принимает: узел с закреплённым блоком, строку, пулы индексатора, пулы из событий
    создания (виды CREATED; остальным — None), известные хеши кода создания пар. Возвращает: dict."""
    s, kind = row["settings"], row["settings"]["dex.kind"]
    factory = s.get("dex.factory")
    f = {"kind": kind, "contracts": {}}
    if not factory:
        pools = [p.lower() for p in s["dex.stable_pools"]]
        f.update(pairs=len(pools), all_pools=pools)
        f["contracts"] = {p: node.code(p) for p in pools}
        return f
    factory = factory.lower()
    f["contracts"][factory] = node.code(factory)
    total, pools = pool_list(node, factory, kind)
    f["pairs"], f["enumerated"] = total, len(pools)
    if kind in CREATED:
        f["pairs"], pools = len(made), made[-MAX_POOLS:]
        f["enumerated"] = len(pools)
    pools += [p.lower() for p in indexed if p.lower() not in pools]
    views = ("factory()", "token0()", "token1()", "fee()", "tickSpacing()", "getFactory()", "getTokenX()", "getTokenY()", "getBinStep()")
    res = node.many([(p, sel(v)) for p in pools for v in views])
    own, tokens = [], {}
    for i, p in enumerate(pools):
        r = res[i * len(views):(i + 1) * len(views)]
        if factory in (addr(r[0]), addr(r[5])):
            own.append(p)
        tokens[p] = (addr(r[1]) or addr(r[6]), addr(r[2]) or addr(r[7]))
        spacing = kind == "solidly_v3"
        tokens[p, "key"] = num(r[8]) if kind == "lb_v21" else num(r[4]) if spacing else num(r[3])
    f["factory_in_pool"] = {"checked": len(pools), "equal": len(own)}
    found = back(node, factory, pools, tokens, kind)
    f["pool_from_factory"] = {"checked": len(pools), "equal": len(found), "by": sorted(set(found.values()))}
    f["all_pools"] = pools
    if kind not in CREATED and kind not in COUNT:
        listed = pools[:f["enumerated"]]
        f["create2"] = create2.prove(node, factory, listed, tokens, known)
    for p in (own[:1] + own[-1:]) if len(own) > 1 else own:
        f["contracts"][p] = node.code(p)
    return f


def router(node, f, factory, address):
    """Роутер со страницы протокола: код, его factory(); у Diamond (роутер = фабрика) — обработчики и их код."""
    address = address.lower()
    got = node.many([(address, sel(v)) for v in ("factory()", "getFactory()", "WETH()")])
    f["official_router"] = {"address": address, **node.code(address), "factory": addr(got[0]) or addr(got[1]), "weth": addr(got[2])}
    if address == factory:
        f["facets"] = {}
        for sig in ("getPair(address,address)", "getAmountsOut(uint256,address[])"):
            facet = addr(node.many([(address, sel("facetAddress(bytes4)") + sel(sig)[2:].ljust(64, "0"))])[0])
            f["facets"][sig] = {"address": facet, **node.code(facet)}


def swaps(node, f, start, factory):
    """Обмены пулов строки от блока start и роутеры. Дополняет f полями swaps и routers."""
    pools, logs = f["all_pools"], []
    event = topic(SWAP.get(f["kind"], V2_SWAP))
    for p in pools:
        logs += node.logs(start, node.block, p, [event])
    logs.sort(key=lambda x: (int(x["blockNumber"], 16), int(x["logIndex"], 16)))
    by_pool, senders = {}, {}
    for x in logs:
        by_pool[x["address"].lower()] = by_pool.get(x["address"].lower(), 0) + 1
        who = "0x" + x["topics"][1][26:] if len(x["topics"]) > 1 else None
        senders[who] = senders.get(who, 0) + 1
    f["swaps"] = {"count": len(logs), "pools": len(by_pool), "last": None}
    if logs:
        last = logs[-1]
        f["swaps"]["last"] = {k: last[k] for k in ("address", "topics", "data", "blockNumber", "transactionHash")}
        f["swaps"]["top_pools"] = sorted(by_pool.items(), key=lambda x: -x[1])[:5]
        f["swaps"]["senders"] = len(senders)
    top = [a for a, _ in sorted(senders.items(), key=lambda x: -x[1]) if a][:40]
    f["routers"] = {}
    if factory and top:
        names = ("factory()", "getFactory()", "WETH()", "WETH9()")
        res = node.many([(a, sel(v)) for a in top for v in names])
        for i, a in enumerate(top):
            r = res[4 * i:4 * i + 4]
            if factory.lower() in (addr(r[0]), addr(r[1])):
                f["routers"][a] = {"swaps": senders[a], "weth": addr(r[2]) or addr(r[3])}
