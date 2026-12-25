"""Сверка новой реализации LunarBase с адаптером на живом состоянии сети (решение 628).

Что делает: на одном блоке читает прокси, слот EIP-1967, код реализации и взгляды пула; сверяет настоящие обмены
(SwapExecuted) с котировкой на состоянии до них; гоняет одно состояние через прежнюю и новую реализацию при разных
чаевых; проводит обе стороны через модуль PmmExecutor с отказами и чёрным списком получателей. Любое расхождение —
ошибка, запись не пишется. Пишет DATA/<сеть>.json (папка смены; решение 628 — lunarbase_2026-12-24, его тест — tests/lunarbase_impl_628.rs).
Кто вызывает: человек, когда площадка закрылась со словами «владелец сменил реализацию»:
  python scripts/record_lunarbase_impl.py bsc|base <узел> <прежняя реализация> <сборка BasePmmExecutor.json — для base>, вслед — _tip.py и _rules.py.
От чего зависит: публичный узел с eth_simulateV1, config/{pmm_bsc,first_run_dex}.json, ui/src/assets/pmm-bsc.json,
contracts/build-hanji.mjs. Только чтение, без ключей.
"""
import json
import sys
import time
from pathlib import Path

import requests
from eth_abi import decode, encode
from eth_utils import keccak

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "tests/data/lunarbase_2026-12-25"
SLOT = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"
ZERO = "0x" + "00" * 20
WALLET, MODULE, SECOND = ("0x" + keccak(text=f"Arbitraj LunarBase {n} 628")[-20:].hex() for n in ("wallet", "module", "second"))
SWAP, UPGRADED = ("0x" + keccak(text=t).hex() for t in ("SwapExecuted(address,bool,uint256,uint256,uint256)", "Upgraded(address)"))
QUOTE = ("quoteExactIn(address,address,uint256)", ["address", "address", "uint256"])
ORDER = ("execute(address,address,address,uint256,uint256,uint256)", ["address"] * 3 + ["uint256"] * 3)
VIEWS = ["X()", "Y()", "state()", "getXReserve()", "getYReserve()", "isFresh()", "paused()", "blockDelay()",
         "blacklistFeeMultiplier()", "maxPunishmentX24()", "owner()"]
TIPS = {56: [0, 5 * 10**7, 10**8, 10**8 + 1, 10**9], 8453: [0, 10**6, 8_700_000, 8_700_001, 5 * 10**7]}
AMOUNTS = {56: [10**16, 10**17], 8453: [10**15, 10**16]}
LARGE = {56: 2 * 10**19, 8453: 4 * 10**18}
PER_SIDE, WINDOW, SPAN = 12, 8500, 1700


def data(sig, types=(), args=()):
    return "0x" + (keccak(text=sig)[:4] + encode(list(types), list(args))).hex()


def digest(code):
    return dict(bytes=len(code) // 2 - 1, keccak256="0x" + keccak(hexstr=code).hex())


class Chain:
    """Узел сети и роли профиля. Ошибки: RuntimeError с ответом узла, ValueError при расхождении."""

    def __init__(self, name, url):
        self.url = url
        if name == "bsc":
            cfg = json.loads((ROOT / "config/pmm_bsc.json").read_text("utf8"))
            self.id, p = cfg["chain_id"], cfg["profiles"]["lunarbase-bsc"]
        else:
            rows = json.loads((ROOT / "config/first_run_dex.json").read_text("utf8"))
            rows = rows if isinstance(rows, list) else next(v for v in rows.values() if isinstance(v, list))
            self.id, p = 8453, next(r for r in rows if r["id"] == "lunarbase" and r["chain_id"] == 8453)["settings"]
        self.pool, self.counter, self.wrapped = p["dex.pmm_pool"], p["dex.pmm_counter"], p["dex.pmm_base_tokens"][0]
        self.proxy_hash, self.modules = p["dex.pmm_runtime_hashes"][0], p["dex.module_runtime_hashes"]
        if int(self.rpc("eth_chainId"), 16) != self.id:
            raise ValueError("узел другой сети")

    def rpc(self, method, *params):
        for pause in (1, 3, 9, 0):  # общий узел временами отвечает не JSON — ограничение частоты
            answer = requests.post(self.url, json=dict(jsonrpc="2.0", id=1, method=method, params=params), timeout=60)
            if answer.headers.get("content-type", "").startswith("application/json") or not pause:
                break
            time.sleep(pause)
        body = answer.json()
        if "error" in body:
            raise RuntimeError(f"{method}: {body['error']}")
        return body["result"]

    def run(self, at, steps, tip=0, base=None, over=None):
        """Шаги (имя, от, кому|None, данные, сумма) одной цепочкой. Возвращает {имя: {status, returnData, error}}."""
        base = int(self.rpc("eth_getBlockByHash", at["blockHash"], False)["baseFeePerGas"], 16) if base is None else base
        calls = [dict({"from": f, "data": d, "value": hex(v), "gas": hex(3_000_000), "maxFeePerGas": hex(base + tip),
                       "maxPriorityFeePerGas": hex(tip)}, **({"to": to} if to else {})) for _, f, to, d, v in steps]
        state = {f: {"balance": hex(10**24)} for _, f, _, _, _ in steps} | (over or {})
        stage, = self.rpc("eth_simulateV1", {"validation": False, "blockStateCalls": [{"stateOverrides": state,
                          "blockOverrides": {"baseFeePerGas": hex(base)}, "calls": calls}]}, at)
        return {s[0]: dict(status=c["status"], returnData=c["returnData"], error=(c.get("error") or {}).get("data"))
                for s, c in zip(steps, stage["calls"], strict=True)}

    def quote(self, name, who, x_to_y, amount):
        pair = (ZERO, self.counter) if x_to_y else (self.counter, ZERO)
        return (name, who, self.pool, data(*QUOTE, [*pair, amount]), 0)


def num(row):
    if row["status"] != "0x1":
        raise ValueError(f"вызов откатился: {row}")
    return int(row["returnData"], 16)


def real_swaps(c, head, multiplier):
    """Настоящие обмены на состоянии до них (чаевые — как у транзакции). Берутся те, до которых в том же блоке пул не
    трогали. Сходится, если выплату до единицы даёт котировка участника транзакции (by = caller: пул берёт комиссию по
    msg.sender) или, когда вызывающий в журналах не виден, котировка постороннего равна dy + fee − множитель × fee с
    округлением не больше множителя (by = outsider)."""
    logs = []
    for a in range(head - WINDOW, head, SPAN):
        logs += c.rpc("eth_getLogs", {"address": c.pool, "fromBlock": hex(a), "toBlock": hex(min(a + SPAN - 1, head))})
    since = max((int(x["blockNumber"], 16) for x in logs if x["topics"][0] == UPGRADED), default=0)  # раньше — прежний код
    out, count = [], {True: 0, False: 0}
    for i in range(len(logs) - 1, -1, -1):
        x = logs[i]
        if x["topics"][0] != SWAP or int(x["blockNumber"], 16) <= since:
            continue
        _, side, dx, dy, fee = decode(["address", "bool"] + ["uint256"] * 3, bytes.fromhex(x["data"][2:]))
        same = [l for l in logs if l["blockNumber"] == x["blockNumber"] and int(l["logIndex"], 16) < int(x["logIndex"], 16)]
        first = all(l["transactionHash"] == x["transactionHash"] and l["topics"][0] != SWAP for l in same)
        if count[side] >= PER_SIDE or not first:
            continue
        n = int(x["blockNumber"], 16)
        block = c.rpc("eth_getBlockByNumber", hex(n), False)
        tx = c.rpc("eth_getTransactionByHash", x["transactionHash"])
        base = int(block["baseFeePerGas"], 16)
        tip = int(tx["gasPrice"], 16) - base
        spent, paid = (dx, dy) if side else (dy, dx)
        seen = c.rpc("eth_getTransactionReceipt", x["transactionHash"])
        words = [l["address"] for l in seen["logs"]] + [w for l in seen["logs"] for w in l["topics"][1:]]
        words += ["0x" + l["data"][i:i + 64] for l in seen["logs"] for i in range(2, min(len(l["data"]), 322) - 63, 64)]
        party = [tx["to"], tx["from"]] + ["0x" + w[-40:] for w in words if len(w) == 42 or w[2:26] == "0" * 24]
        party = [WALLET] + [a for a in dict.fromkeys(party) if int(a, 16) >> 96 and a != c.pool][:30]
        rows = c.run({"blockHash": block["parentHash"]}, [c.quote(a, a, side, spent) for a in party], tip, base)
        got = num(rows[WALLET])
        caller = next((a for a in party if rows[a]["status"] == "0x1" and num(rows[a]) == paid), None)
        near = 0 <= got - max(paid + fee - multiplier * fee, 0) + multiplier <= 2 * multiplier
        out.append(dict(block=n, tx=x["transactionHash"], x_to_y=side, amount_in=str(spent), amount_out=str(paid),
                        fee=str(fee), tip_wei=str(tip), outsider_quote=str(got), caller=caller,
                        by="caller" if caller else "outsider" if near else None))
        count[side] += 1
    return out


def native_swap(c, name, amount, to):
    return (name, WALLET, c.pool, data("swapExactInNative(address,address,uint256,uint256)", ["address", "address", "uint256", "uint256"],
                                       [c.counter, to, 1, 2**48]), amount)


def both_ways(c, at, base, tip, amount, impl):
    """Прямые обмены через пул с подменой слота реализации: WALLET продаёт X и сразу повторяет в том же блоке, выручку
    отдаёт SECOND, тот меняет её обратно. Возвращает {обмен: {quote, paid (None — откат), error}}; third — ошибка
    обмена с выплатой на чужой обычный кошелёк (None — выполнен)."""
    over = {c.pool: {"stateDiff": {SLOT: "0x" + impl[2:].rjust(64, "0")}}}
    steps = [c.quote("quote_sell", WALLET, True, amount), native_swap(c, "sell", amount, WALLET),
             c.quote("quote_again", WALLET, True, amount), native_swap(c, "again", amount, WALLET)]
    got = c.run(at, steps, tip, base, over)
    if got["sell"]["status"] == "0x1":
        back, pair = num(got["sell"]), ["address", "uint256"]
        steps += [("give", WALLET, c.counter, data("transfer(address,uint256)", pair, [SECOND, back]), 0),
                  ("approve", SECOND, c.counter, data("approve(address,uint256)", pair, [c.pool, back]), 0),
                  c.quote("quote_buy", SECOND, False, back),
                  ("buy", SECOND, c.pool, data("swapExactIn((address,address,address,uint256,uint256,uint256))",
                   ["(address,address,address,uint256,uint256,uint256)"], [(c.counter, ZERO, SECOND, back, 1, 2**48)]), 0)]
        got = c.run(at, steps, tip, base, over)
    row = lambda k: dict(quote=str(num(got["quote_" + k])), error=got[k]["error"],
                         paid=str(num(got[k])) if got[k]["status"] == "0x1" else None)
    third = c.run(at, [native_swap(c, "third", amount, SECOND)], tip, base, over)["third"]["error"]
    return {k: row(k) for k in ("sell", "again", "buy") if k in got} | {"third": third}


def agrees(row):
    """Котировка > 0 — выплата ровно она; котировка 0 — обмен откатывается (для адаптера — нет маршрута)."""
    return all(r["paid"] == r["quote"] if r["quote"] != "0" else r["paid"] is None for k, r in row.items() if k != "third")


if __name__ == "__main__":
    from record_lunarbase_module import through_module  # noqa: E402  (вторая половина записи — отдельным файлом)
    net, url, old = sys.argv[1:4]
    c = Chain(net, url)
    while True:  # цена площадки живёт blockDelay блоков от обновления — запись снимается на свежей
        head = c.rpc("eth_getBlockByNumber", "latest", False)
        fresh, state = (c.rpc("eth_call", {"to": c.pool, "data": data(v)}, {"blockHash": head["hash"]}) for v in ("isFresh()", "state()"))
        if int(fresh, 16) and int(head["number"], 16) - int(state[-64:], 16) < 5:
            break
        time.sleep(2)
    at, base = {"blockHash": head["hash"]}, int(head["baseFeePerGas"], 16)
    impl = "0x" + c.rpc("eth_getStorageAt", c.pool, SLOT, at)[-40:]
    proxy = digest(c.rpc("eth_getCode", c.pool, at))
    if proxy["keccak256"] != c.proxy_hash:
        raise ValueError("код прокси изменился")
    views = {v: c.rpc("eth_call", {"to": c.pool, "data": data(v)}, at) for v in VIEWS}
    record = dict(chain_id=c.id, endpoint=url, block=dict(number=int(head["number"], 16), hash=head["hash"]), pool=c.pool,
                  proxy_code=proxy, implementation=impl, implementation_code=digest(c.rpc("eth_getCode", impl, at)),
                  previous=old, previous_code=digest(c.rpc("eth_getCode", old, at)), views=views)
    record["swaps"] = real_swaps(c, int(head["number"], 16), int(views["blacklistFeeMultiplier()"], 16))
    plan = [(t, AMOUNTS[c.id][0]) for t in TIPS[c.id]] + [(0, AMOUNTS[c.id][1]), (0, LARGE[c.id])]
    record["same_state"] = [dict(tip_wei=str(t), amount=str(n), new=both_ways(c, at, base, t, n, impl),
                                 old=both_ways(c, at, base, t, n, old)) for t, n in plan]
    record["module"] = through_module(c, at, base, head, sys.argv[4] if len(sys.argv) > 4 else None)
    bad = [s for s in record["swaps"] if not s["by"]] + [r for r in record["same_state"] if not agrees(r["new"])]
    print(net, impl, record["implementation_code"], [(k, side, sum(s["by"] == k and s["x_to_y"] is side for s in record["swaps"]))
          for k in ("caller", "outsider") for side in (True, False)], "расхождений", len(bad))
    for row in bad:
        print("  расходится:", row)
    if bad:
        sys.exit("реализация с адаптером не сходится — запись не пишется, профиль не менять")
    DATA.mkdir(exist_ok=True)
    (DATA / f"{net}.json").write_text(json.dumps(record, indent=1, ensure_ascii=False) + "\n", encoding="utf8")
