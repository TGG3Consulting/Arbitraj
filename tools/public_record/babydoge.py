"""Файл: tools/public_record/babydoge.py
Что делает: П7 — «принимает ли пара BabyDogeSwap (BSC) прямой обмен» по docs/notes/v2-fee-router-2026-12-16.md, раздел 9: три
  пары, обе стороны, комиссии f роутера, f − 1 и 3000 долей 1e-6; одна eth_simulateV1 из семи вызовов на закреплённом блоке —
  перевод входа из самой пары на адрес с подставленным кодом исполнителя (contracts/out/ArbExecutor.bin-runtime), sync, шаг V2.
  Контроль — прямой pair.swap от обычного адреса и от роутера DEX. Ещё: getReserves, token0/1, factory, код пар, transactionFee роутера, router()/feeTo() фабрики; factory()/WETH() роутера
  dex.router и адреса 0x5b88…, на который ведёт ссылка документации (T560, противоречие).
  Пишет tests/data/babydoge_direct_<дата>/{record.json, code.json.gz, README.md}.
Кто вызывает: python3 tools/public_record/babydoge.py. От чего зависит: pub.py, contracts/out/ArbExecutor.bin-runtime.
Ошибки: отказ узла — наружу; откаты вызовов — данные записи.
"""

import hashlib

import pub
from bsc_families import adr, num, sel

W = pub.word
ROUTER, FACTORY, DOC = ("0xc9a0f685f39d05d835c369036251ee3aeaaf3c47", "0x4693b62e5fc9c0a45f89d62e6300a03c85f43137",
                        "0x5b883f02ce7d7b6e54cbc5c053559bd6c78cddd6")
PAIRS = ("0xfef603d2bdc70ca9c26b96d4d04cd33f9352a9a7", "0xdb81b16d052c4553bea9d7f25691e42990b021db",
         "0x0536c8b0c3685b6e3c62a7b5c4e8b83f938f12d1")
X, O = "0x09232102ddcc1dc1f148bada70dd7be2b291713c", "0x914416a6190364faa3703b8520ad7653cfc2a18b"


def execute(pair, tin, tout, fee):
    """Вызов исполнителя V1 с одним шагом V2 (раздел 9, вызов 5). Ошибок нет."""
    words = [W(tin), W(0), W(tout), W(1), "f" * 64, W(0xC0), W(1), W(0x20), W(0), W(pair), W(tin), W(tout), W(10_000), W(0xC0),
             W(0x20), W(fee)]
    return "0x4bb8ce75" + "".join(words)


def main():
    node = pub.Rpc(56, 3.0)
    node.pin(2)
    code = "0x" + (pub.ROOT / "contracts/out/ArbExecutor.bin-runtime").read_text().strip().removeprefix("0x")
    ask = lambda to, sig, *a: node.call(to, sel(sig) + "".join(W(x) for x in a))
    doc = {"block": node.block, "executor_sha256_hex": hashlib.sha256(code[2:].encode()).hexdigest(), "pairs": [], "sims": [],
           "factory": {k: ask(FACTORY, k) for k in ("router()", "feeTo()")},
           "routers": {r: {**{k: ask(r, k) for k in ("factory()", "WETH()")}, "code_len": len(node.ok("eth_getCode", [r, node.tag])) // 2 - 1}
                       for r in (ROUTER, DOC)}}
    codes = {}
    for pair in PAIRS:
        p = {"pair": pair, **{k: ask(pair, k) for k in ("getReserves()", "token0()", "token1()", "factory()")}}
        codes[pair] = node.ok("eth_getCode", [pair, node.tag])
        t = [adr(p["token0()"]["result"]), adr(p["token1()"]["result"])]
        p["transactionFee"] = [ask(ROUTER, "transactionFee(address,address,address)", t[i], t[1 - i], 0) for i in (0, 1)]
        doc["pairs"].append(p)
        for i in (0, 1):
            f, amount = 1_000_000 - num(p["transactionFee"][i]["result"]), num(p["getReserves()"]["result"], i) // 100
            for c in dict.fromkeys(x for x in (f, f - 1, 3000) if x >= 0):
                calls = [(O, pair, "0x0902f1ac"), (pair, t[i], "0xa9059cbb" + W(X) + W(amount)), (O, pair, "0xfff6cae9"),
                         (O, pair, "0x0902f1ac"), (O, t[i], "0x70a08231" + W(X)), (O, X, execute(pair, t[i], t[1 - i], c)),
                         (O, pair, "0x0902f1ac")]
                body = {"stateOverrides": {X: {"code": code, "state": {"0x" + W(0): "0x" + W(O)}}},
                        "calls": [{"from": a, "to": b, "input": d} for a, b, d in calls]}
                got = node.ok("eth_simulateV1", [{"blockStateCalls": [body], "validation": False}, node.tag])[0]["calls"]
                doc["sims"].append({"pair": pair, "token_in": t[i], "amount": str(amount), "router_fee": f, "step_fee": c,
                                    "asked": body["calls"], "calls": got})
                print(pair[:8], i, "f", f, "c", c, [x["status"] for x in got], (got[5].get("error") or {}).get("message", "")[:80],
                      got[5]["returnData"][:200] if got[5]["status"] == "0x0" else "")
    # Контроль: тот же вход в паре, прямой pair.swap от обычного адреса и от роутера DEX — кто отправитель, решает ли пара.
    for p in doc["pairs"]:
        r = [num(p["getReserves()"]["result"], i) for i in (0, 1)]
        t0, amount = adr(p["token0()"]["result"]), r[0] // 100
        out = amount * 99 * r[1] // (100 * (r[0] + amount))  # с запасом 1 % — K проходит при любой комиссии пары
        for who in (O, ROUTER):
            swap = sel("swap(uint256,uint256,address,bytes)") + W(0) + W(out) + W(O) + W(0x80) + W(0)
            calls = [(p["pair"], t0, "0xa9059cbb" + W(O) + W(amount)), (O, p["pair"], "0xfff6cae9"),
                     (O, t0, "0xa9059cbb" + W(p["pair"]) + W(amount)), (who, p["pair"], swap)]
            body = {"calls": [{"from": a, "to": b, "input": d} for a, b, d in calls]}
            got = node.ok("eth_simulateV1", [{"blockStateCalls": [body], "validation": False}, node.tag])[0]["calls"]
            doc.setdefault("control", []).append({"pair": p["pair"], "sender": who, "asked": body["calls"], "calls": got})
            print("контроль", p["pair"][:8], "роутер" if who == ROUTER else "адрес", [x["status"] for x in got],
                  (got[3].get("error") or {}).get("message", "")[:80])
    print(doc["factory"], doc["routers"])
    pub.save(f"babydoge_direct_{pub.day(node)}", {"record.json": doc, "code.json": codes},
             "Прямой обмен в парах BabyDogeSwap (П7, решение 560)",
             [pub.source(node), "Скрипт: tools/public_record/babydoge.py; порядок вызовов — docs/notes/v2-fee-router-2026-12-16.md, раздел 9.",
              "Подмена: код исполнителя (contracts/out/ArbExecutor.bin-runtime) и его владелец по адресу " + X + "."], gz=("code.json",))


if __name__ == "__main__":
    main()
