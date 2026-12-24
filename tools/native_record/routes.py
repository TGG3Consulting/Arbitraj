"""Файл: tools/native_record/routes.py
Что делает: решение 617 (T-584-ROUTES-BE) — маршруты обычных пулов (Uniswap V2, V3, V4 двух ERC-20) одного Universal Router на
  закреплённом блоке, данные — как строит бот (exec/swap_v2v3.rs, exec/swap_v4.rs, plan.rs data). Три пула кругом: обёртка /
  USD — V2, USD / третья монета — V4, третья / обёртка — V3; шесть маршрутов из трёх шагов (три начала, две стороны) дают
  каждый вид первым, средним и последним; шесть из одного шага — каждый вид «кошелёк → пул → кошелёк» в обе стороны.
  Квотер — QuoterV2, V4Quoter и формула пары V2 (0,3 %) на блоке: пулы разные, состояние у шагов независимое.
  Клетка — одна eth_simulateV1: баланс до, обмен с минимумом = квотер + 1 (обязан откатиться), обмен с минимумом = квотер,
  баланс после.
Кто вызывает: scripts/record_ur_routes.py.
От чего зависит: cells.py, npools.py, urenc.py, tools/arbitrum_record/v4live_rpc.py.
Ошибки: нет пула круга, eth_simulateV1 с ошибкой — RuntimeError; сетевые и StaleState — как есть.
"""

import cells
import npools
import urenc as ur
from v4live_rpc import ad, adr, parse_call, sel, uint_of, w, word


def pools(node, tag, c, v4_ids):
    """Три пула круга: {пара: пул}. V4 — пул с наибольшим выходом квотера из v4_ids (без крючка, пара USD / третья)."""
    wn, usd, third, who = c["wnative"], c["usd"], c["third"], c["wallet"]
    pr, err = node.call(c["v2_factory"], "0x" + sel("getPair(address,address)") + ad(wn) + ad(usd), tag)
    rs, err = node.call(adr(pr, 0), "0x" + sel("getReserves()"), tag) if pr else (None, err)
    if not rs:
        raise RuntimeError(f"пара V2: {err}")
    v2 = dict(fam="v2", pool_id=adr(pr, 0), tokens=sorted([wn, usd]), reserves=[str(word(rs, 0)), str(word(rs, 1))])
    best = None
    for pid in v4_ids:
        p, _ = npools.read(node, tag, "v4", c["families"]["v4"], pid)
        if p and sorted(p["tokens"]) == sorted([usd, third]):
            out, _ = npools.quote_at(node, tag, p, who, usd, third, 10**8)
            if out and (not best or out > best[0]):
                best = (out, p)
    fee = cells.v3_best(node, tag, c, third, wn, c["third_amount"])
    if not best or not fee:
        raise RuntimeError(f"нет пула круга: V4 {bool(best)}, V3 {fee}")
    r, _ = node.call(c["v3_factory"], "0x" + sel("getPool(address,address,uint24)") + ad(third) + ad(wn) + w(fee[0]), tag)
    v3 = dict(fam="v3", pool_id=adr(r, 0), tokens=sorted([third, wn]), fee=fee[0])
    return [v2, best[1], v3]


def quote(node, tag, c, p, tin, tout, amount):
    """Выход пула на блоке. Ошибка квотера — RuntimeError."""
    if p["fam"] == "v2":
        i = p["tokens"].index(tin)
        rin, rout = int(p["reserves"][i]), int(p["reserves"][1 - i])
        return amount * 997 * rout // (rin * 1000 + amount * 997)
    if p["fam"] == "v4":
        out, err = npools.quote_at(node, tag, p, c["wallet"], tin, tout, amount)
    else:
        x = cells.v3_quote(c, tin, p["fee"], tout, amount)
        rd, err = node.call(x["to"], x["input"], tag)
        out = word(rd, 0) if rd else None
    if not out:
        raise RuntimeError(f"квотер {p['pool_id']}: {err}")
    return out


def command(c, p, tin, tout, amount, minimum, ends):
    """Команда обычного шага: V2_SWAP_EXACT_IN, V3_SWAP_EXACT_IN или V4_SWAP. ends — (платит кошелёк, получает кошелёк)."""
    first, last = ends
    pay = amount if first else ur.BALANCE
    if p["fam"] == "v4":
        act = (ur.SWAP_SINGLE, ur.single(p, tin == p["tokens"][0], amount if first else 0, minimum, c["hop"]))
        take = (ur.TAKE_ALL, ad(tout) + w(minimum)) if last else (ur.TAKE, ad(tout) + ad(ur.THIS) + w(0))
        acts = [act, (ur.SETTLE_ALL, ad(tin) + w(amount)), take] if first else [(ur.SETTLE, ad(tin) + w(pay) + w(0)), act, take]
        return ur.v4(acts)
    path = w(2) + ad(tin) + ad(tout) if p["fam"] == "v2" else ur.raw_bytes(tin[2:] + p["fee"].to_bytes(3, "big").hex() + tout[2:])
    head = 32 * (6 if c["hop"] else 5)
    body = (ad(c["wallet"] if last else ur.THIS) + w(pay) + w(minimum) + w(head) + w(int(first))
            + (w(head + len(path) // 2) if c["hop"] else "") + path + (w(0) if c["hop"] else ""))
    return (0x08 if p["fam"] == "v2" else ur.V3_IN, body)


def routes(ps):
    """Маршруты: [(имя, [(пул, вход, выход)])] — три начала круга × две стороны, затем одиночные шаги."""
    legs, out = [], []
    coin = [next(t for t in a["tokens"] if t in b["tokens"]) for a, b in zip(ps, ps[1:] + ps[:1])]
    for i, p in enumerate(ps):
        legs.append((p, coin[i - 1], coin[i]))
    back = [(p, b, a) for p, a, b in reversed(legs)]
    for name, ring in (("вперёд", legs), ("назад", back)):
        for i in range(3):
            out.append((f"круг {name} {i}", ring[i:] + ring[:i]))
        out += [(f"шаг {name} {p['fam']}", [(p, a, b)]) for p, a, b in ring]
    return out


def run(node, tag, c, name, route):
    """Одна клетка (см. шапку). Возвращает строку записи с данными обмена."""
    who, tin, tout = c["wallet"], route[0][1], route[-1][2]
    amount, qs = c["amounts"][tin], []
    for p, a, b in route:
        qs.append(quote(node, tag, c, p, a, b, qs[-1] if qs else amount))
    base = c["funded"][tout] - (amount if tin == tout else 0)

    def trade(extra):
        cmds = [command(c, p, a, b, amount, q + (extra if i == len(route) - 1 else 0), (i == 0, i == len(route) - 1))
                for i, ((p, a, b), q) in enumerate(zip(route, qs))]
        return {"from": who, "to": c["router"], "gas": hex(5_000_000),
                "input": ur.execute(cmds + [ur.check(who, tout, base + qs[-1])], c["deadline"])}
    bal = {"from": who, "to": tout, "input": "0x" + sel("balanceOf(address)") + ad(who)}
    res, err = node.simulate(tag, c["overrides"], [bal, trade(1), trade(0), bal])
    if res is None:
        raise RuntimeError(f"{name}: eth_simulateV1: {err}")
    t, above = parse_call(res[2]), parse_call(res[1])
    got = uint_of(res[3]) - uint_of(res[0]) + (amount if tin == tout else 0)
    return dict(route=name, chain_id=c["chain_id"], steps=[dict(pool_id=p["pool_id"], fam=p["fam"], token_in=a, token_out=b, min_out=str(q))
                                                         for (p, a, b), q in zip(route, qs)],
                amount_in=str(amount), base=str(base), deadline=c["deadline"], status=t["status"], revert=t["revert"], gas=t["gasUsed"],
                got=str(got), quoter_out=str(qs[-1]), min_plus_one_status=above["status"], input=trade(0)["input"])
