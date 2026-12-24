"""Файл: tools/native_record/npools.py
Что делает: решение 584 — пулы с нативной currency0 (адрес 0) без крючка для записей З3 / ЗИ3 / З7 / ЗИ7: кандидаты —
  candidates.json (PoolId и резерв из открытого API GeckoTerminal, только для поиска; порядок — по резерву), остальное — с узла
  на закреплённом блоке: ключ (PositionManager.poolKeys / CL-, BinPoolManager.poolIdToPoolKey), keccak256 ключа = PoolId,
  currency0 = 0, hooks = 0; квотер менеджера; кредит события Swap менеджера. Формат пула — как v4live_mgr.py и
  tools/bsc_record/v5_bsc_cl.py (kind, fam, tokens, data, step_pool), tokens[0] — обёртка на месте 0x0, native = true.
Кто вызывает: tools/native_record/cells.py, scripts/record_v7_chain_live.py.
От чего зависит: nnode.py, tools/arbitrum_record/v4live_rpc.py.
Ошибки: StaleState и сетевые — как есть; негодный кандидат — (None, причина).
"""

import nnode  # noqa: F401
from curve_crypto_rpc import keccak256
from v4live_rpc import ZERO, adr, sel, sword, topic, w, word

KINDS = {"v4": 19, "infinity_cl": 20, "infinity_bin": 21}
SWAPS = {
    "v4": topic("Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24)"),
    "infinity_cl": topic("Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24,uint16)"),
    "infinity_bin": topic("Swap(bytes32,address,int128,int128,uint24,uint24,uint16)"),
}
V4_KEY, INF_KEY = "(address,address,uint24,int24,address)", "(address,address,address,address,uint24,bytes32)"


def read(node, tag, fam, cfg, pid, wnative=None, hooked=False):
    """Ключ пула и проверки. wnative — обёртка (нативный пул: currency0 = 0); None — пул двух ERC-20. hooked — брать только пулы с
    крючком (решение 617). Возвращает:
    (пул, None) или (None, причина)."""
    if fam == "v4":
        to, call, words, hook_at = cfg["position_manager"], sel("poolKeys(bytes25)") + pid[2:52].ljust(64, "0"), 5, 4
    else:
        to, call, words, hook_at = cfg["manager"], sel("poolIdToPoolKey(bytes32)") + pid[2:], 6, 2
    key, err = node.call(to, "0x" + call, tag)
    if not key or len(key) != 2 + 64 * words:
        return None, f"ключ не прочитан: {err or key}"
    if "0x" + keccak256(bytes.fromhex(key[2:])).hex() != pid.lower():
        return None, "keccak256 ключа ≠ PoolId (пул создан мимо PositionManager)"
    c0, c1, hooks = adr(key, 0), adr(key, 1), adr(key, hook_at)
    if (hooks != ZERO) != hooked:
        return None, f"крючок {hooks}"
    if (c0 == ZERO) != (wnative is not None):
        return None, f"currency0 {c0} — не тот вид пула"
    if fam != "v4" and adr(key, 3) != cfg["manager"].lower():
        return None, "poolManager ключа ≠ менеджеру"
    if wnative and c1 == wnative.lower():
        return None, "пул нативная монета / её обёртка — бот не берёт (pools/v4_native.rs substitute)"
    return dict(kind=KINDS[fam], fam=fam, pool_id=pid.lower(), tokens=[(wnative or c0).lower(), c1], hooks=hooks,
                native=wnative is not None, manager=cfg.get("vault", cfg["manager"]).lower(),
                pool_manager=cfg["manager"].lower(), step_pool=cfg.get("vault", cfg["manager"]).lower(),
                data=key, quoter=cfg["quoter"].lower()), None


def quote_call(pool, wallet, tin, tout, amount):
    """Вызов V4Quoter / CLQuoter / BinQuoter quoteExactInputSingle ({from, to, input}, разбор ответа)."""
    if [tin, tout] not in (pool["tokens"], pool["tokens"][::-1]):
        raise ValueError(f"{pool['pool_id']}: токены запроса — не пара пула")
    key, words = (V4_KEY, 5) if pool["fam"] == "v4" else (INF_KEY, 6)
    data = ("0x" + sel(f"quoteExactInputSingle(({key},bool,uint128,bytes))") + w(32) + pool["data"][2:]
            + w(int(tin == pool["tokens"][0])) + w(amount) + w(32 * (words + 3)) + w(0))
    return {"from": wallet, "to": pool["quoter"], "input": data}, lambda rd: word(rd, 0)


def quote_at(node, tag, pool, wallet, tin, tout, amount):
    """Квотер на закреплённом блоке: (выход, None) или (None, причина)."""
    c, dec = quote_call(pool, wallet, tin, tout, amount)
    r, e = node.call(c["to"], c["input"], tag, frm=wallet)
    return (dec(r), None) if r and len(r) >= 66 else (None, e or r)


def credit(pool, logs, tout):
    """Кредит выхода из единственного события Swap менеджера этого PoolId или None."""
    hit = [x for x in logs if x["address"].lower() == pool["pool_manager"]
           and x.get("topics", [])[:2] == [SWAPS[pool["fam"]], pool["pool_id"]]]
    if len(hit) != 1:
        return None
    a = [sword(hit[0]["data"], 0), sword(hit[0]["data"], 1)]
    side = pool["tokens"].index(tout)
    return dict(amount0=a[0], amount1=a[1], out_side=a[side]) if a[side] > 0 > a[1 - side] else None
