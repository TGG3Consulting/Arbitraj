"""Решение 596 (R-E): WooFi шагом WOO исполнителя — eth_simulateV1 на публичном узле, только чтение, один блок.

Запуск: python3 scripts/record_woo_chain.py --rpc URL --version v5|v6|v7 --out FILE [--pool 0x..] [--helper 0x..]
Пишет те же поля, что woofi_base.json (record_woo_base.py): по одной паре токенов справочника IntegrationHelper с каждой
стороны два размера; вызовы approve, query, балансы до, execute с минимумом + 1 (обязан откатиться), execute с точным
минимумом, балансы после, остатки исполнителя. Код исполнителя и балансы отправителя — подмена состояния; токены, пул и
оракул — из сети. Все ответы узла по порядку — в raw. Предел запросов — --max-calls.
"""
import argparse
import hashlib
import json
import pathlib
import time
import urllib.request

from eth_abi import decode, encode
from eth_utils import keccak

ROOT = pathlib.Path(__file__).resolve().parents[1]
OUT = ROOT / "contracts/out"
DOC = "https://learn.woo.org/woofi-docs/woofi-dev-docs/references/readme"
SLOT = "0x" + (int.from_bytes(keccak(text="eip1967.proxy.implementation"), "big") - 1).to_bytes(32, "big").hex()
OZ5 = int("52c63247e1f47db19d5ce0460030c497f067ca4cebf71ba98eeadabe20bace00", 16)
STEP = "(uint8,address,address,address,uint16,bytes)"
EXEC = "0x" + "e5" * 20
PARTS = ["0x" + "e6" * 20, "0x" + "e7" * 20]  # движок (v6, v7) и модуль (v7): слоты 2 и 3 фронта
SENDER = "0x" + "a1" * 20
WNATIVE = {56: "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c", 8453: "0x4200000000000000000000000000000000000006",
           42161: "0x82af49447d8a07e3bd95bd0d56f35241523fbab1"}


def word(n):
    return "0x" + n.to_bytes(32, "big").hex()


def data(sig, args=()):
    types = split(sig[sig.index("(") + 1:-1])
    return "0x" + (keccak(text=sig)[:4] + encode(types, list(args))).hex()


def split(s):
    out, depth, cur = [], 0, ""
    for ch in s:
        if ch == "," and depth == 0:
            out.append(cur)
            cur = ""
            continue
        depth += (ch == "(") - (ch == ")")
        cur += ch
    return out + [cur] if cur else out


class Node:
    def __init__(self, url, cap):
        self.url, self.cap, self.raw = url, cap, []

    def call(self, method, params):
        if len(self.raw) >= self.cap:
            raise SystemExit("предел запросов исчерпан")
        body = json.dumps(dict(jsonrpc="2.0", id=1, method=method, params=params)).encode()
        req = urllib.request.Request(self.url, body, {"content-type": "application/json", "user-agent": "rpc-client"})
        with urllib.request.urlopen(req, timeout=40) as r:
            got = json.load(r)
        self.raw.append(dict(method=method, params=params, response=got))
        time.sleep(0.25)
        if "result" not in got:
            raise ValueError(f"{method}: {got.get('error')}")
        return got["result"]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--rpc", required=True)
    a.add_argument("--version", required=True, choices=["v5", "v6", "v7"])
    a.add_argument("--out", required=True)
    a.add_argument("--pool", default="0x5520385bfcf07ec87c4c53a7d8d65595dff69fa4")
    a.add_argument("--helper", default="0xc4e9b633685461e7b7a807d12a246c81f96f31b8")
    a.add_argument("--max-calls", type=int, default=150)
    o = a.parse_args()
    n = Node(o.rpc, o.max_calls)
    chain = int(n.call("eth_chainId", []), 16)
    head = n.call("eth_getBlockByNumber", [hex(int(n.call("eth_blockNumber", []), 16) - 2), False])
    at = dict(blockHash=head["hash"], requireCanonical=True)

    def view(to, sig, args, outs, over=None):
        got = n.call("eth_call", [dict(to=to, data=data(sig, args)), at] + ([over] if over else []))
        return decode(outs, bytes.fromhex(got[2:]))

    raw_slot = n.call("eth_getStorageAt", [o.pool, SLOT, at])
    implementation = "0x" + raw_slot[-40:]
    oracle, = view(o.pool, "wooracle()", [], ["address"])
    quote, = view(o.pool, "quoteToken()", [], ["address"])
    paused, = view(o.pool, "paused()", [], ["bool"])
    if paused:
        raise SystemExit("пауза WooPP")
    _, tokens = view(o.helper, "getSupportTokens()", [], ["address", "address[]"])

    def slot_of(token):
        """Слот баланса отправителя: перебор мест mapping, проверка — balanceOf с подменой."""
        want = 1 << 100
        for base in [0, 1, 2, 3, 9, 51, OZ5] + list(range(4, 9)):
            key = "0x" + keccak(encode(["address", "uint256"], [SENDER, base])).hex()
            try:
                got, = view(token, "balanceOf(address)", [SENDER], ["uint256"], {token: {"stateDiff": {key: word(want)}}})
            except ValueError:
                continue
            if got == want:
                return key
        return None

    live = []
    for t in tokens:
        price, spread, coeff, feasible = view(oracle, "state(address)", [t], ["uint128", "uint64", "uint64", "bool"])
        dec, = view(t, "decimals()", [], ["uint8"])
        if price and feasible and t.lower() != quote.lower():
            live.append(dict(token=t.lower(), price=str(price), spread=str(spread), coeff=str(coeff), feasible=True,
                             decimals=dec))
    quote_dec, = view(quote, "decimals()", [], ["uint8"])
    q_slot = slot_of(quote)
    markets = []
    for m in live:
        m["slot"] = slot_of(m["token"])
        if m["slot"]:
            markets.append(m)
        if len(markets) == 2:
            break
    if not markets or not q_slot:
        raise SystemExit("нет пары со слотом баланса")

    split6 = ["ArbExecutor.bin-runtime", "ArbExecutorV6Engine.bin-runtime"]
    names = {"v5": split6[:1], "v6": ["v6/" + f for f in split6],
             "v7": ["v7/" + f for f in [*split6, "ArbExecutorV7Native.bin-runtime"]]}
    files = [(f, (OUT / f).read_text()) for f in names[o.version]]
    slots = {word(0): word(int(SENDER, 16)), word(1): word(int(WNATIVE[chain], 16))}
    code = {EXEC: {"code": "0x" + files[0][1].strip().removeprefix("0x"), "stateDiff": slots}}
    for i, (_, text) in enumerate(files[1:]):
        slots[word(2 + i)] = word(int(PARTS[i], 16))
        code[PARTS[i]] = {"code": "0x" + text.strip().removeprefix("0x")}
    if any(n.call("eth_getCode", [a, at]) != "0x" for a in [EXEC, *PARTS]):
        raise SystemExit("адрес виртуального исполнителя занят")
    deadline = int(head["timestamp"], 16) + 300

    def run(source, target, key, dx, expected):
        def execute(minimum):
            sig = "execute(address,uint256,address,uint256,uint256," + STEP + "[])"
            return data(sig, [source, dx, target, minimum, deadline, [(6, o.pool, source, target, 10000, b"")]])
        bal = lambda who: data("balanceOf(address)", [who])
        steps = [("approve", source, data("approve(address,uint256)", [EXEC, dx])),
                 ("quote", o.pool, data("query(address,address,uint256)", [source, target, dx])),
                 ("in_before", source, bal(SENDER)), ("out_before", target, bal(SENDER))]
        if expected is not None:
            steps.append(("above", EXEC, execute(expected + 1)))
        steps += [("exact", EXEC, execute(expected or 0)), ("in_after", source, bal(SENDER)),
                  ("out_after", target, bal(SENDER)), ("executor_in", source, bal(EXEC)),
                  ("executor_out", target, bal(EXEC))]
        calls = [{"from": SENDER, "to": to, "data": d} for _, to, d in steps]
        over = dict(code)
        over[source] = {"stateDiff": {key: word(dx * 3)}}
        block, = n.call("eth_simulateV1", [{"blockStateCalls": [{"calls": calls, "stateOverrides": over}],
                                            "validation": False}, at])
        if block["parentHash"] != at["blockHash"]:
            raise ValueError("иной блок симуляции")
        rows = {name: row for (name, _, _), row in zip(steps, block["calls"], strict=True)}
        for name, row in rows.items():
            if row["status"] != ("0x0" if name == "above" else "0x1"):
                raise ValueError(f"{source} {dx} {name} expected={expected}: {row.get('error')} " + str({k: r["returnData"][-20:] + "/" + r["status"] for k, r in rows.items()}))
        v = {k: int(r["returnData"], 16) for k, r in rows.items() if k != "above"}
        if (v["in_before"] - v["in_after"] != dx or v["out_after"] - v["out_before"] != v["exact"]
                or v["exact"] != v["quote"] or not v["quote"] or v["executor_in"] or v["executor_out"]):
            raise ValueError("расхождение квотера, списания, выплаты или остатков")
        return v["quote"], dict(source=source, target=target, input=str(dx), received=str(v["exact"]), sender=SENDER,
                                parent_hash=block["parentHash"], calls=calls, results=rows)

    cases = []
    for m in markets:
        # Размер стороны токена — на ту же сумму котируемой по цене оракула (8 знаков).
        unit = lambda usd: usd * 10**8 * 10**m["decimals"] // int(m["price"])
        for usd in (5, 100):
            for source, target, key, dx in [(m["token"], quote.lower(), m["slot"], unit(usd)),
                                            (quote.lower(), m["token"], q_slot, usd * 10**quote_dec)]:
                expected, _ = run(source, target, key, dx, None)
                cases.append(run(source, target, key, dx, expected)[1])
    sha = lambda s: hashlib.sha256(s.encode()).hexdigest()
    runtime = [dict(file="contracts/out/" + f, sha256=sha(t)) for f, t in files]
    out = pathlib.Path(o.out)
    out.write_text(json.dumps(dict(source=DOC, chain_id=chain, executor_version=o.version, selector=at,
        block=int(head["number"], 16), endpoint=o.rpc, woo=o.pool, helper=o.helper, oracle=oracle, quote=quote.lower(),
        implementation=implementation, implementation_slot=SLOT, raw_slot=raw_slot, paused=paused, markets=markets,
        executor=EXEC, runtime_file=runtime[0]["file"], runtime_file_sha256=runtime[0]["sha256"], runtime=runtime,
        deadline=deadline, cases=cases), ensure_ascii=False, separators=(",", ":")) + "\n")
    # Код исполнителя в ответах не повторяется: в запросах симуляции заменён его SHA-256.
    text = json.dumps(n.raw, ensure_ascii=False, separators=(",", ":"))
    for _, t in files:
        text = text.replace(t.strip().removeprefix("0x"), "sha256:" + sha(t))
    out.with_suffix(".raw.json").write_text(text + "\n")
    print(out.name, "chain", chain, "block", int(head["number"], 16), "cases", len(cases), "calls", len(n.raw))


if __name__ == "__main__":
    main()
