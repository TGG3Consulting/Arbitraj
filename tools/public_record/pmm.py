"""Файл: tools/public_record/pmm.py
Что делает: П9 — PMM-пулы BSC на одном закреплённом блоке:
  dodo  — пулы DODO V2 (DVM / DPP / DSP, getDODOPoolBidirection фабрик по парам хабов) с ненулевыми резервами: то, что читает бот
          (load_dodo.rs: getPMMStateForCall, getUserFeeRate(0), _BASE_TOKEN_, _QUOTE_TOKEN_), и querySellBase / querySellQuote
          на 0,01 %, 1 % и 10 % резерва входа → tests/data/dodo_query/responses.json;
  woofi — WooPPV2: quoteToken(), wooracle(), слот реализации EIP-1967, state(монета) оракула (решение 305, п. 1), и две пары одного
          контракта подряд (T488-04): котировка второй ноги до и после обмена первой — в одной eth_simulateV1 (подмена — только
          BNB отправителя) → tests/data/woofi/pairs.json.
Кто вызывает: python3 tools/public_record/pmm.py. От чего зависит: pub.py, bsc_families.py.
Ошибки: отказ узла — наружу; пулов с резервами нет — RuntimeError.
"""

import pub
from bsc_families import BTCB, ETH, USDC, USDT, WBNB, adr, get, num, sel

W = pub.word
CAKE, BUSD = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82", "0xe9e7cea3dedca5984780bafc599bd69add087d56"
FACTORIES = {"dvm": "0x790b4a80fb1094589a3c0efc8740aa9b0c1733fb", "dpp": "0xd9cac3d964327e47399aebd8e1e6dcc4c251daae",
             "dsp": "0x0fb9815938ad069bf90e14fe6c596c514bede767"}
WOO, SLOT = "0x5520385bfcf07ec87c4c53a7d8d65595dff69fa4", "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"
WHO = "0x914416a6190364faa3703b8520ad7653cfc2a18b"


def addresses(h):
    """Адреса двух массивов address[] ответа getDODOPoolBidirection."""
    out = []
    for k in (0, 1):
        at = num(h, k) // 32
        out += [adr(h, at + 1 + i) for i in range(num(h, at))]
    return out


def dodo(node):
    hubs, rows = (WBNB, USDT, USDC, BTCB, ETH, BUSD, CAKE), []
    for kind, f in FACTORIES.items():
        seen = []
        for i, x in enumerate(hubs):
            for y in hubs[i + 1:]:
                got = get(node, f, "getDODOPoolBidirection(address,address)", x, y)
                seen += [a for a in (addresses(got) if got else [])[-6:] if a not in seen]
        taken = 0
        for a in seen:
            p = {"pool": a, "kind": kind, **{k: get(node, a, k) for k in ("getPMMStateForCall()", "_BASE_TOKEN_()", "_QUOTE_TOKEN_()")},
                 "getUserFeeRate": get(node, a, "getUserFeeRate(address)", 0), "quotes": []}
            if None in p.values() or not num(p["getPMMStateForCall()"], 2) or not num(p["getPMMStateForCall()"], 3):
                continue
            for side, k in (("base", 2), ("quote", 3)):
                fn = "querySellBase(address,uint256)" if side == "base" else "querySellQuote(address,uint256)"
                for part in (10_000, 100, 10):
                    x = num(p["getPMMStateForCall()"], k) // part
                    out = get(node, a, fn, 0, x) if x else None
                    if out:
                        p["quotes"].append({"side": side, "in": str(x), "out": out})
            if p["quotes"]:
                rows.append(p)
                taken += 1
            if taken == 4:
                break
    if not rows:
        raise RuntimeError("пулов DODO с резервами и котировками нет")
    return "dodo_query", "responses.json", {"factories": FACTORIES, "pools": rows}, "DODO V2: querySellBase / querySellQuote", "tests/bsc_dex_exact_out_fit_509.rs"


def woofi(node):
    oracle = get(node, WOO, "wooracle()")
    doc = {"pool": WOO, "quoteToken": get(node, WOO, "quoteToken()"), "wooracle": oracle,
           "implementation_slot": node.ok("eth_getStorageAt", [WOO, SLOT, node.tag]), "states": {}, "twice": []}
    for t in (WBNB, BTCB, ETH, USDC, CAKE, BUSD, "0x4691937a7508860f876c9c0a2a617e7d9e945d4b", "0x570a5d26f7765ecb712c0924e4de545b89fd43df"):
        doc["states"][t] = node.call(adr(oracle), sel("state(address)") + W(t))
    query = lambda a, b, x: {"to": WOO, "data": sel("query(address,address,uint256)") + W(a) + W(b) + W(x)}
    for usd in (1000, 20_000):
        first = num(get(node, WOO, "query(address,address,uint256)", USDT, WBNB, usd * 10 ** 18))
        got1 = num(get(node, WOO, "query(address,address,uint256)", WBNB, USDT, first))
        swap = sel("swap(address,address,uint256,uint256,address,address)")
        calls = [query(USDT, BTCB, got1), {"to": WBNB, "data": sel("deposit()"), "value": hex(first)},
                 {"to": WBNB, "data": sel("transfer(address,uint256)") + W(WOO) + W(first)},
                 {"to": WOO, "data": swap + W(WBNB) + W(USDT) + W(first) + W(1) + W(WHO) + W(0)}, query(USDT, BTCB, got1),
                 {"to": USDT, "data": sel("transfer(address,uint256)") + W(WOO) + W(got1)},
                 {"to": WOO, "data": swap + W(USDT) + W(BTCB) + W(got1) + W(1) + W(WHO) + W(0)}]
        body = {"stateOverrides": {WHO: {"balance": hex(10 ** 24)}}, "calls": [{"from": WHO, "input": c.pop("data"), **c} for c in calls]}
        res = node.ok("eth_simulateV1", [{"blockStateCalls": [body], "validation": False}, node.tag])[0]["calls"]
        for c in res:
            c.pop("logs", None)
        doc["twice"].append({"usd": usd, "first_in": str(first), "first_quote": str(got1), "asked": body["calls"], "calls": res})
        print(usd, [c["status"] for c in res], got1, [int(res[i]["returnData"] or "0x0", 16) for i in (0, 3, 4, 6) if res[i]["status"] == "0x1"],
              [c.get("error") for c in res if c.get("error")][:1])
    return "woofi", "pairs.json", doc, "WooFi WooPPV2: чтения пар и две пары подряд", "tests/bsc_dex_woofi_pairs_record.rs"


def main():
    for f in (dodo, woofi):
        node = pub.Rpc(56, 4.0)
        b = node.pin()
        folder, file, doc, title, test = f(node)
        docs = {file: {"block": b["number"], "blockHash": b["hash"], "timestamp": b["timestamp"], **doc}}
        facts = [pub.source(node), "Скрипт: tools/public_record/pmm.py.", f"Тест: {test}."]
        pub.save(folder, docs, f"{title} (П9)", facts, readme="README_pairs.md" if folder == "woofi" else "README.md")
        if f is dodo:
            print([(p["kind"], p["pool"][:8], len(p["quotes"]), num(p["getPMMStateForCall()"], 6)) for p in doc["pools"]])


if __name__ == "__main__":
    main()
