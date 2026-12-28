"""Файл: tools/native_record/mids.py
Что делает: решение 750 — путь «USDT ↔ монета» через промежуточную на живых пулах BSC: чтение состояния пулов в виде, который
  понимает tests/route_common (responses.json), квотеры шага в обе стороны (QuoterV2 своей фабрики, getAmountsOut / getAmountsIn
  роутера PancakeSwap — комиссия пары 0,25 %) и данные обмена, как их строит бот: одна доля — Universal Router
  (exec/plan.rs, routes.py command), две доли с общим пулом — исполнитель v7 (exec/executor/call.rs).
  Монеты продажи кошелёк получает переводом от держателя внутри той же симуляции: слот баланса искать не надо, пулы не тронуты.
Кто вызывает: scripts/record_mids_bsc.py.
От чего зависит: routes.py, urenc.py, tools/arbitrum_record/v4live_rpc.py.
Ошибки: нет ответа узла или квотера — RuntimeError с причиной; пул другой фабрики или не той пары — ValueError.
"""

import routes
import urenc as ur
from v4live_rpc import MAXU, ad, adr, enc_execute, parse_call, sel, sword, uint_of, w, word

V2_ROUTER = "0x10ed43c718714eb63d5aa57b78b54704e256024e"
SLIP = 995, 1000  # минимум бота в записи: exec.dex_slippage_pct = 0,5 %


def ask(node, tag, to, sig, args=""):
    """Ответ вызова. Ошибка — RuntimeError."""
    r, err = node.call(to, "0x" + sel(sig) + args, tag)
    if not r or r == "0x":
        raise RuntimeError(f"{to}.{sig}: {err or 'пустой ответ'}")
    return r


def read(node, tag, p, pair, out):
    """Паспорт и состояние пула: фабрика, токены, комиссия; V3 — slot0, liquidity, слова TickLens ±3; V2 — резервы."""
    a = p["pool_id"]
    got = [adr(ask(node, tag, a, f"{x}()"), 0) for x in ("factory", "token0", "token1")]
    if got[0] != p["factory"] or sorted(got[1:]) != sorted(pair):
        raise ValueError(f"{a}: фабрика и токены {got}, ожидались {p['factory']} и {pair}")
    p["tokens"] = got[1:]
    put = lambda name, r: out.append({"name": f"{p['tag']} {name}", "response": {"result": r}})
    if p["fam"] == "v2":
        r = ask(node, tag, a, "getReserves()")
        put("getReserves", r)
        p["reserves"] = [str(word(r, 0)), str(word(r, 1))]
        return
    p["fee"] = word(ask(node, tag, a, "fee()"), 0)
    p["spacing"] = sword(ask(node, tag, a, "tickSpacing()"), 0)
    slot = ask(node, tag, a, "slot0()")
    put("slot0", slot)
    put("liquidity", ask(node, tag, a, "liquidity()"))
    mid = (sword(slot, 1) // p["spacing"]) >> 8
    p["words"] = [mid - 3, mid + 3]
    for k in range(mid - 3, mid + 4):
        put(f"TickLens word {k}", ask(node, tag, p["lens"], "getPopulatedTicksInWord(address,int16)", ad(a) + w(k)))


def quote(node, tag, p, tin, tout, amount, exact_in, moved=None):
    """Выход на точный вход или вход на точный выход. moved — резервы V2 (вход, выход) после прошлой доли: формула пары
    PancakeLibrary getAmountOut / getAmountIn (9975 / 10000); без них — вызов роутера."""
    if p["fam"] == "v2" and moved:
        rin, rout = moved
        if exact_in:
            return amount * 9975 * rout // (rin * 10000 + amount * 9975)
        return rin * amount * 10000 // ((rout - amount) * 9975) + 1
    if p["fam"] == "v2":
        name = "getAmountsOut" if exact_in else "getAmountsIn"
        r = ask(node, tag, V2_ROUTER, f"{name}(uint256,address[])", w(amount) + w(64) + w(2) + ad(tin) + ad(tout))
        return word(r, 3 if exact_in else 2)
    name = "quoteExactInputSingle" if exact_in else "quoteExactOutputSingle"
    r = ask(node, tag, p["quoter"], f"{name}((address,address,uint256,uint24,uint160))", ad(tin) + ad(tout) + w(amount) + w(p["fee"]) + w(0))
    return word(r, 0)


def tax_pct(expected, got):
    """Налог пула, %: (ожидалось − пришло) / ожидалось · 100, шесть знаков вверх (как мерит проба бота, check/pool_taxes.rs). Строка."""
    x = -((got - expected) * 10**8 // expected) if got < expected else 0
    return f"{x // 10**6}.{x % 10**6:06d}"


def keep(pct):
    """Доля после налога в 1e-8 (числитель): 1 − pct / 100."""
    return 10**8 - int(pct.replace(".", ""))


def legs(node, tag, plan, shared, kept):
    """Доли по порядку исполнения. plan — [([(пул, вход, выход)], сумма, точный вход?)]; shared — общий пул V2: следующая доля
    видит его резервы после прошлой. Возвращает [(шаги, вход, [выход каждого шага на этот вход], [ожидаемое бота])]: у покупки бот
    считает с конца — ожидаемое шага = нужный вход следующего, у продажи — сам выход. kept — доля после налога пула монеты
    сделки (keep), как в quote/route_calc.rs: покупка — нужный выход последнего пула вверх, продажа — вход первого вниз."""
    now, out = {t: int(r) for t, r in zip(shared["tokens"], shared["reserves"])}, []
    for steps, amount, exact_in in plan:
        view = lambda p, a, b: (now[a], now[b]) if p is shared and out else None
        need, asked = amount, []
        if not exact_in:
            need = -(-amount * 10**8 // kept)
            for p, a, b in reversed(steps):
                asked.insert(0, need)
                need = quote(node, tag, p, a, b, need, False, view(p, a, b))
            asked[-1] = amount
        x, seen = need * kept // 10**8 if exact_in else need, []
        for p, a, b in steps:
            y = quote(node, tag, p, a, b, x, True, view(p, a, b))
            if p is shared:
                now[a], now[b] = now[a] + x, now[b] - y
            seen.append(y)
            x = y
        out.append((steps, need, seen, asked or seen))
    return out


def cut(x):
    """Минимум с допуском 0,5 %, вниз — как exec/leg_min.rs."""
    return x * SLIP[0] // SLIP[1]


def ur_data(c, leg, base, minimum=None):
    """execute Universal Router одной доли; minimum None — минимум бота."""
    steps, amount, _, asked = leg
    mins = [cut(x) for x in asked[:-1]] + [cut(asked[-1]) if minimum is None else minimum]
    n = len(steps)
    cmds = [routes.command(c, p, a, b, amount, m, (i == 0, i == n - 1)) for i, ((p, a, b), m) in enumerate(zip(steps, mins))]
    return ur.execute(cmds + [ur.check(c["wallet"], steps[-1][2], base + mins[-1])], c["deadline"])


def exec_data(c, found, minimum=None):
    """execute исполнителя: первый шаг доли — часть остатка входа в bps (последняя доля — 10000), дальше — весь промежуточный.
    minimum None — сумма минимумов долей бота."""
    minimum = sum(cut(x[3][-1]) for x in found) if minimum is None else minimum
    left, steps = sum(x[1] for x in found), []
    total = left
    for n, (path, amount, _, _) in enumerate(found):
        share = 10000 if n + 1 == len(found) else amount * 10000 // left
        left -= amount
        for i, (p, a, b) in enumerate(path):
            data = "0x" + w(2500) if p["fam"] == "v2" else "0x"
            steps.append(dict(kind=int(p["fam"] == "v3"), pool=p["pool_id"], tokenIn=a, tokenOut=b, shareBps=share if i == 0 else 10000, data=data))
    return enc_execute(found[0][0][0][1], total, found[0][0][-1][2], minimum, c["deadline"], steps)


def swaps(logs, pools):
    """Пулы сделки по порядку событий: адреса, чьи логи — обмен (два и больше слов данных), не переводы. Ошибок нет."""
    return [x["address"].lower() for x in logs if x["address"].lower() in pools and len(x["data"]) >= 2 + 64 * 4]


def wallet_calls(c, token, amount, spender, via, holder):
    """Монеты кошельку от держателя (None — уже есть подменой) и разрешения: роутеру через Permit2 или исполнителю."""
    who = c["wallet"]
    call = lambda t, sig, args, frm=who: {"from": frm, "to": t, "input": "0x" + sel(sig) + args}
    out = [call(token, "transfer(address,uint256)", ad(who) + w(amount), holder)] if holder else []
    out.append(call(token, "approve(address,uint256)", ad(c["permit2"] if via == "ur" else spender) + w(MAXU)))
    if via == "ur":
        out.append(call(c["permit2"], "approve(address,address,uint160,uint48)", ad(token) + ad(spender) + w(2**160 - 1) + w(2**48 - 1)))
    return out


def done(name, res, n):
    """Первые n вызовов (подготовка) прошли. Ошибка — RuntimeError."""
    bad = [parse_call(r) for r in res[:n] if r["status"] != "0x1"]
    if bad:
        raise RuntimeError(f"{name}: подготовка кошелька: {bad}")


def tax(node, tag, c, p, tin, tout, amount, holder):
    """Налог пула p на стороне tin → tout: один обмен через Universal Router, «квотер − пришло» на кошельке."""
    who, name = c["wallet"], f"налог {tin[:6]} → {tout[:6]}"
    q = quote(node, tag, p, tin, tout, amount, True)
    setup = wallet_calls(c, tin, amount, c["router"], "ur", holder)
    bal = {"from": who, "to": tout, "input": "0x" + sel("balanceOf(address)") + ad(who)}
    swap = {"from": who, "to": c["router"], "input": ur_data(c, ([(p, tin, tout)], amount, [q], [q]), 0, 1)}
    res, err = node.simulate(tag, c["overrides"], setup + [bal, swap, bal])
    if res is None:
        raise RuntimeError(f"{name}: eth_simulateV1: {err}")
    done(name, res, len(setup))
    x = parse_call(res[-2])
    if not x["status"]:
        raise RuntimeError(f"{name}: {x['revert']} {x['error']}")
    got = uint_of(res[-1]) - uint_of(res[-3])
    row = dict(token_in=tin, token_out=tout, amount_in=str(amount), quoter=str(q), got=str(got), pct=tax_pct(q, got))
    print(name, row, flush=True)
    return row


def direct(node, tag, usd, coin, amount, dexes):
    """Пул «coin — usd» с наибольшим выходом на amount usd: пары V2 и V3 фабрик dexes. Нет ни одного — RuntimeError."""
    best = None
    for d in dexes:
        for fee in d.get("fees", [None]):
            sig, args = ("getPool(address,address,uint24)", w(fee)) if fee else ("getPair(address,address)", "")
            a = adr(ask(node, tag, d["factory"], sig, ad(usd) + ad(coin) + args), 0)
            if int(a, 16) == 0:
                continue
            p = dict({k: v for k, v in d.items() if k != "fees"}, pool_id=a, fee=fee)
            try:
                out = quote(node, tag, p, usd, coin, amount, True)
            except RuntimeError as e:
                print("пул", a, fee, "не котируется:", str(e)[:120], flush=True)
                continue
            print("пул", d["dex"], a, fee, "выход", out, flush=True)
            best = max(best or (0, None), (out, p), key=lambda x: x[0])
    if not best:
        raise RuntimeError("нет пула «монета — USDT» на фабриках записи")
    return best[1]

__all__ = ["ask", "cut", "direct", "done", "exec_data", "keep", "legs", "quote", "read", "swaps", "tax", "tax_pct", "ur_data", "wallet_calls"]
