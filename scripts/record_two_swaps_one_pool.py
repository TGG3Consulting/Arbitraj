"""Решение 594 (R-C): два обмена подряд через один пул против одного — чем разность S(p + x) − S(p) отличается от правды.

Запуск: python3 scripts/record_two_swaps_one_pool.py --rpc URL --out FILE. Только чтение, один блок на файл.
Пул каждого вида, который в сети есть: V2, V3, V4 без крючка, Infinity CL, Algebra, Solidly (volatile, stable), StableSwap,
Liquidity Book, взвешенный Balancer, лесенка (WooFi). Обмен — шагом исполнителя v5 (contracts/out, подмена кода), балансы —
подменой состояния; eth_simulateV1 трижды на один пул: [A(p), B(x)] подряд; [p + x]; у взвешенного ещё [p′] и [p′ + x],
p′ = p / (1 − f). p и x — доли запаса входа в пуле. S(p) — выход A.
"""
import argparse
import gzip
import hashlib
import json
import pathlib

from eth_abi import decode, encode
from eth_utils import keccak

from record_woo_chain import EXEC, OUT, OZ5, SENDER, STEP, WNATIVE, Node, data, word

USDT, USDC_B, WBNB = ("0x55d398326f99059ff775485246999027b3197955", "0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d",
                      WNATIVE[56])
WETH_A, USDC_A = WNATIVE[42161], "0xaf88d065e77c8cc2239327c5edb3a432268e5831"
BAL_A = "0x040d1edc9569d4bab2d15287dc5a4f10f56a56b8"
ZERO = "0x" + "00" * 20
KEY4 = "(address,address,uint24,int24,address)"
KEYI = "(address,address,address,address,uint24,bytes32)"


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--rpc", required=True)
    a.add_argument("--out", required=True)
    a.add_argument("--algebra", default="", help="пул Algebra Integral")
    a.add_argument("--infinity", default="", help="id пула Infinity CL без крючка")
    a.add_argument("--max-calls", type=int, default=400)
    o = a.parse_args()
    n = Node(o.rpc, o.max_calls)
    chain = int(n.call("eth_chainId", []), 16)
    head = n.call("eth_getBlockByNumber", [hex(int(n.call("eth_blockNumber", []), 16) - 2), False])
    at = dict(blockHash=head["hash"], requireCanonical=True)
    text = (OUT / "ArbExecutor.bin-runtime").read_text()
    code = {EXEC: {"code": "0x" + text.strip().removeprefix("0x"),
                   "stateDiff": {word(0): word(int(SENDER, 16)), word(1): word(int(WNATIVE[chain], 16))}}}
    deadline = int(head["timestamp"], 16) + 300

    def view(to, sig, args, outs, over=None):
        got = n.call("eth_call", [dict(to=to, data=data(sig, args)), at] + ([over] if over else []))
        return decode(outs, bytes.fromhex(got[2:]))

    def slot_of(token):
        for base in [0, 1, 2, 3, 9, 51, OZ5] + list(range(4, 9)):
            key = "0x" + keccak(encode(["address", "uint256"], [SENDER, base])).hex()
            try:
                got, = view(token, "balanceOf(address)", [SENDER], ["uint256"], {token: {"stateDiff": {key: word(1 << 100)}}})
            except Exception:
                continue
            if got == 1 << 100:
                return key
        raise ValueError(f"слот баланса {token} не найден")

    def balance(token, who):
        return view(token, "balanceOf(address)", [who], ["uint256"])[0]

    rows, skipped = [], []

    def two(kind, name, pool, step, token_in, token_out, reserve, fee_pips=None, data_=b"", **more):
        """Записать пул: reserve — запас входа, доли p = 1/200, x = 1/500."""
        try:
            key = slot_of(token_in)
            p, x = reserve // 200, reserve // 500

            def run(amounts):
                calls = [{"from": SENDER, "to": token_in, "data": data("approve(address,uint256)", [EXEC, sum(amounts)])}]
                for dx in amounts:
                    sig = "execute(address,uint256,address,uint256,uint256," + STEP + "[])"
                    calls.append({"from": SENDER, "to": EXEC, "data": data(sig, [token_in, dx, token_out, 0, deadline,
                                  [(step, pool, token_in, token_out, 10000, data_)]])})
                over = {**code, token_in: {"stateDiff": {key: word(sum(amounts) * 2)}}}
                got, = n.call("eth_simulateV1", [{"blockStateCalls": [{"calls": calls, "stateOverrides": over}],
                                                  "validation": False}, at])
                if got["parentHash"] != at["blockHash"] or any(c["status"] != "0x1" for c in got["calls"]):
                    raise ValueError("обмен откатился: " + str([c.get("error") for c in got["calls"]])[:200])
                return [int(c["returnData"], 16) for c in got["calls"][1:]]

            first, second = run([p, x])
            row = dict(kind=kind, name=name, pool=pool, step=step, token_in=token_in, token_out=token_out,
                       reserve_in=str(reserve), p=str(p), x=str(x), first=str(first), second=str(second),
                       sum=str(run([p + x])[0]), alone=str(run([x])[0]), **more)
            if fee_pips is not None:
                p2 = p * 10**6 // (10**6 - fee_pips)
                row.update(fee_pips=fee_pips, p2=str(p2), s_p2=str(run([p2])[0]), s_p2_x=str(run([p2 + x])[0]))
            diff = int(row["sum"]) - first
            print(f"{kind:14} {name:18} правда {second} разность {diff} ({(diff / second - 1) * 100:+.6f} %)", flush=True)
            rows.append(row)
        except Exception as e:
            skipped.append(dict(kind=kind, name=name, why=str(e)[:300]))
            print(f"{kind:14} {name:18} нет: {str(e)[:160]}", flush=True)

    if chain == 56:
        pair = "0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae"
        two("v2", "WBNB/USDT PCS", pair, 0, WBNB, USDT, balance(WBNB, pair), data_=encode(["uint24"], [2500]))
        pool = "0x36696169c63e42cd08ce11f5deebbcebae652050"
        two("v3", "WBNB/USDT PCS", pool, 1, WBNB, USDT, balance(WBNB, pool) // 20)
        factory = "0xafd89d21bdb66d00817d4153e055830b1c2b3970"
        for kind, x, y, stable in (("solidly", WBNB, USDT, False), ("solidly_stable", USDT, USDC_B, True)):
            pool, = view(factory, "getPair(address,address,bool)", [x, y, stable], ["address"])
            two(kind, "THENA V1", pool, 3, x, y, balance(x, pool))
        pool = "0x3efebc418efb585248a0d2140cfb87afcc2c63dd"
        i, j = (0, 1) if view(pool, "coins(uint256)", [0], ["address"])[0].lower() == USDT else (1, 0)
        two("stableswap", "USDT/USDC PCS", pool, 9, USDT, USDC_B, balance(USDT, pool),
            data_=encode(["uint256", "uint256"], [i, j]))
        if o.algebra:
            x, = view(o.algebra, "token0()", [], ["address"])
            y, = view(o.algebra, "token1()", [], ["address"])
            two("algebra", "THENA V3", o.algebra, 2, x, y, balance(x, o.algebra) // 20)
        manager, lens = "0x28e2ea090877bf75740558f6bfb36a5ffee9e9df", "0xd13dd3d6e93f276fafc9db9e6bb47c1180aee0c4"
        best = (0, None)
        for fee, spacing in ((100, 1), (500, 10), (3000, 60), (10, 1), (50, 1)):
            for c1 in (USDC_B, WBNB):
                key = encode([KEY4], [(USDT, c1, fee, spacing, ZERO)])
                liq, = view(lens, "getLiquidity(bytes32)", [keccak(key)], ["uint128"])
                if liq > best[0]:
                    best = (liq, (USDT, c1, fee, key))
        if best[1]:
            x, y, fee, key = best[1]
            two("v4", f"USDT/{y[:8]} {fee}", manager, 19, x, y, best[0] // 2000, data_=key, liquidity=str(best[0]))
        cl, vault = "0xa0ffb9c1ce1fe56963b0321b32e7a0302114058b", "0x238a358808379702088667322f80ac48bad5e6c4"
        if o.infinity:
            pid = bytes.fromhex(o.infinity[2:])
            c0, c1, hooks, manager, fee, params = view(cl, "poolIdToPoolKey(bytes32)", [pid],
                                                       ["address", "address", "address", "address", "uint24", "bytes32"])
            if int(hooks, 16):
                raise SystemExit("у пула Infinity крючок")
            liq, = view(cl, "getLiquidity(bytes32)", [pid], ["uint128"])
            two("infinity_cl", f"{c0[:8]}/{c1[:8]} {fee}", vault, 20, c0, c1, liq // 200,
                data_=encode([KEYI], [(c0, c1, hooks, manager, fee, params)]), liquidity=str(liq))
        woo = "0x5520385bfcf07ec87c4c53a7d8d65595dff69fa4"
        two("ladder", "WooFi WBNB/USDT", woo, 6, WBNB, USDT, balance(WBNB, woo))
    if chain == 42161:
        factory = "0x8e42f2f4101563bf679975178e880fd87d3efd4e"
        best = (0, None)
        for step in (5, 10, 15, 20, 25):
            _, pool, _, _ = view(factory, "getLBPairInformation(address,address,uint256)", [WETH_A, USDC_A, step],
                                 ["uint16", "address", "bool", "bool"])
            if int(pool, 16):
                have = balance(WETH_A, pool)
                best = max(best, (have, pool))
        if best[1]:
            # Запас пула — на стороне WETH: вход USDC, запас входа — WETH пула по цене активного бина (128.128).
            active, = view(best[1], "getActiveId()", [], ["uint24"])
            price, = view(best[1], "getPriceFromId(uint24)", [active], ["uint256"])
            two("lb", "USDC/WETH LFJ 2.1", best[1], 18, USDC_A, WETH_A, best[0] * price >> 128, active_id=active)
        vault = "0xba12222222228d8ba445958a75a0704d566bf2c8"
        pid = bytes.fromhex("cc65a812ce382ab909a11e434dbf75b34f1cc59d000200000000000000000001")
        tokens, balances, _ = view(vault, "getPoolTokens(bytes32)", [pid], ["address[]", "uint256[]", "uint256"])
        fee, = view("0x" + pid[:20].hex(), "getSwapFeePercentage()", [], ["uint256"])
        k = [t.lower() for t in tokens].index(WETH_A)
        two("weighted", "80BAL-20WETH", vault, 17, WETH_A, BAL_A, balances[k], fee_pips=fee // 10**12, data_=pid)
    out = pathlib.Path(o.out)
    out.write_text(json.dumps(dict(chain_id=chain, endpoint=o.rpc, selector=at, block=int(head["number"], 16),
        runtime_file="contracts/out/ArbExecutor.bin-runtime", runtime_file_sha256=hashlib.sha256(text.encode()).hexdigest(),
        pools=rows, skipped=skipped), ensure_ascii=False, indent=1) + "\n")
    raw = json.dumps(n.raw, ensure_ascii=False, separators=(",", ":")).replace(text.strip().removeprefix("0x"), "ArbExecutor")
    with gzip.GzipFile(out.with_suffix(".raw.json.gz"), "wb", mtime=0) as f:
        f.write(raw.encode())


if __name__ == "__main__":
    main()
