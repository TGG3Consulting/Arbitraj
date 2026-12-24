"""Файл: tools/native_record/urenc.py
Что делает: решение 584 (З3, ЗИ3) — данные Universal Router для клеток нативного шага, как их строит бот
  (src/venues/bsc_dex/exec/swap_v4_native.rs, swap_v2v3.rs, plan.rs data, ur_tip.rs with_payment); тест
  tests/v4native_584_ur_record.rs сверяет с ботом байт в байт. Обёртка (WETH / WBNB) — вход и выход, value = 0.
  Команды: V3_SWAP_EXACT_IN 0x00, PERMIT2_TRANSFER_FROM 0x02, TRANSFER 0x05, WRAP_ETH 0x0b, UNWRAP_WETH 0x0c,
  BALANCE_CHECK_ERC20 0x0e, V4_SWAP / INFI_SWAP 0x10; действия: SWAP_EXACT_IN_SINGLE 0x06, BIN_SWAP_EXACT_IN_SINGLE 0x1c,
  SETTLE 0x0b, SETTLE_ALL 0x0c, TAKE 0x0e, TAKE_ALL 0x0f (источники — шапки exec/swap_v4_native.rs и exec/ur.rs).
Кто вызывает: tools/native_record/cells.py.
От чего зависит: nnode.py (путь к v4live_rpc.py).
Ошибок нет: чистые функции (hex без 0x внутри, 0x… — готовые данные).
"""

import nnode  # noqa: F401 — добавляет tools/arbitrum_record в путь
from v4live_rpc import ZERO, ad, sel, w

THIS = "0x" + "0" * 39 + "2"  # ADDRESS_THIS
BALANCE = 1 << 255  # CONTRACT_BALANCE
V3_IN, P2_FROM, TRANSFER, WRAP, UNWRAP, CHECK, V4 = 0x00, 0x02, 0x05, 0x0B, 0x0C, 0x0E, 0x10
SWAP_SINGLE, BIN_SINGLE, SETTLE, SETTLE_ALL, TAKE, TAKE_ALL = 0x06, 0x1C, 0x0B, 0x0C, 0x0E, 0x0F


def raw_bytes(h):
    """bytes ABI: длина и данные с дополнением."""
    b = bytes.fromhex(h)
    return w(len(b)) + b.hex() + "00" * ((-len(b)) % 32)


def raw_list(items):
    """bytes[] ABI: длина, смещения, элементы."""
    bodies = [raw_bytes(i) for i in items]
    offs, cur = [], 32 * len(items)
    for b in bodies:
        offs.append(cur)
        cur += len(b) // 2
    return w(len(items)) + "".join(w(o) for o in offs) + "".join(bodies)


def execute(cmds, deadline):
    """execute(bytes,bytes[],uint256) из [(команда, вход)]."""
    c = raw_bytes("".join("%02x" % k for k, _ in cmds))
    return ("0x" + sel("execute(bytes,bytes[],uint256)") + w(96) + w(96 + len(c) // 2) + w(deadline) + c
            + raw_list([i for _, i in cmds]))


def v3(tin, fee, tout, to, amount, minimum, hop):
    """V3_SWAP_EXACT_IN от кошелька (payerIsUser = true); hop — UR 2.1.1+ (пустой массив minHopPriceX36)."""
    path = tin[2:].lower() + fee.to_bytes(3, "big").hex() + tout[2:].lower()
    p = raw_bytes(path)
    head = 32 * (6 if hop else 5)
    return (V3_IN, ad(to) + w(amount) + w(minimum) + w(head) + w(1) + (w(head + len(p) // 2) if hop else "") + p
            + (w(0) if hop else ""))


def single(pool, pay_native, amount, minimum, hop):
    """ExactInputSingleParams: ключ пула как есть, zeroForOne = платим нативной, hookData пусто."""
    body = pool["data"][2:] + w(int(pay_native)) + w(amount) + w(minimum) + (w(0) if hop and pool["fam"] == "v4" else "")
    return w(32) + body + w(len(body) // 2 + 32) + w(0)


def v4(acts):
    """Команда V4_SWAP из действий [(действие, вход)]."""
    codes = raw_bytes("".join("%02x" % a for a, _ in acts))
    return (V4, w(64) + w(64 + len(codes) // 2) + codes + raw_list([p for _, p in acts]))


def native_step(pool, wnative, token, pay_native, amount, minimum, ends, wallet, hop):
    """Команды нативного шага (четыре клетки exec/swap_v4_native.rs). ends — (платит кошелёк, получает кошелёк)."""
    first, last = ends
    act = BIN_SINGLE if pool["fam"] == "infinity_bin" else SWAP_SINGLE
    out = []
    if pay_native:
        if first:
            out.append((P2_FROM, ad(wnative) + ad(THIS) + w(amount)))
        out.append((UNWRAP, ad(THIS) + w(amount if first else 0)))
        take = (TAKE_ALL, ad(token) + w(minimum)) if last else (TAKE, ad(token) + ad(THIS) + w(0))
        acts = [(SETTLE, ad(ZERO) + w(BALANCE) + w(0)), (act, single(pool, True, 0, minimum, hop)), take]
    else:
        take = (TAKE, ad(ZERO) + ad(THIS) + w(0))
        if first:
            acts = [(act, single(pool, False, amount, minimum, hop)), (SETTLE_ALL, ad(token) + w(amount)), take]
        else:
            acts = [(SETTLE, ad(token) + w(BALANCE) + w(0)), (act, single(pool, False, 0, minimum, hop)), take]
    out.append(v4(acts))
    if not pay_native:
        out.append((WRAP, ad(wallet if last else THIS) + w(BALANCE)))
    return out


def glue(cmds):
    """Решение 617: соседние нативные шаги без оборота — WRAP_ETH(роутер, всё) + UNWRAP_WETH(роутер, 0) между двумя V4_SWAP
    убираются: TAKE(0x0, роутер) первого → SETTLE(0x0, весь баланс) второго (как exec/chain_native.rs join)."""
    out, pair = [], [(WRAP, ad(THIS) + w(BALANCE)), (UNWRAP, ad(THIS) + w(0))]
    for c in cmds:
        if c == pair[1] and out and out[-1] == pair[0]:
            out.pop()
        else:
            out.append(c)
    return out


def check(wallet, token, minimum):
    """BALANCE_CHECK_ERC20(кошелёк, токен, минимум баланса)."""
    return (CHECK, ad(wallet) + ad(token) + w(minimum))


def tip(payee, wei):
    """TRANSFER(нативная, получатель, сумма) — платёж ur_tip.rs первой командой."""
    return (TRANSFER, ad(ZERO) + ad(payee) + w(wei))
