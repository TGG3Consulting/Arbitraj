"""Файл: tools/arbitrum_record/verify46_create2.py
Что делает: хеш кода создания пары (dex.pool_code_hashes) и доказательство: адрес КАЖДОЙ пары фабрики = CREATE2(фабрика,
  соль, хеш). Кандидаты: функции фабрики, хеши справочника config/first_run_dex.json, код создания пары внутри кода
  фабрики, Sourcify. Кандидат сам по себе ничего не доказывает — в запись идёт только совпавший с адресами пар.
Кто вызывает: verify46_facts.py. От чего зависит: verify46_rpc.py, stdhttp.py, https://sourcify.dev. Ошибок нет: хеш не
  подтвердился — в запись не попадает.
"""

import re

import stdhttp as requests
from camelot_v2 import keccak256
from verify46_rpc import addr, num, sel

VIEWS = ("INIT_CODE_PAIR_HASH()", "INIT_CODE_HASH()", "PAIR_INIT_CODE_HASH()", "INIT_CODE_PAIR_HASH_()", "pairCodeHash()",
         "PAIR_HASH()", "getInitHash()", "initCodeHash()", "INIT_HASH()")


def pair_address(factory, salt, init):
    """Адрес CREATE2. Ошибок нет."""
    raw = b"\xff" + bytes.fromhex(factory[2:]) + keccak256(salt) + bytes.fromhex(init[2:])
    return "0x" + keccak256(raw)[-20:].hex()


def created_code(pool):
    """Хеш кода создания пары по Sourcify (без аргументов конструктора) или None."""
    url = f"https://sourcify.dev/server/v2/contract/42161/{pool}?fields=creationBytecode"
    try:
        code = (requests.get(url, timeout=60).json().get("creationBytecode") or {}).get("recompiledBytecode")
    except (OSError, ValueError):
        return None
    return "0x" + keccak256(bytes.fromhex(code[2:])).hex() if code else None


def embedded(factory_code, pair_code):
    """Хеши кода создания пары, лежащего в коде самой фабрики (type(Pair).creationCode): от начала конструктора до конца
    кода пары. Конец пары не найден — пусто."""
    end = factory_code.find(pair_code[-60:]) + 60
    if end < 60:
        return []
    starts = [m.start() for m in re.finditer(rb"\x60.\x60\x40\x52|\x61..\x60\x40\x52", factory_code[:end], re.S)]
    return ["0x" + keccak256(factory_code[x:end]).hex() for x in starts if end - x >= len(pair_code)]


def salts(node, factory, pools, tokens):
    """Соли пар: V2, Solidly (stable) и Antfarm (token0 ‖ token1 ‖ fee uint16 ‖ ATF). Ошибок нет."""
    atf = addr(node.many([(factory, sel("antfarmToken()"))])[0])
    raw = node.many([(p, sel(v)) for p in pools for v in ("stable()", "fee()")])
    out = {}
    for i, p in enumerate(pools):
        a, b = tokens[p]
        if not a or not b:
            continue
        base, stable, fee = bytes.fromhex(a[2:] + b[2:]), num(raw[2 * i]), num(raw[2 * i + 1])
        out[p] = [base] + ([base + bytes([stable])] if stable in (0, 1) else [])
        if atf and fee is not None and fee < 65536:
            out[p].append(base + fee.to_bytes(2, "big") + bytes.fromhex(atf[2:]))
    return out


def prove(node, factory, pools, tokens, known):
    """Подбирает хеши и проверяет КАЖДУЮ пару. Возвращает {checked, equal, init: {хеш: {pairs, runtime}}} или None."""
    views = node.many([(factory, sel(v)) for v in VIEWS])
    cands = [r for r in views if r and len(r) == 66] + list(known)
    want = salts(node, factory, pools, tokens)
    left, out, body = dict(want), {}, None
    for _ in range(4):
        for c in cands:
            hit = [p for p, ss in left.items() if any(pair_address(factory, x, c) == p for x in ss)]
            if hit:
                out[c] = {"pairs": len(hit), "runtime": sorted({node.code(p)["keccak256"] for p in hit[:2] + hit[-2:]})}
                left = {p: x for p, x in left.items() if p not in hit}
        if not left:
            break
        body = body or node.bytes(factory)
        pair = next(iter(left))
        code = created_code(pair)
        cands = [c for c in embedded(body, node.bytes(pair)) + ([code] if code else []) if c not in out]
    return {"checked": len(want), "equal": sum(x["pairs"] for x in out.values()), "init": out} if out else None
