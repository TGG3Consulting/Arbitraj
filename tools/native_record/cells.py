"""Файл: tools/native_record/cells.py
Что делает: решение 584 (З3, ЗИ3) — клетки нативного шага Universal Router на закреплённом блоке. Каждая клетка — одна
  eth_simulateV1: балансы кошелька и роутера до, квотеры тех же пулов, два контроля (минимум шага = квотер + 1; проверка
  баланса BALANCE_CHECK_ERC20 на единицу выше — оба должны откатиться с этой причиной), обмен с минимумом = квотер, балансы после.
  - pay_first: обёртка → токен, нативный шаг первый и последний;       recv_first: токен → обёртка, так же;
  - pay_next:  токен → (V3) → обёртка на роутере → нативный шаг → токен;  recv_next: обёртка → (V3) → токен на роутере →
    нативный шаг → обёртка (вход и выход клетки — один токен: получено = после − до + вход);
  - path: токен A → нативный пул A → нативный пул B → токен B одним execute;
  - tip_*: pay_first / recv_first с платежом ur_tip.rs (TRANSFER первой командой, value = платёж).
  Сумма, пулы и порядок выбраны до симуляций (npools.py, квотер); исход клетки на выбор не влияет, клетка с откатом
  остаётся в записи. Обёртка и токен кошелька, разрешения ERC-20 → Permit2 → роутер — подмена состояния (stateOverrides).
Кто вызывает: scripts/record_native_ur_cells.py.
От чего зависит: npools.py, urenc.py, nnode.py, tools/arbitrum_record/{v4live_rpc, v4live_slots}.py.
Ошибки: StaleState и сетевые — как есть; ответ eth_simulateV1 с ошибкой — RuntimeError.
"""

import npools
import urenc as ur
import v4live_slots as slots
from curve_crypto_rpc import keccak256
from v4live_rpc import ad, adr, parse_call, sel, uint_of, w, word

WALLET_ETH = 10**18
TIP = 10**14
# Пределы цены обмена V3 без своего предела: MAX_SQRT_RATIO − 1 и, для zeroForOne, MIN_SQRT_RATIO + 1 (v3-core TickMath.sol).
V3_LIMITS = (1461446703485210103287273052203988822378723970341, 4295128740)
LOW = sel("BalanceTooLow()")  # Universal Router Dispatcher.sol, BALANCE_CHECK_ERC20


def permit2_slot(owner, token, spender):
    """Слот AllowanceTransfer.allowance[owner][token][spender] (mapping в слоте 1; сверяется вызовом allowance)."""
    s = w(1)
    for a in (owner, token, spender):
        s = keccak256(bytes.fromhex(ad(a) + s)).hex()
    return "0x" + s


def v3_best(node, tag, c, tin, tout, amount):
    """Пул V3 той же DEX с наибольшим выходом (предыдущий шаг клеток *_next): (fee, выход) или None. Пул, у которого цена после
    обмена стоит на пределе (sqrtPriceX96After QuoterV2), исполняет вход частично — остаток входа ложно проходит проверку
    баланса клетки (Base, POD / WETH 1 %, 23.12.2026) — не берётся."""
    best, limit = None, V3_LIMITS[int(tin, 16) < int(tout, 16)]
    for fee in c["v3_fees"]:
        p, _ = node.call(c["v3_factory"], "0x" + sel("getPool(address,address,uint24)") + ad(tin) + ad(tout) + w(fee), tag)
        if not p or word(p, 0) == 0:
            continue
        q = v3_quote(c, tin, fee, tout, amount)
        r, _ = node.call(q["to"], q["input"], tag)
        if r and len(r) >= 130 and word(r, 1) != limit and word(r, 0) > (best[1] if best else 0):
            best = (fee, word(r, 0))
    return best


def v3_quote(c, tin, fee, tout, amount):
    """QuoterV2.quoteExactInputSingle."""
    return {"to": c["v3_quoter"], "input": "0x" + sel("quoteExactInputSingle((address,address,uint256,uint24,uint160))")
            + ad(tin) + ad(tout) + w(amount) + w(fee) + w(0)}


def choose(node, tag, c, fam, cands, limit, skipped):
    """До limit нативных пулов вида fam: ключ, слоты токена, квотер обеих сторон, пул V3 обёртка / токен."""
    out, a, wn, who = [], c["amount"], c["wnative"], c["wallet"]
    for x in cands:
        if len(out) == limit:
            break
        p, why = npools.read(node, tag, fam, c["families"][fam], x["pool_id"], wn)
        if p:
            t = p["tokens"][1]
            p["token_out"], why = npools.quote_at(node, tag, p, who, wn, t, a)
            if p["token_out"]:
                p["back"], why = npools.quote_at(node, tag, p, who, t, wn, p["token_out"])
                if p["back"] and t not in c["slots"]:
                    c["slots"][t], why = slots.find(node, tag, t, who, c["permit2"])
                if p["back"] and c["slots"].get(t):
                    p["v3_in"], p["v3_out"] = v3_best(node, tag, c, t, wn, p["token_out"]), v3_best(node, tag, c, wn, t, a)
                    why = None if p["v3_in"] and p["v3_out"] else "нет пула V3 обёртка / токен этой DEX, исполняющего вход целиком (клетки *_next)"
        if p and not why and any(t == o["tokens"][1] for o in out):
            why = "этот токен уже есть (один пул на токен — наибольший резерв)"
        if not why and p.get("back"):
            p["next_pay"], why = npools.quote_at(node, tag, p, who, wn, t, p["v3_in"][1])
            p["next_recv"], why = npools.quote_at(node, tag, p, who, t, wn, p["v3_out"][1]) if not why else (None, why)
        if why or not p.get("back"):
            skipped.append(dict(pool_id=x["pool_id"], name=x["name"], family=fam, why=str(why or "квотер ответил 0")))
        else:
            out.append(dict(p, name=x["name"], reserve_usd=x["reserve_usd"]))
    return out


def fund(node, tag, c, amounts):
    """stateOverrides: баланс и разрешения кошелька (обёртка, токены), ETH кошелька = 1. Сверка вызовами."""
    who, p2, router = c["wallet"], c["permit2"], c["router"]
    ov, err = slots.overrides(node, tag, {t: s for t, s in c["slots"].items() if s}, who, p2, amounts)
    if err:
        raise RuntimeError(err)
    ov[p2] = {"stateDiff": {permit2_slot(who, t, router): "0x" + w((2**48 - 1) << 160 | (2**160 - 1)) for t in amounts}}
    ov[who] = {"balance": hex(WALLET_ETH)}
    for t in amounts:
        got, _ = node.call(p2, "0x" + sel("allowance(address,address,address)") + ad(who) + ad(t) + ad(router), tag, overrides=ov)
        if not got or word(got, 0) != 2**160 - 1:
            raise RuntimeError(f"Permit2: подмена разрешения {t} не подтверждена ({got})")
    return ov


def run(node, tag, c, case, pools, quotes, build, tin, amount, tout, value=0):
    """Одна клетка (см. шапку). quotes — [(вызов квотера, ожидаемый выход)] по шагам; build(min) — команды без проверки
    баланса. Возвращает (строка summary, вызов calls)."""
    who, router, q, last = c["wallet"], c["router"], quotes[-1][1], pools[-1]
    erc = lambda t, a: {"from": who, "to": t, "input": "0x" + sel("balanceOf(address)") + ad(a)}
    eth = lambda a: {"from": who, "to": c["multicall3"], "input": "0x" + sel("getEthBalance(address)") + ad(a)}
    coins = sorted({p["tokens"][1] for p in pools})
    bal = {"wallet_in": erc(tin, who), "wallet_out": erc(tout, who), "wallet_eth": eth(who), "router_eth": eth(router),
           "router_weth": erc(c["wnative"], router), "payee_eth": eth(c["payee"]),
           **{f"router_token{i}": erc(t, router) for i, t in enumerate(coins)}}
    base = c["funded"][tout] - (amount if tin == tout else 0)
    tips = [ur.tip(c["payee"], value)] if value else []
    trade = lambda m, floor: {"from": who, "to": router, "value": hex(value), "gas": hex(5_000_000), "input": ur.execute(
        tips + build(m) + [ur.check(who, tout, base + floor)], c["deadline"])}
    names = [f"{k}_before" for k in bal] + [f"quote{i}" for i in range(len(quotes))] + ["above_step", "above_check", "trade"]
    calls = list(bal.values()) + [dict(x, **{"from": who}) for x, _ in quotes] + [trade(q + 1, q), trade(q, q + 1), trade(q, q)]
    names, calls = names + [f"{k}_after" for k in bal], calls + list(bal.values())
    res, err = node.simulate(tag, c["overrides"], calls)
    if res is None:
        raise RuntimeError(f"{case}: eth_simulateV1: {err}")
    r = dict(zip(names, res, strict=True))
    n = {k: uint_of(r[k]) for k in names if k.endswith(("_before", "_after"))}
    t = parse_call(r["trade"])
    t["revert"] = t["revert"] and f"{t['revert']} {(t['error'] or {}).get('data') or ''}"
    seen = [uint_of(r[f"quote{i}"]) for i in range(len(quotes))]
    chain = seen == [x for _, x in quotes]
    got = n["wallet_out_after"] - n["wallet_out_before"] + (amount if tin == tout else 0)
    cr = npools.credit(last, t["logs"], tout)
    # Контроль верен, только если откат — та самая причина: минимум шага (q + 1, q) и BalanceTooLow проверки баланса.
    above = {k: ((r[k].get("error") or {}).get("data") or r[k].get("returnData", "0x")) for k in ("above_step", "above_check")}
    refused = (r["above_step"]["status"] == "0x0" and above["above_step"].endswith(w(q + 1) + w(q)),
               r["above_check"]["status"] == "0x0" and LOW in above["above_check"])
    row = dict(case=case, family=last["fam"], pool_id=last["pool_id"], pools=[p["pool_id"] for p in pools], chain_id=c["chain_id"],
               token_in=tin, amount_in=str(amount), token_out=tout, status=t["status"], revert=t["revert"], gas=t["gasUsed"],
               got=str(got), quoter_out=str(q) if chain else None, quotes=[str(x) for x in seen], swap_credit=cr,
               got_eq_swap_credit=bool(cr and cr["out_side"] == got),
               router_eth_after=str(n["router_eth_after"]), router_weth_after=str(n["router_weth_after"]),
               router_token_after=[str(n[f"router_token{i}_after"]) for i in range(len(coins))],
               router_before={k[:-7]: str(v) for k, v in n.items() if k.startswith("router") and k.endswith("_before")},
               wallet_eth_spent=str(n["wallet_eth_before"] - n["wallet_eth_after"]), value=str(value),
               payee_got=str(n["payee_eth_after"] - n["payee_eth_before"]),
               min_plus_one_reverted=all(refused), min_plus_one=above, sim_block=node.last_block)
    return row, dict(case=case, pool_id=last["pool_id"], input=calls[names.index("trade")]["input"], logs=t["logs"],
                     returnData=t["returnData"], error=t["error"])


def pool_cells(c, p, tips):
    """Клетки одного пула: (имя, пулы, квотеры, команды по минимуму, вход, сумма, выход, value)."""
    wn, t, who, hop, a, b = c["wnative"], p["tokens"][1], c["wallet"], c["hop"], c["amount"], p["token_out"]
    q = lambda tin, tout, x: npools.quote_call(p, who, tin, tout, x)[0]
    step = lambda pay, amt, ends: lambda m: ur.native_step(p, wn, t, pay, amt, m, ends, who, hop)
    (fi, vi), (fo, vo) = p["v3_in"], p["v3_out"]
    out = [("pay_first", [p], [(q(wn, t, a), b)], step(True, a, (True, True)), wn, a, t, 0),
           ("recv_first", [p], [(q(t, wn, b), p["back"])], step(False, b, (True, True)), t, b, wn, 0),
           ("pay_next", [p], [(v3_quote(c, t, fi, wn, b), vi), (q(wn, t, vi), p["next_pay"])],
            lambda m: [ur.v3(t, fi, wn, ur.THIS, b, vi, hop)] + step(True, 0, (False, True))(m), t, b, t, 0),
           ("recv_next", [p], [(v3_quote(c, wn, fo, t, a), vo), (q(t, wn, vo), p["next_recv"])],
            lambda m: [ur.v3(wn, fo, t, ur.THIS, a, vo, hop)] + step(False, 0, (False, True))(m), wn, a, wn, 0)]
    return out + ([(f"tip_{x[0]}", *x[1:7], TIP) for x in out[:2]] if tips else [])


def path_cell(c, p, r):
    """Путь из двух нативных пулов: токен p → нативная → токен r одним execute."""
    wn, who, hop, tp, tr = c["wnative"], c["wallet"], c["hop"], p["tokens"][1], r["tokens"][1]
    return ("path", [p, r], [(npools.quote_call(p, who, tp, wn, p["token_out"])[0], p["back"]),
                             (npools.quote_call(r, who, wn, tr, p["back"])[0], r["path_out"])],
            lambda m: ur.native_step(p, wn, tp, False, p["token_out"], p["back"], (True, False), who, hop)
            + ur.native_step(r, wn, tr, True, 0, m, (False, True), who, hop), tp, p["token_out"], tr, 0)


def glued(cell):
    """Та же клетка path, команды — без оборота между нативными шагами (решение 617, urenc.py glue)."""
    build = cell[3]
    return ("path_glue", *cell[1:3], lambda m: ur.glue(build(m)), *cell[4:])


def tipped(cell):
    """Та же клетка с платежом ur_tip.rs первой командой (сеть 56)."""
    return (f"tip_{cell[0]}", *cell[1:7], TIP)


def adr_of(name):
    """Адрес симуляции из хеша имени (ключа нет)."""
    return "0x" + keccak256(name.encode()).hex()[-40:]


__all__ = ["adr", "adr_of", "choose", "fund", "glued", "path_cell", "pool_cells", "run", "tipped"]
