#!/usr/bin/env python3
"""Файл: scripts/record_mids_bsc.py
Что делает: решение 750 — запись трёх пулов случая SPCXB 28.12.2026 (597 покупок USDT → MARSCOIN → SPCXB, сорванных сборкой) на
  одном закреплённом блоке публичного узла BSC: состояние пулов и четыре сделки в eth_simulateV1 — покупка и продажа SPCXB одной
  долей через Universal Router PancakeSwap и двумя долями с общим пулом V2 через исполнитель v7 (код contracts/out/v7 подменой).
  У каждой сделки — минимум бота (допуск 0,5 %) и контроль: минимум = полученное проходит, + 1 откатывается. Другой маршрут не
  берётся: нет пула, квотера или исполнения — скрипт падает с причиной. Только чтение, ключей и транзакций нет.
  Пишет ПАПКУ: README.md, responses.json (tests/route_common), pools.json, cells.json, overrides.json, raw_rpc.json.gz, SHA256SUMS.
Кто вызывает: .github/workflows/record-mids-bsc.yml.
От чего зависит: tools/native_record/{mids, cells, nnode, v7meta}.py, scripts/record_native_ur_cells.py (адреса BSC).
"""

import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "tools/native_record"), str(ROOT / "scripts")]
import nnode  # noqa: E402
import cells  # noqa: E402
import mids  # noqa: E402
import v4live_slots as slots  # noqa: E402
import v7meta  # noqa: E402
from curve_crypto_rpc import keccak256  # noqa: E402
from record_native_ur_cells import NETS  # noqa: E402
from v4live_rpc import MAXU, ad, parse_call, sel, uint_of, w, word  # noqa: E402

USDT, MARS, SPCXB = ("0x55d398326f99059ff775485246999027b3197955", "0xfe189e97832da1573e4e4ff034f4ffc3a15c7777",
                     "0xbe9d156892e55e7154bcd3cb0fea677f9d3103e1")
CAKE, UNI = NETS["bsc_infinity"], NETS["bsc_uniswap"]
# Держатель SPCXB для продажи: хранилище WooFi (пулы маршрута не тронуты).
HOLDER = "0x5520385bfcf07ec87c4c53a7d8d65595dff69fa4"
POOLS = {
    "pcs": dict(tag="MARS-USDT pcs_v3", fam="v3", pool_id="0x14ca9d552ed2cf0d5dfd1f89bc6793a464e2ed16", factory=CAKE["v3_factory"],
                quoter=CAKE["v3_quoter"], lens="0x9a489505a00ce272eaa5e07dba6491314cae3796"),
    "uni": dict(tag="MARS-USDT uni_v3", fam="v3", pool_id="0xeee6c8b83be11e53388227f161ba9c0962e785df", factory=UNI["v3_factory"],
                quoter=UNI["v3_quoter"], lens="0xd9270014d396281579760619ccf4c3af0501a47c"),
    "v2": dict(tag="MARS-SPCXB v2", fam="v2", pool_id="0x94f3ed36706c746ad59fadcaf271b7431ab1d8f1",
               factory="0xca143ce32fe78f1f7019d7d551a6402fc5350c73"),
}
ONE = 4_576 * 10**15  # объём первого примера, SPCXB
TWO = 4_3358 * 10**14, 2282 * 10**14  # доли второго примера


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


def tax(node, tag, c, tin, tout, amount, holder):
    """Налог общего пула V2 на стороне tin → tout: один обмен через Universal Router, «квотер − пришло» на кошельке."""
    who, p, name = c["wallet"], POOLS["v2"], f"налог {tin[:6]} → {tout[:6]}"
    q = mids.quote(node, tag, p, tin, tout, amount, True)
    setup = wallet_calls(c, tin, amount, c["router"], "ur", holder)
    bal = {"from": who, "to": tout, "input": "0x" + sel("balanceOf(address)") + ad(who)}
    swap = {"from": who, "to": c["router"], "input": mids.ur_data(c, ([(p, tin, tout)], amount, [q], [q]), 0, 1)}
    res, err = node.simulate(tag, c["overrides"], setup + [bal, swap, bal])
    if res is None:
        raise RuntimeError(f"{name}: eth_simulateV1: {err}")
    done(name, res, len(setup))
    x = parse_call(res[-2])
    if not x["status"]:
        raise RuntimeError(f"{name}: {x['revert']} {x['error']}")
    got = uint_of(res[-1]) - uint_of(res[-3])
    row = dict(token_in=tin, token_out=tout, amount_in=str(amount), quoter=str(q), got=str(got), pct=mids.tax_pct(q, got))
    print(name, row, flush=True)
    return row


def trade(node, tag, c, name, found, via, spent):
    """Сделка: минимум бота → получено; затем + 1 (откат) и ровно полученное (проходит). Возвращает строку cells.json."""
    who, tin, tout = c["wallet"], found[0][0][0][1], found[0][0][-1][2]
    to = c["router"] if via == "ur" else c["executor"]
    setup = wallet_calls(c, tin, spent, to, via, None if tin == USDT else HOLDER)
    bal = [{"from": who, "to": t, "input": "0x" + sel("balanceOf(address)") + ad(o)}
           for t, o in ((tout, who), (tin, who), (tin, to), (tout, to), (MARS, to))]
    base = 0 if tout != USDT else c["usdt"]
    data = lambda m: mids.ur_data(c, found[0], base, m) if via == "ur" else mids.exec_data(c, found, m)

    def run(mins):
        sent = [{"from": who, "to": to, "input": data(m)} for m in mins]
        res, err = node.simulate(tag, c["overrides"], setup + bal + sent + bal)
        if res is None:
            raise RuntimeError(f"{name}: eth_simulateV1: {err}")
        n = len(setup)
        done(name, res, n)
        before, after = ([uint_of(r) for r in res[i:i + 5]] for i in (n, len(res) - 5))
        return [parse_call(r) for r in res[n + 5:-5]], before, after, sent[0]["input"]
    (bot,), before, after, sent = run([None])
    if not bot["status"] or before[0] != base:
        raise RuntimeError(f"{name}: обмен с минимумом бота: {bot['revert']} {bot['error']}, база {before[0]} / {base}")
    got = after[0] - before[0]
    (above, exact), _, last, _ = run([got + 1, got])
    row = dict(name=name, via=via, side="buy" if tin == USDT else "sell", token_in=tin, token_out=tout, base=str(base),
               legs=[dict(pools=[p["pool_id"] for p, _, _ in s], tokens=[s[0][1]] + [b for _, _, b in s], amount_in=str(a),
                          quoted=[str(x) for x in q], expected=[str(x) for x in e]) for s, a, q, e in found],
               input=sent, input_exact=data(got), spent=str(before[1] - after[1]), got=str(got),
               left=[str(x) for x in after[2:]], gas=bot["gasUsed"], swaps=mids.swaps(bot["logs"], {p["pool_id"] for p in POOLS.values()}),
               exact_status=exact["status"], exact_got=str(last[0] - base), above_status=above["status"], above_revert=above["revert"])
    print({k: v for k, v in row.items() if not k.startswith("input")}, flush=True)
    if (exact["status"], above["status"], row["exact_got"]) != (1, 0, row["got"]):
        raise RuntimeError(f"{name}: контроль минимума не сошёлся")
    return row


def phase(node, c):
    """Фаза состояния на закреплённом блоке."""
    def body(header, tag):
        who, x = (cells.adr_of(f"arb.750.bsc.{n}") for n in ("wallet", "executor"))
        c.update(wallet=who, executor=x, deadline=int(header["timestamp"], 16) + 300, usdt=10**22)
        state = []
        for k, p in POOLS.items():
            mids.read(node, tag, p, (MARS, SPCXB) if k == "v2" else (USDT, MARS), state)
        dec = {t: word(mids.ask(node, tag, t, "decimals()"), 0) for t in (USDT, MARS, SPCXB)}
        hashes = {p["pool_id"]: "0x" + keccak256(bytes.fromhex(node.ok("eth_getCode", [p["pool_id"], tag])[2:])).hex() for p in POOLS.values()}
        s, err = slots.find(node, tag, USDT, who, x)
        if err:
            raise RuntimeError(f"слоты USDT: {err}")
        have = slots.balance_of(node, tag, USDT, who)
        c["overrides"], err = slots.overrides(node, tag, {USDT: s}, who, x, {USDT: c["usdt"] - have})
        if err:
            raise RuntimeError(err)
        parts = v7meta.artefacts("v7")
        made = ["0x" + keccak256(bytes.fromhex("d694" + x[2:] + n))[-20:].hex() for n in ("01", "02")]
        front = {"0x" + w(i): "0x" + ad(v) for i, v in enumerate((who, CAKE["wnative"], *made))}
        c["overrides"].update({x: {"code": parts[0][2], "stateDiff": front}, **{m: {"code": p[2]} for m, p in zip(made, parts[1:], strict=True)}})
        v2, unit = POOLS["v2"], 10 ** (18 - dec[SPCXB])
        buy = lambda k: [(POOLS[k], USDT, MARS), (v2, MARS, SPCXB)]
        sell = lambda k: [(v2, SPCXB, MARS), (POOLS[k], MARS, USDT)]
        one, two, rows = ONE // unit, [q // unit for q in TWO], []
        # Стороны записи (MARSCOIN, SPCXB): sell — MARSCOIN → SPCXB (покупка SPCXB), buy — SPCXB → MARSCOIN (продажа SPCXB).
        taxes = dict(sell=tax(node, tag, c, MARS, SPCXB, 10 ** (dec[MARS] + 3), POOLS["pcs"]["pool_id"]),
                     buy=tax(node, tag, c, SPCXB, MARS, one // 4, HOLDER))
        kept = {True: mids.keep(taxes["buy"]["pct"]), False: mids.keep(taxes["sell"]["pct"])}
        for name, plan, via in (
            ("покупка, одна доля", [(buy("pcs"), one, False)], "ur"), ("продажа, одна доля", [(sell("pcs"), one, True)], "ur"),
            ("покупка, две доли", [(buy("pcs"), two[0], False), (buy("uni"), two[1], False)], "exec"),
            ("продажа, две доли", [(sell("pcs"), two[0], True), (sell("uni"), two[1], True)], "exec")):
            found = mids.legs(node, tag, plan, v2, kept[plan[0][2]])
            # Продажа платит весь объём: налог бот списывает только в расчёте.
            found = [(s, q if x else a, seen, e) for (s, a, seen, e), (_, q, x) in zip(found, plan)]
            rows.append(trade(node, tag, c, name, found, via, sum(x[1] for x in found)))
        return dict(taxes=taxes, state=state, rows=rows, decimals=dec, code=hashes)
    return body


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--rpc", default=CAKE["rpc"])
    ap.add_argument("--rps", type=float, default=4.0)
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()
    c = dict(CAKE)
    node = nnode.Node(a.rpc, a.rps, 20)
    header, rec = nnode.pinned(node, 56, phase(node, c))
    text = (
        f"# Решение 750 — USDT ↔ MARSCOIN ↔ SPCXB на живых пулах BSC\n\n- chainId: 56\n- Блок {int(header['number'], 16)}, хеш "
        f"`{header['hash']}`, время {int(header['timestamp'], 16)} (finalized)\n- Узел: {node.url} ({header['client']}) — публичный\n"
        f"- universal_router: {c['router']}\n- permit2: {c['permit2']}\n- Кошелёк `{c['wallet']}`, исполнитель `{c['executor']}` (адреса из "
        "хеша, ключа нет), код исполнителя — contracts/out/v7\n- Источник: `scripts/record_mids_bsc.py`\n\n"
        "Это новое состояние пулов, не блок сорванных сделок 28.12.2026. responses.json — состояние (tests/route_common load); cells.json — "
        "сделки: input — данные с минимумом бота (допуск 0,5 %), input_exact — с минимумом = полученному (прошло), above_* — минимум + 1 "
        "(откат), quoted — выходы шагов по квотерам на расчётный вход бота (налог пула учтён), swaps — пулы по порядку событий обмена, left — остатки входа, выхода и промежуточной на "
        "роутере / исполнителе. pools.json taxes — налог общего пула V2 по сторонам: один обмен, «квотер − пришло». SPCXB продажи переведены кошельку от хранилища WooFi в той же симуляции. Транзакций нет.\n")
    pools = dict(pools=POOLS, taxes=rec["taxes"], decimals=rec["decimals"], code_keccak=rec["code"], block=int(header["number"], 16),
                 timestamp=int(header["timestamp"], 16), wallet=c["wallet"], executor=c["executor"], deadline=c["deadline"])
    nnode.write(a.out, dict(responses={"results": rec["state"]}, pools=pools, cells=rec["rows"], overrides=c["overrides"]), text, node.log)
    print(a.out)


if __name__ == "__main__":
    main()
