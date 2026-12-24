#!/usr/bin/env python3
"""Решение 625 (К31): пара, принимающая обмен только от своего роутера, — прямой обмен и обмен через роутер на одном блоке.

Запуск: python3 scripts/record_router_only.py --rpc URL --rpc2 URL --out ПАПКА   (узлы BSC)
Только чтение, ключей и транзакций нет. На каждую пару и сторону — три eth_simulateV1 на закреплённом блоке, ответы двух узлов:
direct и wide — семь вызовов quote/v2_pair_calls.rs build (шаг V2 исполнителя с комиссией роутера и с WIDE); router_swap — восемь вызовов
check/quoter_fee_router.rs build: вход из пары пустому кошельку, sync, approve роутеру, обмен dex.router. Вход — 1 % резерва.
"""
import argparse
import gzip
import hashlib
import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "tools/arbitrum_record"), str(ROOT / "scripts")]
from record_exec_deadline import ask, block_hash  # noqa: E402
from record_v2_pair_reason import MAX, own  # noqa: E402
from v4live_rpc import ad, enc_execute, sel, w  # noqa: E402

BABY = "0xc9a0f685f39d05d835c369036251ee3aeaaf3c47"
# Пара → (роутер DEX, комиссия или None — спросить transactionFee роутера). Последняя — сравнение: PancakeSwap V2 WBNB-USDT.
PAIRS = {"0xfef603d2bdc70ca9c26b96d4d04cd33f9352a9a7": (BABY, None), "0xdb81b16d052c4553bea9d7f25691e42990b021db": (BABY, None),
         "0x0536c8b0c3685b6e3c62a7b5c4e8b83f938f12d1": (BABY, None),
         "0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae": ("0x10ed43c718714eb63d5aa57b78b54704e256024e", 2500)}
# Заведомо большая комиссия шага, 1e-6 (check/quoter_fee_router.rs WIDE): выход вдвое меньше — K проходит при любой комиссии пары.
WIDE = 500_000
SWAP = "swapExactTokensForTokensSupportingFeeOnTransferTokens(uint256,uint256,address[],address,uint256)"


def main():
    a = argparse.ArgumentParser()
    for k in ("--rpc", "--rpc2", "--out"):
        a.add_argument(k, required=True)
    a = a.parse_args()
    head = ask(a.rpc, "eth_getBlockByNumber", ["latest", False])
    at = head["number"]
    if block_hash(a.rpc2, at) != head["hash"]:
        raise SystemExit("узлы видят разные блоки — запись не склеивается")

    def view(to, sig, tail=""):
        return ask(a.rpc, "eth_call", [dict(to=to, data="0x" + sel(sig) + tail), at])

    x, me = own("arb.v2_pair_quote"), own("arb.v2_pair_quote.owner")
    code = "0x" + (ROOT / "contracts/out/ArbExecutor.bin-runtime").read_text().strip().removeprefix("0x")
    over = {x: dict(code=code, state={"0x" + "0" * 64: "0x" + ad(me)})}
    reserves = "0x" + sel("getReserves()")

    def both(rows, more):
        calls = [{"from": f, "to": t, "input": d} for f, t, d in rows]
        req = [dict(blockStateCalls=[dict(calls=calls, **more)], validation=False), at]
        got = [ask(u, "eth_simulateV1", req)[0]["calls"] for u in (a.rpc, a.rpc2)]
        for c in (c for one in got for c in one):
            c["logs"] = []
        return dict(calls=calls, answers=got)

    cases = []
    for pair, (router, fixed) in PAIRS.items():
        t = ["0x" + view(pair, s)[-40:] for s in ("token0()", "token1()")]
        r = view(pair, "getReserves()")
        for i in (0, 1):
            tin, tout, amount = t[i], t[1 - i], int(r[2 + 64 * i:66 + 64 * i], 16) // 100
            fee = fixed or 1_000_000 - int(view(router, "transactionFee(address,address,address)", ad(tin) + ad(tout) + w(0)), 16)

            def start(to):
                return [(me, pair, reserves), (pair, tin, "0x" + sel("transfer(address,uint256)") + ad(to) + w(amount)),
                        (me, pair, "0x" + sel("sync()")), (me, pair, reserves), (me, tin, "0x" + sel("balanceOf(address)") + ad(to))]

            def direct(pips):
                step = dict(kind=0, pool=pair, tokenIn=tin, tokenOut=tout, shareBps=10000, data="0x" + w(pips))
                return start(x) + [(me, x, enc_execute(tin, 0, tout, 1, MAX, [step])), (me, pair, reserves)]

            swap = "0x" + sel(SWAP) + w(amount) + w(1) + w(0xA0) + ad(me) + w(MAX) + w(2) + ad(tin) + ad(tout)
            own_router = start(me) + [(me, tin, "0x" + sel("approve(address,uint256)") + ad(router) + w(amount)), (me, router, swap),
                                      (me, pair, reserves)]
            case = dict(pair=pair, router=router, token0=t[0], token1=t[1], zero_in=i == 0, fee_pips=fee, amount=str(amount),
                        direct=both(direct(fee), dict(stateOverrides=over)), wide=both(direct(WIDE), dict(stateOverrides=over)),
                        router_swap=both(own_router, {}))
            cases.append(case)
            for k in ("direct", "wide", "router_swap"):
                print(pair[:8], i, fee, k, [[c["status"] for c in n] for n in case[k]["answers"]],
                      [(c.get("error") or {}).get("message", "")[:60] for c in case[k]["answers"][0] if c["status"] == "0x0"])
    codes = {r: ask(a.rpc, "eth_getCode", [r, at]) for r in sorted({r for r, _ in PAIRS.values()})}
    if codes != {r: ask(a.rpc2, "eth_getCode", [r, at]) for r in codes}:
        raise SystemExit("код роутера у узлов разный")
    out = dict(chain=int(ask(a.rpc, "eth_chainId", []), 16), block=int(at, 16), hash=head["hash"],
               nodes=[dict(url=u, client=ask(u, "web3_clientVersion", [])) for u in (a.rpc, a.rpc2)],
               code_sha256=hashlib.sha256(bytes.fromhex(code[2:])).hexdigest(), cases=cases)
    folder = pathlib.Path(a.out)
    folder.mkdir(parents=True, exist_ok=True)
    for name, raw in (("record.json", json.dumps(out, ensure_ascii=False, indent=1) + "\n"),
                      ("router_code.json.gz", gzip.compress(json.dumps(codes).encode(), 9, mtime=0))):
        raw = raw if isinstance(raw, bytes) else raw.encode()
        (folder / name).write_bytes(raw)
        print(name, len(raw), hashlib.sha256(raw).hexdigest())
    print(out["block"], out["hash"], out["nodes"])


if __name__ == "__main__":
    main()
