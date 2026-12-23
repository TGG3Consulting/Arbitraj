"""Файл: tools/arbitrum_record/v4live_hooks.py
Что делает: решение 585 ч. 4 (хвост Alphix, проект newfam §3, §10 R1) — закреплённые крючки Uniswap V4 для записи
  приёмки исполнителя (exec_v5_live.py / exec_v67_live.py через v4live_mgr.py). Пул V4 с крючком берётся в запись, только
  если крючок закреплён ролью «hook@<адрес>@<keccak кода>» (формат dex.launch_roles — как у бота, pools/launch_market.rs
  bound) и код крючка на блоке H даёт тот же keccak; иначе пул, как раньше, не берётся (причина — в skipped).
  Источники ролей (все вместе): аргумент --v4-hook-role (повторяемый); строки config/first_run_dex.json вида alphix_v4
  с dex.launch_roles; запись R1 tests/data/arbitrum_alphix_*/key.json (hook и hook_code.keccak — последняя по имени).
  Так симуляция шага UNI_V4 исполнителя на пуле Alphix попадает в summary.json (строка с hooks = крючок).
Кто вызывает: v4live_mgr.py (v4_inits, v4_pools), exec_v5_live.py (add_args).
От чего зависит: curve_crypto_rpc.py (keccak256), config/first_run_dex.json, tests/data. Ключей и транзакций нет.
"""

import glob
import json
import os

from curve_crypto_rpc import keccak256

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
_CACHE = {}


def add_args(ap):
    """Аргументы поиска пулов Uniswap V4 для exec_v5_live.py и exec_v67_live.py (общий parser). Ошибок нет."""
    ap.add_argument("--v4-blocks", type=int, default=20000000, help="окно поиска Initialize до H, блоков")
    ap.add_argument("--v4-scan", type=int, default=300, help="сколько пулов из событий проверить")
    ap.add_argument("--v4-hook-role", action="append", default=[],
                    help="закреплённый крючок V4 «hook@адрес@keccak» (как dex.launch_roles; ещё — справочник "
                         "alphix_v4 и запись R1)")


def s24(x):
    """int24 из младших 24 бит слова ABI. Ошибок нет."""
    x &= 0xFFFFFF
    return x - (1 << 24) if x >> 23 else x


def _parse(row):
    """«hook@адрес@keccak» → (адрес в нижнем регистре, keccak) или None (другая роль / неверный вид)."""
    parts = [x.strip() for x in str(row).split("@")]
    if len(parts) != 3 or parts[0] != "hook" or not parts[1].startswith("0x") or not parts[2].startswith("0x"):
        return None
    return parts[1].lower(), parts[2].lower()


def roles(a):
    """Закреплённые крючки: {адрес: keccak}. Принимает: аргументы записи (поле v4_hook_role — список строк).
    Ошибок нет (нечитаемые файлы и строки пропускаются)."""
    key = tuple(getattr(a, "v4_hook_role", None) or [])
    if key in _CACHE:
        return _CACHE[key]
    rows = list(key)
    try:
        with open(os.path.join(ROOT, "config", "first_run_dex.json"), encoding="utf-8") as fh:
            for e in json.load(fh):
                st = e.get("settings", {})
                if e.get("chain_id") == 42161 and st.get("dex.kind") == "alphix_v4":
                    rows += st.get("dex.launch_roles", []) or []
    except (OSError, ValueError):
        pass
    dirs = sorted(glob.glob(os.path.join(ROOT, "tests", "data", "arbitrum_alphix_*", "key.json")))
    if dirs:
        try:
            with open(dirs[-1], encoding="utf-8") as fh:
                k = json.load(fh)
            rows.append(f"hook@{k['hook']}@{k['hook_code']['keccak']}")
        except (OSError, ValueError, KeyError, TypeError):
            pass
    out = {}
    for r in rows:
        p = _parse(r)
        if p:
            out[p[0]] = p[1]
    _CACHE[key] = out
    return out


def pinned(a, hook):
    """Крючок закреплён ролью (адрес). Ошибок нет."""
    return hook.lower() in roles(a)


def code_ok(node, tag, p, a, skipped):
    """Пул без крючка — да; с крючком — keccak кода крючка на блоке H = закреплённому, иначе нет и причина в skipped.
    Ошибки: сетевые — как у node."""
    hook = p.get("hooks", "").lower()
    if not hook or int(hook, 16) == 0:
        return True
    c = node.ok("eth_getCode", [hook, tag])
    got = "0x" + keccak256(bytes.fromhex(c[2:])).hex()
    if got != roles(a).get(hook):
        skipped.append({"kind": 19, "pool_id": p.get("pid"), "why": f"крючок {hook}: keccak кода {got} ≠ роли hook"})
        return False
    return True
