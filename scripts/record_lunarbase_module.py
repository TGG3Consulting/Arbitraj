"""Обмены LunarBase через модуль PmmExecutor на живом состоянии (решение 628).

Что делает: в BSC размещает модуль кодом карточки ui/src/assets/pmm-bsc.json (CREATE), в Base подставляет runtime сборки
BasePmmExecutor; проводит обёртка → встречная → обёртка, отказы, проверку чистоты модуля и чёрного списка получателей.
Кто вызывает: scripts/record_lunarbase_impl.py. От чего зависит: его Chain, карточка / сборка модуля.
"""
import json
from pathlib import Path

from eth_utils import keccak
from record_lunarbase_impl import AMOUNTS, MODULE, ORDER, ROOT, WALLET, data, num


def created(sender, nonce):
    """Адрес CREATE кошелька записи: keccak(rlp([sender, nonce]))[12:], nonce < 128."""
    body = b"\xd6\x94" + bytes.fromhex(sender[2:]) + bytes([nonce or 0x80])
    return "0x" + keccak(body)[-20:].hex()


def place(c, at, compiled):
    """Возвращает (адрес модуля, шаги размещения, подмена состояния, хеш runtime). Ошибки: ValueError — хеш не из профиля."""
    if compiled:
        runtime = json.loads(Path(compiled).read_text("utf8"))["runtime"]
        found = "0x" + keccak(hexstr=runtime).hex()
        module, steps, over = MODULE, [], {MODULE: {"code": "0x" + runtime}}
    else:
        card = json.loads((ROOT / "ui/src/assets/pmm-bsc.json").read_text("utf8"))
        module = created(WALLET, int(c.rpc("eth_getTransactionCount", WALLET, at), 16))
        steps, over = [("create", WALLET, None, card["data"], 0)], {}
        found = "0x" + keccak(hexstr=c.run(at, steps)["create"]["returnData"]).hex()
    if found not in c.modules:
        raise ValueError(f"runtime модуля {found} не из профиля")
    return module, steps, over, found


def through_module(c, at, base, head, compiled):
    """Возвращает записи обеих сторон по объёмам сети и чёрного списка. Ошибки: ValueError при откате или расхождении."""
    module, first, over, found = place(c, at, compiled)
    end = int(head["timestamp"], 16) + 300
    a, b = c.wrapped, c.counter
    call = lambda n, to, sig, types=(), args=(), value=0, who=WALLET: (n, who, to, data(sig, types, args), value)
    quote = lambda n, x, y, size: call(n, module, "quoteLunar(address,address,uint256)", ["address"] * 2 + ["uint256"], [x, y, size])
    order = lambda n, m, x, y, size, low, till: call(n, module, *ORDER, [m, x, y, size, low, till])
    allow = lambda n, t, size: call(n, t, "approve(address,uint256)", ["address", "uint256"], [module, size])
    bal = lambda n, t, who: call(n, t, "balanceOf(address)", ["address"], [who])
    left = lambda n, t: call(n, t, "allowance(address,address)", ["address"] * 2, [module, c.pool])
    cases = []
    for size in AMOUNTS[c.id]:
        head_steps = first + [call("wrap", a, "deposit()", value=10**18), allow("approve_in", a, size), quote("quote_sell", a, b, size)]
        sell = num(c.run(at, head_steps, 0, base, over)["quote_sell"])
        steps = head_steps + [
            order("wrong_market", a, a, b, size, sell, end), order("wrong_token", c.pool, a, a, size, sell, end),
            order("expired", c.pool, a, b, size, sell, 0), order("above", c.pool, a, b, size, sell + 1, end),
            order("sell", c.pool, a, b, size, sell, end), order("repeat", c.pool, a, b, size, sell, end),
            bal("sold_in", a, WALLET), bal("sold_out", b, WALLET), allow("approve_back", b, sell), quote("quote_buy", b, a, sell)]
        buy = num(c.run(at, steps, 0, base, over)["quote_buy"])
        steps += [order("buy", c.pool, b, a, sell, buy, end), bal("bought_out", a, WALLET), bal("bought_in", b, WALLET),
                  bal("module_wrapped", a, module), bal("module_counter", b, module), left("allow_wrapped", a), left("allow_counter", b)]
        cases.append(dict(amount=str(size), quote_sell=str(sell), quote_buy=str(buy), results=c.run(at, steps, 0, base, over)))
        cases[-1]["results"].pop("create", None)
    # Чаевые выше порога: котировка прошлого вызова (без чаевых) как минимум — модуль откатывает, недоплаты нет.
    size, tip = AMOUNTS[c.id][0], 10**9 if c.id == 56 else 5 * 10**7
    steps = first + [call("wrap", a, "deposit()", value=10**18), allow("approve_in", a, size),
                     order("sell", c.pool, a, b, size, int(cases[0]["quote_sell"]), end)]
    tipped = c.run(at, steps, tip, base, over)["sell"]
    # Чёрный список получателей (новое право владельца): владелец вносит кошелёк — котировка прежняя, обмен откатывается.
    boss = "0x" + c.rpc("eth_call", {"to": c.pool, "data": data("owner()")}, at)[-40:]
    ban = lambda n, who: call(n, c.pool, "setRecipientBlacklist(address,bool)", ["address", "bool"], [WALLET, True], who=who)
    listed = lambda n, who: call(n, c.pool, "isRecipientBlacklisted(address)", ["address"], [who])
    steps = first + [listed("wallet_now", WALLET), listed("module_now", module), ban("stranger", WALLET), ban("owner", boss),
                     listed("wallet_then", WALLET), call("wrap", a, "deposit()", value=10**18), allow("approve_in", a, size),
                     quote("quote", a, b, size), order("sell", c.pool, a, b, size, 1, end)]
    banned = c.run(at, steps, 0, base, over)
    banned.pop("create", None)
    return dict(runtime_keccak=found, cases=cases, tipped=dict(tip_wei=str(tip), sell=tipped), blacklist=banned)
