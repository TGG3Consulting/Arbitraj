"""Файл: scripts/record_v4_native_ur.py
Что делает: этап 1 приёмки пулов Uniswap V4 с нативной монетой (currency0 = адрес 0) на Base / Ethereum —
  T-POOLS-V4-NATIVE-EXEC (docs/TASKS.md). Своим узлом на закреплённом блоке H записывает:
  - ключ пула у PositionManager (poolKeys по первым 25 байтам PoolId), keccak256 ключа = PoolId, currency0 = 0,
    ликвидность StateView.getLiquidity;
  - путь Universal Router своей сети (команда V4_SWAP 0x10) с нативной валютой в обе стороны, каждый случай — одна
    eth_simulateV1 поверх H (validation false: газ не списывается, разница нативного баланса = value):
    «покупка нативной» — встречный токен ключа (currency1, например USDC) кошелька через Permit2 →
    [SWAP_EXACT_IN_SINGLE, SETTLE_ALL(токен), TAKE_ALL(0x0, минимум)],
    нативная монета приходит прямо на кошелёк; «продажа нативной» — value = сумма →
    [SWAP_EXACT_IN_SINGLE, SETTLE_ALL(0x0, сумма), TAKE_ALL(токен, минимум)];
    в той же симуляции до обмена — V4Quoter.quoteExactInputSingle, до и после — balanceOf встречного токена и
    Multicall3.getEthBalance кошелька и роутера (остаток у роутера должен быть 0);
  - отрицательный контроль: минимум = квотер + 1 — откат.
  Запуск из корня репозитория: python scripts/record_v4_native_ur.py base <PoolId> [<PoolId> …] [--rpc URL]
  Пишет tests/data/v4_native_ur_<сеть>_<дата блока>/: keys.json, summary.json, simulation_rpc.json, README.md.
  Ключей и подписей нет: кошелёк — адрес из хеша, балансы и разрешения — подмена состояния (stateOverrides),
  каждая подмена сверяется вызовом (balanceOf / allowance) до записи.
Кто вызывает: человек / CI с доступом к узлу сети.
От чего зависит: tools/arbitrum_record/v4live_rpc.py (Node, кодирование), v4live_slots.py (слоты ERC-20),
  config/first_run_dex.json (адреса профиля uniswap_v4 и dex.multicall3 своей сети),
  tests/data/first_run_dex_2026-11-26/<сеть>.json (адрес узла по умолчанию).
Официальные источники (сверить строки при приёмке, решение 23):
  v4-periphery src/libraries/Actions.sol (SWAP_EXACT_IN_SINGLE 0x06, SETTLE_ALL 0x0c, TAKE_ALL 0x0f);
  src/base/DeltaResolver.sol _settle (нативная валюта: poolManager.settle{value: amount}() из баланса роутера);
  v4-core PoolManager.sol take (нативная — перевод получателю); universal-router Commands.sol (V4_SWAP = 0x10),
  UniversalRouter.execute(bytes,bytes[],uint256) payable; Permit2 AllowanceTransfer.allowance (owner, token, spender);
  формат ExactInputSingleParams по версии роутера — как exec/swap_v4.rs (2.1.1+ — с minHopPriceX36).
"""
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools/arbitrum_record"))
import v4live_slots as slots
from v4live_rpc import Node, ZERO, ad, adr, keccak256, parse_call, sel, sword, w, word

V4_SWAP, SWAP_IN_SINGLE, SETTLE_ALL, TAKE_ALL = "10", 0x06, 0x0C, 0x0F


def _bytes(h):
    """bytes ABI: длина + данные с дополнением. Принимает hex без 0x."""
    raw = bytes.fromhex(h)
    return w(len(raw)) + raw.hex() + "00" * ((-len(raw)) % 32)


def _list(items):
    """bytes[] ABI: длина, смещения от начала данных, элементы. Принимает hex без 0x."""
    bodies = [_bytes(i) for i in items]
    offs, cur = [], 32 * len(items)
    for b in bodies:
        offs.append(cur)
        cur += len(b) // 2
    return w(len(items)) + "".join(w(o) for o in offs) + "".join(bodies)


def key_words(k):
    """PoolKey (currency0, currency1, fee, tickSpacing, hooks) — 5 слов. tickSpacing — int24 со знаком."""
    return ad(k[0]) + ad(k[1]) + w(k[2]) + w(k[3] % (1 << 256)) + ad(k[4])


def single(k, zf, amount, minimum, hop):
    """abi.encode(ExactInputSingleParams) — со смещением структуры (динамическая: hookData)."""
    head = key_words(k) + w(int(zf)) + w(amount) + w(minimum) + (w(0) if hop else "")
    head += w((len(head) // 2) + 32)
    return w(32) + head + w(0)


def ur_execute(k, zf, amount, minimum, tin, tout, deadline, hop):
    """UniversalRouter.execute(bytes, bytes[], uint256): одна команда V4_SWAP. Возвращает calldata."""
    actions = "%02x%02x%02x" % (SWAP_IN_SINGLE, SETTLE_ALL, TAKE_ALL)
    params = [single(k, zf, amount, minimum, hop), ad(tin) + w(amount), ad(tout) + w(minimum)]
    v4in = w(64) + w(64 + len(_bytes(actions)) // 2) + _bytes(actions) + _list(params)
    cmd = _bytes(V4_SWAP)
    head = w(96) + w(96 + len(cmd) // 2) + w(deadline)
    return "0x" + sel("execute(bytes,bytes[],uint256)") + head + cmd + _list([v4in])


def quote(quoter, k, zf, amount):
    """V4Quoter.quoteExactInputSingle(((key), zeroForOne, exactAmount, hookData)) — вызов (to, input)."""
    s = "quoteExactInputSingle(((address,address,uint24,int24,address),bool,uint128,bytes))"
    body = key_words(k) + w(int(zf)) + w(amount) + w(8 * 32) + w(0)
    return {"to": quoter, "input": "0x" + sel(s) + w(32) + body}


def permit2_slot(owner, token, spender):
    """Слот Permit2.allowance[owner][token][spender] (mapping в слоте 1 — сверяется вызовом allowance)."""
    s = keccak256(bytes.fromhex(ad(owner) + w(1))).hex()
    s = keccak256(bytes.fromhex(ad(token) + s)).hex()
    return "0x" + keccak256(bytes.fromhex(ad(spender) + s)).hex()


def profile_of(network):
    """Адреса профиля uniswap_v4 и Multicall3 сети из config/first_run_dex.json. Ошибка — KeyError / StopIteration."""
    cfg = json.loads((ROOT / "config/first_run_dex.json").read_text("utf8"))
    rows = [p["settings"] for p in cfg if p["network"] == network]
    v4 = next(s for s in rows if s.get("dex.kind") == "uniswap_v4")
    mc = next(s["dex.multicall3"] for s in rows if s.get("dex.multicall3"))
    return v4, mc


def case(node, tag, ov, ctx, k, zf, amount, minimum, tin, tout, value):
    """Одна симуляция: балансы до, квотер, обмен через роутер, балансы после. Возвращает разобранные вызовы."""
    who, ur, mc, token = ctx["who"], ctx["ur"], ctx["mc"], k[1]
    eth = lambda a: {"from": who, "to": mc, "input": "0x" + sel("getEthBalance(address)") + ad(a)}
    erc = lambda a: {"from": who, "to": token, "input": "0x" + sel("balanceOf(address)") + ad(a)}
    q = quote(ctx["quoter"], k, zf, amount)
    trade = {"from": who, "to": ur, "value": hex(value), "gas": hex(3_000_000),
             "input": ur_execute(k, zf, amount, minimum, tin, tout, ctx["deadline"], ctx["hop"])}
    names = [("eth_before", eth(who)), ("token_before", erc(who)), ("quote", dict(q, **{"from": who})),
             ("trade", trade), ("eth_after", eth(who)), ("token_after", erc(who)),
             ("router_eth", eth(ur)), ("router_token", erc(ur))]
    res, err = node.simulate(tag, ov, [c for _, c in names])
    if err:
        raise RuntimeError(f"eth_simulateV1: {err}")
    return {n: parse_call(r) for (n, _), r in zip(names, res, strict=True)}


def read_key(node, tag, v4, pid):
    """Ключ пула у PositionManager с проверками (PoolId, currency0 = 0, ликвидность). Ошибка — ValueError."""
    key = node.ok("eth_call", [{"to": v4["dex.position_manager"],
                                "data": "0x" + sel("poolKeys(bytes25)") + pid[2:52].ljust(64, "0")}, tag])
    if "0x" + keccak256(bytes.fromhex(key[2:])).hex() != pid.lower():
        raise ValueError(f"{pid}: keccak256 ключа ≠ PoolId")
    c0, c1, fee, sp, hooks = adr(key, 0), adr(key, 1), word(key, 2), sword(key, 3), adr(key, 4)
    if c0 != ZERO:
        raise ValueError(f"{pid}: currency0 {c0} — не нативная валюта")
    liq = node.ok("eth_call", [{"to": v4["dex.state_view"], "data": "0x" + sel("getLiquidity(bytes32)") + pid[2:]}, tag])
    return [c0, c1, fee, sp, hooks], {"pool_id": pid, "poolKey": key, "liquidity": liq}


def fund(node, tag, token, who, ur, permit2):
    """Подмена состояния кошелька: токен (баланс + сумма, разрешение Permit2), разрешение Permit2 → роутер, нативный
    баланс. Каждая подмена сверяется вызовом. Возвращает: (stateOverrides, суммы входа 1 и 100 единиц токена).
    Ошибка — ValueError."""
    dec = word(node.ok("eth_call", [{"to": token, "data": "0x" + sel("decimals()")}, tag]), 0)
    sizes = [10**dec, 100 * 10**dec]
    found, err = slots.find(node, tag, token, who, permit2)
    if err:
        raise ValueError(f"{token}: {err}")
    ov, err = slots.overrides(node, tag, {token: found}, who, permit2, {token: max(sizes)})
    if err:
        raise ValueError(err)
    ov[permit2] = {"stateDiff": {permit2_slot(who, token, ur): "0x" + w(((1 << 160) - 1) | ((2**48 - 1) << 160))}}
    ov[who] = {"balance": hex(10**21)}
    got = node.ok("eth_call", [{"to": permit2, "data": "0x" + sel("allowance(address,address,address)") + ad(who)
                                + ad(token) + ad(ur)}, tag, ov])
    if word(got, 0) != (1 << 160) - 1:
        raise ValueError(f"Permit2: подмена разрешения не подтверждена ({got})")
    return ov, sizes


def record(network, pids, rpc):
    """Записывает обе стороны и отрицательный контроль по каждому пулу. Ошибки — исключение как есть."""
    v4, mc = profile_of(network)
    evidence = json.loads((ROOT / f"tests/data/first_run_dex_2026-11-26/{network}.json").read_text("utf8"))
    node = Node(rpc or evidence["endpoint"])
    if int(node.ok("eth_chainId", []), 16) != evidence["chain_id"]:
        raise ValueError("Узел другой сети")
    head = node.ok("eth_getBlockByNumber", ["latest", False])
    tag = {"blockHash": head["hash"]}
    ur, permit2 = v4["dex.universal_router"].lower(), v4["dex.permit2"].lower()
    who = "0x" + keccak256(f"arb.v4native.{network}.wallet".encode()).hex()[-40:]
    ver = tuple(int(x) for x in v4["dex.universal_router_version"].split("."))
    ctx = dict(who=who, ur=ur, mc=mc, quoter=v4["dex.quoter"], hop=ver >= (2, 1, 1),
               deadline=int(head["timestamp"], 16) + 600)
    keys, rows = [], []
    for pid in pids:
        k, seen = read_key(node, tag, v4, pid)
        keys.append(seen)
        ov, sizes = fund(node, tag, k[1], who, ur, permit2)
        for amount in sizes:
            q = node.ok("eth_call", [dict(quote(ctx["quoter"], k, False, amount), **{"from": who}), tag])
            out = word(q, 0)
            sq = word(node.ok("eth_call", [dict(quote(ctx["quoter"], k, True, out), **{"from": who}), tag]), 0)
            row = dict(pool=pid, token=k[1], token_in=str(amount), quote_buy_h=str(out), quote_sell_h=str(sq))
            # Покупка нативной: токен → 0x0 (zeroForOne = false); продажа: 0x0 → токен, value = сумма.
            row["buy"] = case(node, tag, ov, ctx, k, False, amount, out, k[1], ZERO, 0)
            row["buy_above"] = case(node, tag, ov, ctx, k, False, amount, out + 1, k[1], ZERO, 0)
            row["sell"] = case(node, tag, ov, ctx, k, True, out, sq, ZERO, k[1], out)
            row["sell_above"] = case(node, tag, ov, ctx, k, True, out, sq + 1, ZERO, k[1], out)
            rows.append(row)
            print(network, pid, amount, [(n, row[n]["trade"]["status"]) for n in ("buy", "buy_above", "sell",
                                                                                 "sell_above")], flush=True)
    folder = ROOT / "tests/data" / f"v4_native_ur_{network}_{int(head['number'], 16)}"
    folder.mkdir(parents=True, exist_ok=True)
    dump = lambda n, d: (folder / n).write_text(json.dumps(d, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    dump("keys.json", keys)
    dump("summary.json", rows)
    dump("simulation_rpc.json", [r for r in node.log if r.get("method") == "eth_simulateV1"])
    (folder / "README.md").write_text(
        f"# Uniswap V4 с нативной монетой · Universal Router · {network}\n\n- Блок {int(head['number'], 16)}, хеш "
        f"`{head['hash']}`\n- RPC: {node.url}\n- Роутер `{ur}` версии {v4['dex.universal_router_version']}, "
        f"кошелёк симуляции `{who}`\n- Источник: `scripts/record_v4_native_ur.py`\n\nКаждый случай — одна eth_simulateV1 "
        "поверх блока: балансы до, квотер, обмен, балансы после, остатки роутера. buy/sell — минимум = квотер, "
        "*_above — минимум = квотер + 1 (ожидается откат). T-POOLS-V4-NATIVE-EXEC, docs/TASKS.md.\n", encoding="utf8")


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if not a.startswith("--rpc")]
    rpc = next((a.split("=", 1)[1] for a in sys.argv[1:] if a.startswith("--rpc=")), None)
    if len(args) < 2 or not (ROOT / f"tests/data/first_run_dex_2026-11-26/{args[0]}.json").exists():
        raise SystemExit("python scripts/record_v4_native_ur.py base|ethereum <PoolId> [...] [--rpc=URL]")
    record(args[0], args[1:], rpc)
