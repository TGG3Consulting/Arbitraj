"""BaiBai v2 на Base: сходится ли новая реализация с нашим адаптером и модулем (решение 628, T628-03).

Что делает: на одном блоке читает реализации трёх прокси, хранилища пар и их остатки; меняет WETH ↔ USDC напрямую через Entry
(котировка, выплата, отказ при минимуме + 1); то же — через сборку BasePmmExecutor; котировка при разных чаевых против
полей пары priorityTipFloorMwei / PipsPerMwei / CapPips; на ряду блоков — цена против Uniswap V3, PancakeSwap V3 и
Aerodrome Slipstream. Настоящие обмены — из файла собранных событий Swap хранилищ.
Кто вызывает: человек: python scripts/record_baibai_v2.py <узел Base> <BasePmmExecutor.json> <события.json>
От чего зависит: scripts/record_lunarbase_impl.py (Chain), config/first_run_dex.json. Только чтение, без ключей.
Пишет tests/data/baibai_2026-12-24/base.json (проверка — tests/baibai_v2_628.rs).
"""
import json
import sys

from eth_abi import decode
from eth_utils import keccak
from record_lunarbase_impl import MODULE, ORDER, ROOT, SLOT, WALLET, Chain, data, digest, num

WETH, USDC = "0x4200000000000000000000000000000000000006", "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
TRIPLE = ["address", "address", "uint256"]
SIZES = [10**14, 10**15, 10**16, 10**17, 5 * 10**17]
BLOCKS, STEP, USD = 40, 70, (100, 500, 1000)


def profiles():
    rows = json.loads((ROOT / "config/first_run_dex.json").read_text("utf8"))
    return {r["id"]: r["settings"] for r in rows if r["chain_id"] == 8453}


def pair_of(row):
    return decode(["uint256", "uint256"], bytes.fromhex(row["returnData"][2:])) if row["status"] == "0x1" else (0, 0)


class Bai(Chain):
    """Узел Base и роли BaiBai из профиля."""

    def __init__(self, url):
        super().__init__("base", url)
        self.all = profiles()
        p = self.all["baibai"]
        self.entry, self.book, self.old_vault, self.profile = p["dex.pmm_pool"], p["dex.oracle"], p["dex.vault"], p

    def view(self, to, sig, types, args, out, at):
        return decode(out, bytes.fromhex(self.rpc("eth_call", {"to": to, "data": data(sig, types, args)}, at)[2:]))

    def ask(self, name, token, amount, who=WALLET):
        return (name, WALLET, self.entry, data("quoteFor(address,address,uint256,address)", [*TRIPLE, "address"], [WETH, token, amount, who]), 0)

    def swap(self, name, token, amount, low):
        return (name, WALLET, self.entry, data("swapExactAmountIn(address,address,uint256,uint256,address)",
                                               [*TRIPLE, "uint256", "address"], [WETH, token, amount, low, WALLET]), 0)


def approve(name, token, spender, amount):
    return (name, WALLET, token, data("approve(address,uint256)", ["address", "uint256"], [spender, amount]), 0)


def deals(c, at, base, runtime):
    """Обмены обеих сторон напрямую и продажа через модуль, по объёмам SIZES."""
    out = []
    for n in SIZES:
        first = [("wrap", WALLET, WETH, data("deposit()"), 10**19), approve("a", WETH, c.entry, n), c.ask("q", WETH, n)]
        sell = pair_of(c.run(at, first, 0, base)["q"])
        steps = first + [c.swap("above", WETH, n, sell[0] + 1), c.swap("sell", WETH, n, sell[0]), approve("b", USDC, c.entry, sell[0]),
                         c.ask("back", USDC, sell[0]), c.swap("buy", USDC, sell[0], 1)]
        r = c.run(at, steps, 0, base)
        via = [first[0], approve("m", WETH, MODULE, n), ("module", WALLET, MODULE, data(*ORDER, [c.entry, WETH, USDC, n, 1, 2**48]), 0)]
        m = c.run(at, via, 0, base, {MODULE: {"code": "0x" + runtime}})["module"]
        out.append(dict(amount=str(n), quote_sell=str(sell[0]), fee_sell=str(sell[1]), paid_sell=str(num(r["sell"])), above=r["above"]["error"],
                        quote_buy=str(pair_of(r["back"])[0]), paid_buy=str(num(r["buy"])),
                        module=dict(status=m["status"], error=m["error"])))
    return out


def rivals(c, token, other, amount):
    """Котировки обычных пулов пары WETH/USDC: Uniswap V3, PancakeSwap V3, Aerodrome Slipstream."""
    ask = lambda n, to, kind, key: (n, WALLET, to.lower(), data(f"quoteExactInputSingle((address,address,uint256,{kind},uint160))",
                                    [f"(address,address,uint256,{kind},uint160)"], [(token, other, amount, key, 0)]), 0)
    q = {k: c.all[k]["dex.quoter"] for k in ("uniswap-v3-base", "pancakeswap-v3-base", "aerodrome-slipstream")}
    return [ask(f"uniswap {f}", q["uniswap-v3-base"], "uint24", f) for f in (100, 500, 3000)] + \
           [ask(f"pancake {f}", q["pancakeswap-v3-base"], "uint24", f) for f in (100, 500, 2500)] + \
           [ask(f"aerodrome {s}", q["aerodrome-slipstream"], "int24", s) for s in (1, 10, 50, 100)]


def against(c, head):
    rows = []
    for k in range(BLOCKS):
        b = c.rpc("eth_getBlockByNumber", hex(head - k * STEP), False)
        at, base = {"blockHash": b["hash"]}, int(b["baseFeePerGas"], 16)
        price = int(c.run(at, rivals(c, WETH, USDC, 10**18), 0, base)["uniswap 500"]["returnData"][:66], 16)
        for usd in USD:
            for side, token, other, n in (("sell", WETH, USDC, usd * 10**24 // price), ("buy", USDC, WETH, usd * 10**6)):
                r = c.run(at, [c.ask("bai", token, n), *rivals(c, token, other, n)], 0, base)
                bai = pair_of(r.pop("bai"))[0]
                outs = {k2: int(v["returnData"][:66], 16) for k2, v in r.items() if v["status"] == "0x1" and len(v["returnData"]) > 2}
                best = max(outs, key=outs.get)
                rows.append(dict(block=int(b["number"], 16), usd=usd, side=side, baibai=str(bai), best=best, best_out=str(outs[best])))
    return rows


if __name__ == "__main__":
    c = Bai(sys.argv[1])
    runtime = json.loads(open(sys.argv[2], encoding="utf8").read())["runtime"]
    head = c.rpc("eth_getBlockByNumber", "latest", False)
    at, base = {"blockHash": head["hash"]}, int(head["baseFeePerGas"], 16)
    impl = lambda a: "0x" + c.rpc("eth_getStorageAt", a, SLOT, at)[-40:]
    roles = {n: dict(address=a, implementation=impl(a), code=digest(c.rpc("eth_getCode", impl(a), at)))
             for n, a in (("entry", c.entry), ("book", c.book), ("old_vault", c.old_vault))}
    hold = lambda who: {"usdc": str(c.view(USDC, "balanceOf(address)", ["address"], [who], ["uint256"], at)[0]),
                        "weth": str(c.view(WETH, "balanceOf(address)", ["address"], [who], ["uint256"], at)[0])}
    markets = []
    for coin in c.view(c.entry, "routedBases()", (), (), ["address[]"], at)[0]:
        for v in c.view(c.entry, "vaultsFor(address)", ["address"], [coin], ["address[]"], at)[0]:
            markets.append(dict(coin=coin, vault=v, code=digest(c.rpc("eth_getCode", v, at)), holds=hold(v)))
    vault = next(m["vault"] for m in markets if m["coin"] == WETH)
    state = c.rpc("eth_call", {"to": vault, "data": data("getPairState(address)", ["address"], [WETH])}, at)
    # PairStateView: слово 0 — смещение, дальше PairConfig по порядку полей; чаевые — поля 20, 21, 22.
    tip = [int(state[2 + 64 * (1 + i):66 + 64 * (1 + i)], 16) for i in (20, 21, 22)]
    tips = []
    for t in (0, tip[0] * 10**6, tip[0] * 10**6 + 10**6 // tip[1] - 1, tip[0] * 10**6 + 10**6 // tip[1], 30 * 10**6, 10**8, 10**9):
        q = pair_of(c.run(at, [c.ask("q", WETH, 10**16)], t, base)["q"])
        tips.append(dict(tip_wei=str(t), out=str(q[0]), fee=str(q[1])))
    record = dict(chain_id=8453, endpoint=sys.argv[1], block=dict(number=int(head["number"], 16), hash=head["hash"]), roles=roles, markets=markets,
                  old_vault_holds=hold(c.old_vault), tip=dict(floor_mwei=tip[0], pips_per_mwei=tip[1], cap_pips=tip[2], quotes=tips),
                  deals=deals(c, at, base, runtime), against=against(c, int(head["number"], 16)))
    swap = "0x" + keccak(text="Swap(address,address,address,bool,uint256,uint256,uint256,uint256,int128)").hex()
    record["swaps"] = [dict(block=int(s["blockNumber"], 16), tx=s["transactionHash"], vault=s["address"], data=s["data"])
                       for s in json.load(open(sys.argv[3], encoding="utf8")) if s["topics"][0] == swap]
    out = ROOT / "tests/data/baibai_2026-12-24/base.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps(record, indent=1, ensure_ascii=False) + "\n", encoding="utf8")
    print(record["block"], record["tip"], [d["module"] for d in record["deals"]], len(record["against"]))
