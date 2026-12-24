"""Файл: tools/public_record/bsc_families.py
Что делает: П2 — ответы контрактов BSC для сверки своей математики на ОДНОМ закреплённом блоке (форматы — шапки тестов и
  tests/README.md, решение 122): Ellipsis 3pool (get_dy), PancakeSwap Stable и Lista Stable (get_dy, пулы реестра фабрики),
  THENA V1 (getAmountOut пар фабрики), KyberSwap Elastic v2 (квотер), PancakeSwap Infinity Stable (get_dy крючка), WooFi (query — лесенка и точки между).
  Суммы: ≈0,01 %, 1 % и 10 % баланса монеты входа, обе стороны. Откат квотера — в «reverted» (в «quotes» — только ответы).
  Пишет tests/data/{ellipsis, pancake_stable, lista_stable, thena_v1, infinity_stable, elastic_<дата>}/responses.json, woofi/ladder.json
  и README.md каждой папки.
Кто вызывает: python3 tools/public_record/bsc_families.py [имя …] [--rps 4]. От чего зависит: pub.py, bsc_abi.py, bsc_elastic.py.
Ошибки: отказ узла — наружу; ни одного ответа квотера у пула — RuntimeError.
"""

import argparse

import pub
from bsc_abi import BTCB, ETH, THE, USDC, USDT, WBNB, W, adr, decimals, get, num, sel
from bsc_elastic import elastic

def stable(node, pool, get_dy, amp):
    """Пул стейблсвапа: монеты, балансы, decimals, amp, fee и котировки get_dy(i, j, dx) заданной подписи."""
    coins, bal = [], []
    for k in range(8):
        c = get(node, pool, "coins(uint256)", k)
        b = get(node, pool, "balances(uint256)", k)
        if not c or not b or num(c) == 0:
            break
        coins.append(c)
        bal.append(b)
    p = {"pool": pool, "coins": coins, "balances": bal, "decimals": [decimals(node, adr(c)) for c in coins],
         "fee": get(node, pool, "fee()"), **amp(pool), "quotes": [], "reverted": []}
    for i in range(len(coins)):
        for j in range(len(coins)):
            for part in (10_000, 100, 10) if i != j else ():
                dx = num(bal[i]) // part
                if dx:
                    r = node.call(pool, sel(get_dy) + W(i) + W(j) + W(dx))
                    row = {"i": i, "j": j, "dx": str(dx)}
                    if "result" in r:
                        p["quotes"].append({**row, "out": r["result"]})
                    else:
                        p["reverted"].append({**row, "error": r["error"]})
    if not p["quotes"]:
        raise RuntimeError(f"{pool}: ни одного ответа {get_dy}: {p['reverted'][:1]}")
    return p


def largest(node, pools, n):
    """n пулов с наибольшим балансом (в единицах 1e18, монеты одного пула близки по цене); пустые отброшены."""
    rows = []
    for a in pools:
        c, b = get(node, a, "coins(uint256)", 0), get(node, a, "balances(uint256)", 0)
        if c and b and num(b):
            rows.append((num(b) * 10 ** (18 - decimals(node, adr(c))), a))
    return [a for _, a in sorted(rows, reverse=True)[:n]]


def ellipsis(node):
    p = stable(node, "0x160caed03795365f3a589f10c379ffa7d75d4e76", "get_dy(int128,int128,uint256)",
               lambda a: {"A": get(node, a, "A()")})
    return "ellipsis", "responses.json", {"pools": [p]}, "Ellipsis 3pool (BUSD, USDC, USDT)", "bsc_dex_curve_family.rs"


def pancake(node):
    f = "0x25a55f9f2279a54951133d503490342b50e5cd15"
    n = num(get(node, f, "pairLength()"))
    seen = [adr(get(node, f, "swapPairContract(uint256)", k)) for k in range(n)]
    pools = [stable(node, a, "get_dy(uint256,uint256,uint256)", lambda a: {"amp": get(node, a, "A()")})
             for a in dict.fromkeys(largest(node, seen, 3) + ["0x6d8fba276ec6f1eda2344da48565adbca7e4ffa5"])]
    return "pancake_stable", "responses.json", {"factory": f, "registry": n, "pools": pools}, "PancakeSwap StableSwap", "bsc_dex_stable_families.rs"


def lista(node):
    def amp(a):
        t0, t1 = num(get(node, a, "initial_A_time()")), num(get(node, a, "future_A_time()"))
        a0, a1, now = num(get(node, a, "initial_A()")), num(get(node, a, "future_A()")), node.block["timestamp"]
        v = a1 if now >= t1 else a0 + (a1 - a0) * (now - t0) // (t1 - t0) if a1 > a0 else a0 - (a0 - a1) * (now - t0) // (t1 - t0)
        return {"amp": "0x" + W(v), "initial_A": a0, "future_A": a1, "initial_A_time": t0, "future_A_time": t1,
                "checks": {k: get(node, a, k) for k in ("admin_fee()", "skipPriceDiff()", "price0DiffThreshold()",
                                                       "price1DiffThreshold()", "fetchOraclePrice()", "bnb_gas()")}}
    f = "0xde9c8e1536989d8c3817afdabc37c0fb44cb49b4"
    n = num(get(node, f, "pairLength()"))
    seen = [adr(get(node, f, "swapPairContract(uint256)", k)) for k in range(n)]
    pools = [stable(node, a, "get_dy(uint256,uint256,uint256)", amp) for a in largest(node, seen, 4)]
    return "lista_stable", "responses.json", {"factory": f, "registry": n, "pools": pools}, "Lista StableSwap", "bsc_dex_stable_families.rs"


def thena(node):
    f, pools = "0xafd89d21bdb66d00817d4153e055830b1c2b3970", []
    for x, y, st in ((WBNB, USDT, 0), (THE, WBNB, 0), (USDT, USDC, 1), (ETH, WBNB, 0)):
        pool = adr(get(node, f, "getPair(address,address,bool)", x, y, st))
        m = get(node, pool, "metadata()") if int(pool, 16) else None
        if not m or not num(m, 2) or not num(m, 3):
            continue
        p = {"pool": pool, "metadata": m, "fee": get(node, f, "getFee(bool)", st), "quotes": []}
        for side in (0, 1):
            for part in (10_000, 100, 10):
                dx, tin = num(m, 2 + side) // part, adr(m, 5 + side)
                out = get(node, pool, "getAmountOut(uint256,address)", dx, tin)
                if dx and out:
                    p["quotes"].append({"amount_in": str(dx), "token_in": tin, "out": out})
        pools.append(p)
    if {num(p["metadata"], 4) for p in pools} != {0, 1}:
        raise RuntimeError("нужны и стабильная, и волатильная пара")
    return "thena_v1", "responses.json", {"factory": f, "pools": pools}, "THENA V1", "bsc_dex_solidly_v1_family.rs"


def infinity(node):
    hook, bal = "0x86c3dc08fb5a6663cca15551575d5429e5efc017", None
    bal = [get(node, hook, "balances(uint256)", k) for k in (0, 1)]
    p = {"hook": hook, "balances": bal, "stored_rates": get(node, hook, "stored_rates()"),
         **{k: get(node, hook, k + "()") for k in ("A_precise", "fee", "offpeg_fee_multiplier")}, "quotes": []}
    for i, j in ((0, 1), (1, 0)):
        for part in (10_000, 100, 10):
            dx = num(bal[i]) // part
            out = get(node, hook, "get_dy(int128,int128,uint256)", i, j, dx)
            if out:
                p["quotes"].append({"i": i, "j": j, "dx": str(dx), "out": out})
    if not p["quotes"]:
        raise RuntimeError("крючок не дал ни одной котировки")
    return "infinity_stable", "responses.json", {"pools": [p]}, "PancakeSwap Infinity Stable", "bsc_dex_inf_stable.rs"


def woofi(node):
    r, e = "0x5520385bfcf07ec87c4c53a7d8d65595dff69fa4", 10 ** 18
    q = lambda a, b, x: num(get(node, r, "query(address,address,uint256)", a, b, x) or "0x" + "0" * 64)
    pairs = []
    for base in (WBNB, BTCB, ETH):
        quote_in = [{"in": str(x * e), "out": str(q(USDT, base, x * e))} for x in (50, 200, 1000, 5000)]
        if any(p["out"] == "0" for p in quote_in):
            continue
        sums = [int(p["out"]) for p in quote_in]
        line = lambda a, b, xs: [{"in": str(x), "out": str(q(a, b, x))} for x in xs]
        mid = [(a + b) // 2 for a, b in zip(sums, sums[1:])]
        pairs.append({"base": base, "quote_in": quote_in, "base_in": line(base, USDT, sums),
                      "between_quote_in": line(USDT, base, (100 * e, 600 * e, 3000 * e)), "between_base_in": line(base, USDT, mid)})
    if not pairs:
        raise RuntimeError("WooFi не дал котировок")
    return "woofi", "ladder.json", {"router": r, "pairs": pairs}, "WooFi, лесенка query", "bsc_dex_pmm_ladder.rs"


ALL = {f.__name__: f for f in (ellipsis, pancake, lista, thena, infinity, woofi, elastic)}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("names", nargs="*", help=", ".join(ALL))
    ap.add_argument("--rps", type=float, default=4.0)
    a = ap.parse_args()
    for name in a.names or ALL:
        node = pub.Rpc(56, a.rps)
        block = node.pin()
        folder, file, doc, title, test = ALL[name](node)
        pub.save(folder, {file: {"block": block["number"], "blockHash": block["hash"], "timestamp": block["timestamp"], **doc}},
                 title + " — ответы контрактов BSC на одном блоке (П2)",
                 [pub.source(node), f"Скрипт: tools/public_record/bsc_families.py {name}.", f"Тест: tests/{test}."],
                 gz=(file,) if name == "elastic" else ())  # ответы частей тиков — почти одни нули
        rows = doc.get("pools") or doc["pairs"]
        print(name, block["number"], [(r.get("pool") or r.get("hook") or r["base"], len(r.get("quotes", r.get("quote_in", []))),
                                       len(r.get("reverted", []))) for r in rows], flush=True)


if __name__ == "__main__":
    main()
