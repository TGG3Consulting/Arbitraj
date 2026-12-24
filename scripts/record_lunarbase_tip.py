"""Предел чаевых LunarBase: смысл слова хранилища (решение 628, T628-01).

Что делает: на свежей цене читает слово WORD пула (младшие 64 бита — порог чаевых, старшие — крутизна надбавки) и
проверяет его поведением: котировка при чаевых до порога та же, выше — хуже; порог, сдвинутый подменой хранилища,
сдвигает и границу; крутизна 0 — надбавки нет. Не сошлось — ошибка, запись не пишется.
Кто вызывает: человек — вместе со сверкой новой реализации (record_lunarbase_impl.py):
  python scripts/record_lunarbase_tip.py <узел Base> <узел BSC>
Пишет tests/data/lunarbase_2026-12-24/tips.json (проверка — tests/lunar_tip_628.rs). Только чтение, без ключей.
"""
import json
import sys
import time

from record_lunarbase_impl import ROOT, WALLET, Chain, data, num

WORD = "0x9832e62c6c6e13b4465b385de9f563995a2974f4f839176dcccf0b12e5c11203"
LOW = 2**64 - 1


def fresh(c):
    """Последний блок, на котором цена площадки свежая."""
    while True:
        head = c.rpc("eth_getBlockByNumber", "latest", False)
        at = {"blockHash": head["hash"]}
        if int(c.rpc("eth_call", {"to": c.pool, "data": data("isFresh()")}, at), 16):
            return head, at
        time.sleep(2)


def record(c):
    head, at = fresh(c)
    base = int(head["baseFeePerGas"], 16)
    word = int(c.rpc("eth_getStorageAt", c.pool, WORD, at), 16)
    if not word:
        raise ValueError("слово предела чаевых пустое — раскладка хранилища другая")
    limit, slope = word & LOW, word >> 64

    def quote(tip, value):
        over = {c.pool: {"stateDiff": {WORD: "0x%064x" % value}}}
        return num(c.run(at, [c.quote("q", WALLET, True, 10**16)], tip, base, over)["q"])

    free, rows = quote(0, word), []
    for name, value in (("как в сети", word), ("порог втрое выше", slope << 64 | limit * 3), ("крутизна 0", limit)):
        edge, steep = value & LOW, value >> 64
        for tip in (0, limit, limit + 1, 3 * limit, 3 * limit + 1, 10 * limit):
            got = quote(tip, value)
            if (got < free) != (steep > 0 and tip > edge):
                raise ValueError(f"{name}, чаевые {tip}: {got} против {free} — смысл слова другой")
            rows.append(dict(case=name, word="0x%064x" % value, tip_wei=str(tip), quote=str(got)))
    return dict(chain_id=c.id, block=int(head["number"], 16), pool=c.pool, slot=WORD, word="0x%064x" % word,
                limit_wei=limit, slope=slope, quotes=rows)


if __name__ == "__main__":
    got = {n: record(Chain(n, url)) for n, url in zip(("base", "bsc"), sys.argv[1:3], strict=True)}
    out = ROOT / "tests/data/lunarbase_2026-12-24/tips.json"
    out.write_text(json.dumps(got, indent=1, ensure_ascii=False) + "\n", encoding="utf8")
    print({n: (r["block"], r["limit_wei"], r["slope"]) for n, r in got.items()})
