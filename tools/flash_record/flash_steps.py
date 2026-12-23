"""Файл: tools/flash_record/flash_steps.py
Что делает: решение 579, этап 4 (поручение координатора: круг с нативным шагом V4 параметрами, без зашитых адресов) —
  шаги исполнителя для живой симуляции заёмщика (flash_sim.py --step): разбор строки шага и кодирование
  execute(tokenIn, amountIn, tokenOut, minOut, deadline, (uint8 kind, address pool, address tokenIn, address tokenOut,
  uint16 shareBps, bytes data)[] steps) — сигнатура из contracts/out/ArbExecutor.abi (у движка v6 и фронта v7 та же,
  ArbExecutorV6Engine.sol:147-154). Строка шага: «kind:pool:tokenIn:tokenOut:shareBps:data», data — 0x… (готовые байты
  шага) или v4key=currency0,currency1,fee,tickSpacing,hooks — abi.encode(V4PoolKey) (IPools.sol:263-269; нативный ETH —
  currency0 = 0x0…0, tokenIn/tokenOut шага — обёртка и второй токен, проект 584) или
  infkey=currency0,currency1,hooks,poolManager,fee,parameters — abi.encode(InfPoolKey) (PancakeSwap Infinity, kind 20
  INF_CL / 21 INF_BIN, pool = Vault; IPools.sol, Engine.sol:809-823). Все адреса и числа — из параметров.
  Кредитор, чей контракт — pool шага (Uniswap V4 PoolManager, Vault Infinity и Balancer
  V2), бот не берёт (quote/flash_pick.rs busy,
  И4); Balancer V3 второй раз пускает (tests/data/flash_busy_2026-12-23); коллектор такую пару не отсеивает — проба пишет откат (why) и кредитор не принят этой записью.
Кто вызывает: tools/flash_record/flash_sim.py.
От чего зависит: word, bytes_arg, sel, abi_sig из flash_sim.py (передаются аргументами).
Ошибки: ValueError — строка шага не разобралась.
"""


def parse(text, word):
    """Строка шага → (kind, pool, tokenIn, tokenOut, shareBps, data hex без 0x)."""
    kind, pool, tin, tout, share, data = text.split(":", 5)
    if data.startswith("v4key="):
        c0, c1, fee, spacing, hooks = data[len("v4key="):].split(",")
        data = word(c0) + word(c1) + word(int(fee)) + word(int(spacing) % (1 << 256)) + word(hooks)
    elif data.startswith("infkey="):
        c0, c1, hooks, manager, fee, params = data[len("infkey="):].split(",")
        params = params[2:] if params.startswith("0x") else params
        if len(params) != 64:
            raise ValueError("infkey: parameters — bytes32 (64 hex)")
        bytes.fromhex(params)
        data = word(c0) + word(c1) + word(hooks) + word(manager) + word(int(fee)) + params.lower()
    else:
        data = data[2:] if data.startswith("0x") else data
        bytes.fromhex(data)
    return int(kind), pool, tin, tout, int(share), data


def execute(head, token, amount, min_out, deadline, steps, word, bytes_arg):
    """Данные execute(token, amount, token, min_out, deadline, steps): head — селектор (hex без 0x)."""
    elems = []
    for kind, pool, tin, tout, share, data in steps:
        elems.append(word(kind) + word(pool) + word(tin) + word(tout) + word(share) + word(6 * 32) + bytes_arg(data))
    offs, at = [], len(elems) * 32
    for e in elems:
        offs.append(word(at))
        at += len(e) // 2
    tail = word(len(elems)) + "".join(offs) + "".join(elems)
    return "0x" + head + word(token) + word(amount) + word(token) + word(min_out) + word(deadline) + word(6 * 32) + tail
