#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/oracle_amm.py
Что делает: решение 585 ч. 4, запись R3 (проект newfam §5, §10) — оракульные AMM своим узлом, только чтение
  (newfam_rec.py: белый список методов, --rps):
  --which nabla: код Portal (keccak → dex.factory_runtime_hash), getRouters, getRouterAssets(router); у роутера —
    oracleAdapter() (→ dex.oracle; адаптер лент Chainlink) с кодом, poolByAsset(актив) (0 — пула нет, обмен
    ASSET_NOT_REGISTERED), getPriceFeed(актив) адаптера → (лента, предел возраста, знаков); на --blocks блоках подряд:
    время блока, latestRoundData() лент (updatedAt → запас), getAssetPrice, лесенка
    Portal.quoteSwapExactTokensForTokens(вход, пути, роутер, цены) обе стороны каждой пары с ответом/текстом отката;
  --which brownfi: фабрики V2 и V3 — код (keccak), minPriceAge, priceOracle → pythContract, allPairs; по парам —
    token0/1, getReserves, priceFeedIds, getPriceUnsafe; на --blocks блоках — время блока и publishTime лент.
  Симуляция модуля BrownFiModule.quote — после развёртывания модуля (адрес — dex.router), отдельным запуском.
  Пишет tests/data/arbitrum_oracle_amm_<дата>/<which>.json, raw_rpc.json, meta.json. Тест — tests/arbitrum_oracle_amm.rs.
Кто вызывает: record_all.py (--only nabla,brownfi) или вручную: python3 tools/arbitrum_record/oracle_amm.py --rpc URL --which nabla.
От чего зависит: newfam_rec.py. Адреса по умолчанию: Nabla — docs.nabla.fi (Arbitrum One); BrownFi — адаптер DefiLlama
  dimension-adapters (dexs/brownfi, dexs/brownfi-v3), Sourcify exact_match.
Ошибки: код выхода 0; сбой вызова пишется в запись как {"error"}.
"""

import argparse
import json

import newfam_rec as r

NABLA = {"portal": "0xcB94Eee869a2041F3B44da423F78134aFb6b676B"}
BROWNFI = {"v2": "0xD05395a6b6542020FBD38D31fe1377130b35592E", "v3": "0xe49805412EDFDF4C458B297e7C1534588Fa3F1F0"}
QUOTE = "quoteSwapExactTokensForTokens(uint256,address[],address[],uint256[])"  # подпись развёрнутого Portal (0x20995e88)


def addrs(res):
    """Список адресов из ответа address[] (или пусто при ошибке)."""
    h = res.get("result")
    if not h:
        return []
    n = r.word(h, 1)
    return [r.adr(h, 2 + i) for i in range(n)]


def stamp(node, b):
    """Время блока b."""
    return int(node.ok("eth_getBlockByNumber", [hex(b), False])["timestamp"], 16)


def nabla(node, a, tag, blocks):
    """Запись Nabla (см. шапку)."""
    p = a.portal or NABLA["portal"]
    routers = addrs(r.call(node, p, "getRouters()", "", tag))
    out = {"portal_code": r.code(node, p, tag), "routers": routers, "markets": []}
    for rt in routers:
        assets = addrs(r.call(node, p, "getRouterAssets(address)", r.ad(rt), tag))
        orc = r.call(node, rt, "oracleAdapter()", "", tag)
        o = r.adr(orc["result"], 0) if "result" in orc else None
        out["markets"].append({
            "router": rt, "assets": assets, "adapter": o, "adapter_code": r.code(node, o, tag) if o else None,
            "pools": {x: r.call(node, rt, "poolByAsset(address)", r.ad(x), tag) for x in assets},
            "feeds": {x: r.call(node, o, "getPriceFeed(address)", r.ad(x), tag) for x in assets} if o else {},
            "decimals": {x: r.call(node, x, "decimals()", "", tag) for x in assets}})
    rows, cur = [], int(tag, 16)
    for i in range(blocks):
        cur = cur if i == 0 else r.wait_next(node, cur)
        t = hex(cur)
        row = {"block": cur, "time": stamp(node, cur), "publish": {}, "prices": {}, "quotes": []}
        for m in out["markets"]:
            for x, f in m["feeds"].items():
                if "result" in f:
                    row["publish"][x] = r.call(node, r.adr(f["result"], 0), "latestRoundData()", "", t)
                    row["prices"][x] = r.call(node, m["adapter"], "getAssetPrice(address)", r.ad(x), t)
            price = {x: r.word(v["result"], 0) for x, v in row["prices"].items() if "result" in v}
            for x, y in [(x, y) for x in m["assets"] for y in m["assets"] if x != y and x in price and y in price]:
                dec = m["decimals"][x]
                for amt in r.amounts(r.word(dec["result"], 0) if "result" in dec else 18, a.sizes.split(",")):
                    args = (r.w(amt) + r.w(0x80) + r.w(0xe0) + r.w(0x120) + r.w(2) + r.ad(x) + r.ad(y) + r.w(1) + r.ad(m["router"])
                            + r.w(2) + r.w(price[x]) + r.w(price[y]))
                    row["quotes"].append({"router": m["router"], "in": x, "out": y, "amount": str(amt), "answer": r.call(node, p, QUOTE, args, t)})
        rows.append(row)
    out["blocks"] = rows
    return out


def brownfi(node, a, tag, blocks):
    """Запись BrownFi V2 и V3 (см. шапку)."""
    out = {}
    for ver, fac in BROWNFI.items():
        f = {"code": r.code(node, fac, tag), "min_price_age": r.call(node, fac, "minPriceAge()", "", tag),
             "oracle": r.call(node, fac, "priceOracle()", "", tag), "pairs": []}
        o = r.adr(f["oracle"]["result"], 0) if "result" in f["oracle"] else None
        f["pyth"] = r.call(node, o, "pythContract()", "", tag) if o else None
        n = r.call(node, fac, "allPairsLength()", "", tag)
        for i in range(r.word(n["result"], 0) if "result" in n else 0):
            pr = r.call(node, fac, "allPairs(uint256)", r.w(i), tag)
            if "result" not in pr:
                continue
            pa = r.adr(pr["result"], 0)
            t0, t1 = (r.call(node, pa, s, "", tag) for s in ("token0()", "token1()"))
            toks = [r.adr(x["result"], 0) for x in (t0, t1) if "result" in x]
            f["pairs"].append({"pair": pa, "tokens": toks, "reserves": r.call(node, pa, "getReserves()", "", tag),
                               "feeds": {x: r.call(node, fac, "priceFeedIds(address)", r.ad(x), tag) for x in toks}})
        out[ver] = f
    rows, cur = [], int(tag, 16)
    for i in range(blocks):
        cur = cur if i == 0 else r.wait_next(node, cur)
        row = {"block": cur, "time": stamp(node, cur), "publish": {}}
        for ver, f in out.items():
            py = r.adr(f["pyth"]["result"], 0) if f["pyth"] and "result" in f["pyth"] else None
            for p in f["pairs"]:
                for x, fd in p["feeds"].items():
                    if py and "result" in fd:
                        row["publish"][f"{ver}:{x}"] = r.call(node, py, "getPriceUnsafe(bytes32)", fd["result"][2:], hex(cur))
        rows.append(row)
    out["blocks"] = rows
    return out


def main():
    ap = argparse.ArgumentParser(description="Запись оракульных AMM (решение 585 ч. 4, R3)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--which", choices=["nabla", "brownfi"], required=True)
    ap.add_argument("--rps", type=float, default=20.0)
    ap.add_argument("--portal")
    ap.add_argument("--sizes", default="0.001,0.01,0.1,1,10,100,1000,10000")
    ap.add_argument("--blocks", type=int, default=20)
    a = ap.parse_args()
    node = r.ReadNode(a.rpc, a.rps)
    d = r.out_dir("oracle_amm")
    b = r.head(node)
    rec = nabla(node, a, hex(b), a.blocks) if a.which == "nabla" else brownfi(node, a, hex(b), a.blocks)
    r.save(d, a.which + ".json", rec)
    node_log = node.log
    r.save(d, f"raw_rpc_{a.which}.json", node_log)
    r.save(d, f"meta_{a.which}.json", {"block": b, "requests": node.n, "args": json.loads(json.dumps(vars(a)))})
    print(f"записано: {d}/{a.which}.json", flush=True)


if __name__ == "__main__":
    main()
