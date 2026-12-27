"""Файл: tools/public_record/bsc_asleep.py
Что делает: решение 694 — ответы контрактов BSC на ОДНОМ закреплённом блоке для тестов перепроверки спящих пулов (tests/asleep_*_694.rs):
  головы спящих V3 / V4 / Infinity CL, две кривые DODO DPP (пустая и с резервами), Lista на паузе и в работе, котировки двух пар
  ElfomoFi, пул Algebra Integral целиком (обход тиков, как load_algebra_integral.rs), 51 пара PancakeSwap V2 с USDT.
  Список пулов — pools.json той же папки. Пишет answers.json: «контракт:данные вызова» → ответ (null — откат) и README.md.
Кто вызывает: python3 tools/public_record/bsc_asleep.py. От чего зависит: pub.py, bsc_abi.py.
Ошибки: отказ узла — pub.Refused наружу.
"""

import json

import pub
from bsc_abi import USDT, W, num, sel

DIR = pub.ROOT / "tests/data/market_asleep_2026-12"
MC = "0xca11bde05977b3631167028862be2a173976ca11"
# Точки лесенки ElfomoFi, USDT (условные; у бота — dex.pmm_ladder_usd).
SIZES = (10, 100, 800)


def main():
    pools = json.loads((DIR / "pools.json").read_text())
    node, book = pub.Rpc(56, rps=4), {}
    node.pin()

    def ask(to, sig, *args):
        data = sel(sig) + "".join(W(a) for a in args)
        got = node.call(to, data).get("result")
        book[f"{to}:{data}"] = got if got != "0x" else None
        return book[f"{to}:{data}"]

    for x in pools["v3"]:
        ask(x["pool"], "slot0()")
        ask(x["pool"], "liquidity()")
        ask(x["pool"], "tickSpacing()")
    for x in pools["cl"]:
        ask(x["reader"], "getSlot0(bytes32)", x["id"])
        ask(x["reader"], "getLiquidity(bytes32)", x["id"])
    for x in pools["dpp"]:
        ask(x["pool"], "getPMMStateForCall()")
        ask(x["pool"], "getUserFeeRate(address)", 0)
        ask(x["pool"], "_BASE_TOKEN_()")
        ask(x["pool"], "_QUOTE_TOKEN_()")
    for x in pools["lista"]:
        for k in range(8):
            ask(x["pool"], "coins(uint256)", k)
            ask(x["pool"], "balances(uint256)", k)
        for s in ("fee", "initial_A", "future_A", "initial_A_time", "future_A_time", "admin_fee", "skipPriceDiff",
                  "price0DiffThreshold", "price1DiffThreshold", "fetchOraclePrice", "paused"):
            ask(x["pool"], s + "()")
    ask(MC, "getCurrentBlockTimestamp()")
    for x in pools["elfomo"]:
        for usd in SIZES:
            size = usd * 10**18
            ask(x["contract"], "getAmountOut(address,address,uint256)", USDT, x["coin"], size)
            coins = ask(x["contract"], "getAmountIn(address,address,uint256)", x["coin"], USDT, size)
            if coins and num(coins):
                ask(x["contract"], "getAmountOut(address,address,uint256)", x["coin"], USDT, num(coins))
    for x in pools["integral"]:
        for s in ("globalState", "liquidity", "fee", "tickSpacing"):
            ask(x["pool"], s + "()")
        for start, up in (("nextTickGlobal", True), ("prevTickGlobal", False)):
            t = int(ask(x["pool"], start + "()"), 16)
            t -= (1 << 256) if t >> 255 else 0
            for _ in range(pools["integral_steps"]):
                row = ask(x["pool"], "ticks(int24)", t)
                n = num(row, 3 if up else 2)
                n -= (1 << 256) if n >> 255 else 0
                if (up and n <= t) or (not up and n >= t):
                    break
                t = n
    for pool, _ in pools["v2"]:
        ask(pool, "getReserves()")
    named = [x["coin"] for part in ("v3", "cl", "dpp", "lista", "elfomo", "integral") for x in pools[part]]
    for coin in sorted({*named, *(c for _, c in pools["v2"])}):
        ask(coin, "decimals()")
    (DIR / "answers.json").write_text(json.dumps({"block": node.block, "node": node.url, "answers": book}, indent=0) + "\n")
    print(node.block, len(book), "ответов,", sum(v is None for v in book.values()), "откатов")


if __name__ == "__main__":
    main()
