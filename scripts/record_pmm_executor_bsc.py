"""Запись исполнения PmmExecutor на живом блоке BSC через eth_simulateV1 (решение 511).

Что делает: на одном каноническом блоке BSC размещает PmmExecutor кодом создания из карточки (тот же CREATE, что
отправит кошелёк Тиграна), проверяет его runtime, затем от тестового адреса (подменён только нативный баланс BNB)
оборачивает BNB в WBNB и проводит через модуль по рынку: WBNB → USDT и обратно USDT → WBNB для ElfomoFi и LunarBase,
плюс отказы (чужой рынок, чужая монета, истёкший срок, минимум выше котировки, повтор). Пишет
tests/data/bsc_pmm_2026-12-07/pmm_executor_bsc.json — его проверяет tests/bsc_pmm_executor.rs.
Кто вызывает: GitHub Actions (задание pmm-bsc-record). От чего зависит: публичный узел BSC с eth_simulateV1,
scripts/pmm_executor_card.py, config/pmm_bsc.json. Только чтение, без ключей.
"""
import json
import sys
from pathlib import Path

import requests
from eth_abi import encode
from eth_utils import keccak

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pmm_executor_card import card  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/data/bsc_pmm_2026-12-07/pmm_executor_bsc.json"
OWNER = "0x" + keccak(text="Arbitraj BSC PmmExecutor record 2026-12-07")[-20:].hex()
ORDER = ("execute(address,address,address,uint256,uint256,uint256)",
         ["address", "address", "address", "uint256", "uint256", "uint256"])


def rpc(url, method, params):
    """Один запрос JSON-RPC. Возвращает result. Ошибки: RuntimeError с ответом узла."""
    body = requests.post(url, json=dict(jsonrpc="2.0", id=1, method=method, params=params), timeout=60).json()
    if "error" in body:
        raise RuntimeError(f"{method}: {body['error']}")
    return body["result"]


def data(sig, types=(), args=()):
    return "0x" + (keccak(text=sig)[:4] + encode(list(types), list(args))).hex()


def create_address(sender, nonce):
    """Адрес CREATE: keccak(rlp([sender, nonce]))[12:]; nonce < 2**64."""
    n = nonce.to_bytes((nonce.bit_length() + 7) // 8, "big") if nonce else b""
    item = n if len(n) == 1 and n[0] < 0x80 else bytes([0x80 + len(n)]) + n
    body = bytes([0x94]) + bytes.fromhex(sender[2:]) + item
    return "0x" + keccak(bytes([0xC0 + len(body)]) + body)[-20:].hex()


def run(url, block, plan, steps):
    """Принимает шаги (имя, to|None, calldata, value). Возвращает {имя: результат}. Шаги — одной цепочкой."""
    calls = [dict({"from": OWNER, "data": d, "gas": hex(3_000_000), "value": hex(v)}, **({"to": to} if to else {}))
             for _, to, d, v in steps]
    over = {OWNER: {"balance": hex(10**21)}}
    stage, = rpc(url, "eth_simulateV1", [{"blockStateCalls": [{"stateOverrides": over, "calls": calls}],
                                          "validation": False}, block])
    return dict(zip([s[0] for s in steps], stage["calls"], strict=True))


def main(url, compiled_path):
    cfg = json.loads((ROOT / "config/pmm_bsc.json").read_text("utf8"))
    plan = card(json.loads(Path(compiled_path).read_bytes()), cfg, check=False)  # сверку делает tests/bsc_pmm_executor.rs
    if int(rpc(url, "eth_chainId", []), 16) != cfg["chain_id"]:
        raise ValueError("узел другой сети")
    head = rpc(url, "eth_getBlockByNumber", ["latest", False])
    block = {"blockHash": head["hash"]}
    nonce = int(rpc(url, "eth_getTransactionCount", [OWNER, block]), 16)
    module = create_address(OWNER, nonce)
    usdt, wbnb = plan["counter"], plan["wrapped"]
    deadline = int(head["timestamp"], 16) + 300
    bal = lambda token, who: (f"{token}:{who}", token, data("balanceOf(address)", ["address"], [who]), 0)
    approve = lambda token, n: data("approve(address,uint256)", ["address", "uint256"], [module, n])
    amount = 10**17
    prefix = [("create", None, plan["data"], 0), ("wrap", wbnb, data("deposit()"), 10**18)]
    record = dict(chain_id=cfg["chain_id"], block=dict(number=int(head["number"], 16), hash=head["hash"]),
                  endpoint=url, owner=OWNER, module=module, runtime_keccak=plan["runtimeKeccak"],
                  creation_sha256=plan["creationSha256"], compiler=plan["compiler"], bindings=plan["bindings"],
                  runtime=plan["runtime"], markets={})
    first = run(url, block, plan, prefix + [("code_probe", module, data("quoteLunar(address,address,uint256)",
                ["address"] * 2 + ["uint256"], [wbnb, usdt, amount]), 0)])
    if first["create"]["status"] != "0x1":
        raise ValueError(f"CREATE откатился: {first['create']}")
    for name, market, quote_sig in (("elfomofi", plan["elfomo"], "getAmountOut"), ("lunarbase", plan["lunar"], "quoteLunar")):
        q = lambda a, b, n: data(quote_sig + "(address,address,uint256)", ["address"] * 2 + ["uint256"], [a, b, n])
        order = lambda m, a, b, n, low, end: data(ORDER[0], ORDER[1], [m, a, b, n, low, end])
        steps = prefix + [("approve_in", wbnb, approve(wbnb, amount), 0), ("quote_sell", module, q(wbnb, usdt, amount), 0)]
        got = run(url, block, plan, steps)
        sell = int(got["quote_sell"]["returnData"], 16)
        if got["quote_sell"]["status"] != "0x1" or not sell:
            # Нет котировки — записываем факт: ответы самого рынка на тот же объём (обе стороны, плательщик — модуль и
            # кошелёк), без исполнения. Проверка записи — tests/bsc_pmm_executor.rs.
            probe = [(f"{who}:{a[:6]}>{b[:6]}:{n}", market if who == "market" else module,
                      data(("getAmountOut" if name == "elfomofi" else "quoteExactIn") + "(address,address,uint256)",
                           ["address"] * 2 + ["uint256"], [a, b, n]) if who == "market" else q(a, b, n), 0)
                     for who in ("market", "module") for a, b, n in ((wbnb, usdt, amount), (usdt, wbnb, 10**20))]
            if name == "lunarbase":
                probe = [p for p in probe if p[0].startswith("module")]
            else:
                # ElfomoFi: все монеты getSupportedPairs против встречной, оба направления, два объёма.
                probe += [(f"market:{a}>{b}:{n}", market, data("getAmountOut(address,address,uint256)",
                           ["address"] * 2 + ["uint256"], [a, b, n]), 0)
                          for base in plan["bases"] for a, b, ns in ((base, usdt, (10**15, 10**18)), (usdt, base, (10**18, 10**20)))
                          for n in ns]
            seen = {}
            for i in range(0, len(probe), 16):  # предел газа блока на одну симуляцию
                seen.update(run(url, block, plan, prefix + probe[i:i + 16]))
            record["markets"][name] = dict(market=market, zero_quote={k: dict(status=v["status"], returnData=v["returnData"],
                                           error=v.get("error")) for k, v in seen.items()})
            continue
        steps += [bal(wbnb, OWNER), bal(usdt, OWNER),
                  ("wrong_market", module, order(wbnb, wbnb, usdt, amount, sell, deadline), 0),
                  ("wrong_token", module, order(market, wbnb, wbnb, amount, sell, deadline), 0),
                  ("expired", module, order(market, wbnb, usdt, amount, sell, 0), 0),
                  ("above", module, order(market, wbnb, usdt, amount, sell + 1, deadline), 0),
                  ("sell", module, order(market, wbnb, usdt, amount, sell, deadline), 0),
                  ("repeat", module, order(market, wbnb, usdt, amount, sell, deadline), 0),
                  ("sold_wbnb", wbnb, data("balanceOf(address)", ["address"], [OWNER]), 0),
                  ("sold_usdt", usdt, data("balanceOf(address)", ["address"], [OWNER]), 0),
                  ("approve_back", usdt, approve(usdt, sell), 0), ("quote_buy", module, q(usdt, wbnb, sell), 0)]
        got = run(url, block, plan, steps)
        buy = int(got["quote_buy"]["returnData"], 16)
        if got["quote_buy"]["status"] != "0x1" or not buy:
            raise ValueError(f"{name}: нет котировки покупки {got['quote_buy']}")
        steps += [("buy", module, order(market, usdt, wbnb, sell, buy, deadline), 0),
                  ("bought_wbnb", wbnb, data("balanceOf(address)", ["address"], [OWNER]), 0),
                  ("bought_usdt", usdt, data("balanceOf(address)", ["address"], [OWNER]), 0),
                  ("module_wbnb", wbnb, data("balanceOf(address)", ["address"], [module]), 0),
                  ("module_usdt", usdt, data("balanceOf(address)", ["address"], [module]), 0),
                  ("module_allow_wbnb", wbnb, data("allowance(address,address)", ["address"] * 2, [module, market]), 0),
                  ("module_allow_usdt", usdt, data("allowance(address,address)", ["address"] * 2, [module, market]), 0)]
        got = run(url, block, plan, steps)
        record["markets"][name] = dict(market=market, amount=str(amount), sell_quote=str(sell), buy_quote=str(buy),
                                       calls=[dict(name=s[0], to=s[1], data=s[2], value=str(s[3])) for s in steps],
                                       results={k: dict(status=v["status"], returnData=v["returnData"],
                                                        gasUsed=v["gasUsed"], error=v.get("error"),
                                                        logs=len(v.get("logs", []))) for k, v in got.items()})
    OUT.write_text(json.dumps(record, indent=1, ensure_ascii=False) + "\n", encoding="utf8")
    print(OUT, {k: ("zero_quote" in v) for k, v in record["markets"].items()})


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
