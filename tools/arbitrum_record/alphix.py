#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/alphix.py
Что делает: решение 585 ч. 4, запись R1 (проект newfam §3, §10) — Alphix (крючок Uniswap V4) своим узлом, только
  чтение: код крючка (размер, keccak — для роли `hook` в dex.launch_roles), getPoolKey()/getPoolId()/poolManager()
  крючка (ABI — Sourcify 42161 0x5e64…e0c0, exact_match), событие Initialize PoolManager с этим id (ключ для
  dex.launch_pool_keys), StateView getSlot0/getLiquidity, лесенка V4 Quoter quoteExactInputSingle с крючком на
  --sizes обеих сторон на --blocks блоках подряд, события пула (Swap, ModifyLiquidity, Donate) на тех же блоках —
  Г1 (меняется ли лесенка без событий). Пишет tests/data/arbitrum_alphix_<дата>/: key.json, ladder.json,
  events.json, state.json, raw_rpc.json, meta.json. Тест — tests/arbitrum_alphix.rs.
  Base: тот же скрипт с --rpc <узел Base> и адресами Base (крючок Base в официальных источниках не найден — см.
  docs/notes/arbitrum/dex-settings-arbitrum.md §10).
Кто вызывает: record_all.py (--only alphix) или вручную: python3 tools/arbitrum_record/alphix.py --rpc URL.
От чего зависит: newfam_rec.py. Адреса по умолчанию: крючок — адаптер DefiLlama (требует проверки узлом),
  PoolManager / StateView / V4 Quoter — Uniswap docs v4 deployments (Arbitrum One).
Ошибки: код выхода 2 — у крючка нет кода или getPoolKey() не ответил; иначе 0.
"""

import argparse
import sys

import newfam_rec as r

SWAP = r.topic("Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24)")
MODIFY = r.topic("ModifyLiquidity(bytes32,address,int24,int24,int256,bytes32)")
DONATE = r.topic("Donate(bytes32,address,uint256,uint256)")
INIT = r.topic("Initialize(bytes32,address,address,uint24,int24,address,uint160,int24)")
QUOTE = "quoteExactInputSingle(((address,address,uint24,int24,address),bool,uint128,bytes))"


def key_words(k):
    """Пять слов ABI PoolKey."""
    return r.ad(k["currency0"]) + r.ad(k["currency1"]) + r.w(k["fee"]) + r.w(k["tickSpacing"]) + r.ad(k["hooks"])


def ladder(node, quoter, k, zfo, sizes, tag):
    """Точки лесенки одной стороны на блоке: [{amount_in, amount_out | None, error}]."""
    pts = []
    for a in sizes:
        args = r.w(0x20) + key_words(k) + r.w(1 if zfo else 0) + r.w(a) + r.w(0x100) + r.w(0)
        res = r.call(node, quoter, QUOTE, args, tag)
        out = str(r.word(res["result"], 0)) if "result" in res else None
        pts.append({"amount_in": str(a), "amount_out": out, "error": res.get("error")})
    return pts


def main():
    ap = argparse.ArgumentParser(description="Запись Alphix (решение 585 ч. 4, R1)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--rps", type=float, default=20.0, help="предел запросов в секунду к узлу")
    ap.add_argument("--hook", default="0x5e645c3d580976ca9e3fe77525d954e73a0ce0c0")
    ap.add_argument("--pool-manager", default="0x360e68faccca8ca495c1b759fd9eee466db9fb32")
    ap.add_argument("--state-view", default="0x76fd297e2d437cd7f76d50f01afe6160f86e9990")
    ap.add_argument("--quoter", default="0x8928074ca1b241d8ec02815881c1af11e8bc5219")
    ap.add_argument("--sizes", default="0.0001,0.001,0.01,0.1,1,10,100,1000,10000,100000",
                    help="суммы входа в целых токенах стороны (через запятую)")
    ap.add_argument("--blocks", type=int, default=20, help="блоков подряд для лесенки и событий (Г1)")
    ap.add_argument("--log-blocks", type=int, default=50_000_000, help="окно поиска Initialize до головы")
    a = ap.parse_args()
    node = r.ReadNode(a.rpc, a.rps)
    d = r.out_dir("alphix")
    b = r.head(node)
    tag = hex(b)
    hook_code = r.code(node, a.hook, tag)
    pk = r.call(node, a.hook, "getPoolKey()", "", tag)
    if hook_code["bytes"] == 0 or "result" not in pk:
        r.finish(node, d, {"error": "у крючка нет кода или getPoolKey() не ответил", "block": b})
        sys.exit(2)
    h = pk["result"]
    k = {"currency0": r.adr(h, 0), "currency1": r.adr(h, 1), "fee": r.word(h, 2), "tickSpacing": r.word(h, 3),
         "hooks": r.adr(h, 4)}
    if k["tickSpacing"] >> 23:
        k["tickSpacing"] -= 1 << 24
    pid = r.call(node, a.hook, "getPoolId()", "", tag).get("result")
    mgr = r.call(node, a.hook, "poolManager()", "", tag)
    raw_key = "0x" + key_words(k)
    init = r.logs(node, a.pool_manager, [INIT, pid], max(0, b - a.log_blocks), b) if pid else []
    r.save(d, "key.json", {"block": b, "hook": a.hook, "hook_code": hook_code, "key": k, "pool_id": pid,
                           "launch_pool_key": raw_key, "pool_manager_of_hook": mgr,
                           "initialize_id": init[0]["topics"][1] if init else None, "initialize": init})
    dec = {}
    for t in (k["currency0"], k["currency1"]):
        res = r.call(node, t, "decimals()", "", tag)
        dec[t] = r.word(res["result"], 0) if "result" in res else 18
    human = [s.strip() for s in a.sizes.split(",") if s.strip()]
    rows, state, blocks = [], [], []
    cur = b
    for i in range(a.blocks):
        cur = cur if i == 0 else r.wait_next(node, cur)
        t = hex(cur)
        blocks.append(cur)
        state.append({"block": cur, "slot0": r.call(node, a.state_view, "getSlot0(bytes32)", pid[2:], t),
                      "liquidity": r.call(node, a.state_view, "getLiquidity(bytes32)", pid[2:], t)})
        for zfo, tin in ((True, k["currency0"]), (False, k["currency1"])):
            rows.append({"block": cur, "zero_for_one": zfo,
                         "points": ladder(node, a.quoter, k, zfo, r.amounts(dec[tin], human), t)})
    ev = r.logs(node, a.pool_manager, [[SWAP, MODIFY, DONATE], pid], blocks[0], blocks[-1])
    busy = {int(e["blockNumber"], 16) for e in ev}
    r.save(d, "ladder.json", {"decimals": dec, "rows": rows})
    r.save(d, "state.json", state)
    r.save(d, "events.json", {"events": ev, "quiet_blocks": [x for x in blocks if x not in busy]})
    r.finish(node, d, {"block": b, "blocks": blocks, "hook": a.hook})


if __name__ == "__main__":
    main()
