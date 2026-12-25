"""Кому LunarBase отказывает и с кого берёт больше: прежняя и новая реализация на одном состоянии (смена 25.12.2026).

Что делает: на одном блоке подменяет хранилище и код и гоняет через обе реализации котировку и обмен X → Y: обычный
кошелёк; отправитель в чёрном списке; получатель в чёрном списке; то же с вызывающим из списка владельца (комиссия без
множителя); вызывающий и получатель — минимальный прокси EIP-1167; кошелёк с делегированием
EIP-7702. Плюс коды обеих реализаций с их библиотеками. Пишет, что вышло; выводы проверяет тест.
Кто вызывает: человек, вслед за record_lunarbase_impl.py:
  python scripts/record_lunarbase_rules.py <узел Base> <узел BSC>
Пишет DATA/rules.json и DATA/code.json (проверка — tests/lunarbase_impl_1225.rs). От чего зависит: record_lunarbase_impl.py, его записи
<сеть>.json (адреса реализаций). Только чтение, без ключей.
"""
import json
import sys
from collections import Counter

from eth_utils import keccak
from record_lunarbase_impl import DATA, SECOND, SLOT, WALLET, Chain, data
from record_lunarbase_tip import fresh

# Слова хранилища пула — рядом с порогом чаевых: списки «адрес → да»; найдены по коду библиотеки, проверены поведением.
TRUSTED, SENDERS, RECIPIENTS = ("0x9832e62c6c6e13b4465b385de9f563995a2974f4f839176dcccf0b12e5c112" + n for n in ("00", "02", "0b"))
CLONE = "0x363d3d373d3d3d363d73" + "11" * 20 + "5af43d82803e903d91602b57fd5bf3"
DELEGATED = "0xef0100" + "11" * 20
AMOUNT = {56: 10**16, 8453: 10**15}


def listed(slot, who):
    return {"0x" + keccak(bytes(12) + bytes.fromhex(who[2:]) + bytes.fromhex(slot[2:])).hex(): "0x" + "1".rjust(64, "0")}


def one(c, at, base, impl, marks, codes, to):
    """Котировка и обмен WALLET → `to` при подмене слов `marks` и кода `codes`."""
    over = {c.pool: {"stateDiff": {SLOT: "0x" + impl[2:].rjust(64, "0")} | marks}}
    over |= {a: {"code": code, "balance": hex(10**24)} for a, code in codes.items()}
    n = AMOUNT[c.id]
    swap = data("swapExactInNative(address,address,uint256,uint256)", ["address", "address", "uint256", "uint256"], [c.counter, to, 1, 2**48])
    got = c.run(at, [c.quote("quote", WALLET, True, n), ("sell", WALLET, c.pool, swap, n)], 0, base, over)
    return {k: dict(got=str(int(r["returnData"], 16)) if r["status"] == "0x1" else None, error=r["error"]) for k, r in got.items()}


def codes(c, at, name):
    """Коды {new, old: {address, code, libraries: [{address, code}]}}. Библиотека — адрес с кодом, который реализация кладёт
    в стек (PUSH20); порядок — как в коде реализации."""
    known, out = json.loads((DATA / f"{name}.json").read_text("utf8")), {}
    for side, key in (("new", "implementation"), ("old", "previous")):
        code = c.rpc("eth_getCode", known[key], at)
        raw = bytes.fromhex(code[2:])
        seen = Counter(raw[i + 1 : i + 21] for i in range(len(raw) - 20) if raw[i] == 0x73)
        found = [dict(address="0x" + a.hex(), code=c.rpc("eth_getCode", "0x" + a.hex(), at)) for a, n in seen.items() if n > 1]
        out[side] = dict(address=known[key], code=code, libraries=[x for x in found if len(x["code"]) > 1000])
        if not out[side]["libraries"]:
            raise ValueError(f"{known[key]}: библиотека не найдена")
    return out


def record(c, name):
    head, at = fresh(c)
    base = int(head["baseFeePerGas"], 16)
    known = json.loads((DATA / f"{name}.json").read_text("utf8"))
    cases = {
        "plain": ({}, {}, WALLET),
        "sender_listed": (listed(SENDERS, WALLET), {}, WALLET),
        "recipient_listed": (listed(RECIPIENTS, WALLET), {}, WALLET),
        "trusted": (listed(TRUSTED, WALLET), {}, WALLET),
        "trusted_recipient_listed": (listed(TRUSTED, WALLET) | listed(RECIPIENTS, WALLET), {}, WALLET),
        "caller_clone": ({}, {WALLET: CLONE}, WALLET),
        "recipient_clone": ({}, {SECOND: CLONE}, SECOND),
        "recipient_contract": ({}, {SECOND: "0x00"}, SECOND),
        "caller_delegated": ({}, {WALLET: DELEGATED}, WALLET),
    }
    rows = {k: {side: one(c, at, base, known[key], *v) for side, key in (("new", "implementation"), ("old", "previous"))} for k, v in cases.items()}
    return dict(chain_id=c.id, block=dict(number=int(head["number"], 16), hash=head["hash"]), amount=str(AMOUNT[c.id]), cases=rows), codes(c, at, name)


if __name__ == "__main__":
    got = {n: record(Chain(n, url), n) for n, url in zip(("base", "bsc"), sys.argv[1:3], strict=True)}
    out = {n: r[0] for n, r in got.items()}
    (DATA / "code.json").write_text(json.dumps({n: r[1] for n, r in got.items()}, indent=1) + "\n", encoding="utf8")
    (DATA / "rules.json").write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n", encoding="utf8")
    for n, r in out.items():
        print(n, r["block"]["number"])
        for k, v in r["cases"].items():
            print(f"  {k:26}", *(f"{s}: {v[s]['quote']['got']} / {v[s]['sell']['got']} {v[s]['sell']['error'] or ''} |" for s in ("old", "new")))
