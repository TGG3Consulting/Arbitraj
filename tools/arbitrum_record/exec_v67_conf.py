"""Файл: tools/arbitrum_record/exec_v67_conf.py
Что делает: решение 585 — настройка записи приёмки v6/v7 (exec_v67_live.py) без адресов в коде:
  addresses — адреса DEX сети из config/first_run_dex.json (строки chain_id сети без пометки «требует проверки узлом»,
  ровно одна строка на вид) и обёртка из config/first_run.toml (dex.native_wrapped, Venue площадки сети);
  apply — те же поля аргументов, что у exec_v5_live.py; build — сборка contracts/out/<версия>: SHA-256 по манифесту
  ArbExecutor.sha256, модули конструктора по слотам ArbExecutor.layout.json и адресам CREATE(X, n); place — эти
  модули в подмену состояния X.
Кто вызывает: exec_v67_live.py; test_recorders_585.py (на справочнике и сборке v6 репозитория, CI «Tests (parallel)», lib).
От чего зависит: curve_crypto_rpc.py (keccak256), стандартная библиотека.
Ошибки: ValueError с причиной (нет строки вида, две строки вида, нет обёртки, нет сборки, хеш не совпал).
"""

import hashlib
import json
import os
import re

from curve_crypto_rpc import keccak256

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
UNVERIFIED = "требует проверки узлом"
# Модули конструктора: имя слота в ArbExecutor.layout.json → (файл runtime, номер CREATE исполнителя).
# contracts/ArbExecutorV6.sol и ArbExecutorV7.sol (ветка 584): engine = new ArbExecutorV6Engine (1-й CREATE),
# native4 = new ArbExecutorV7Native (2-й CREATE).
MODULES = {"engine": ("ArbExecutorV6Engine.bin-runtime", 1), "native4": ("ArbExecutorV7Native.bin-runtime", 2)}
# Вид DEX справочника → поля аргументов exec_v5_live.py.
FIELDS = {
    "uniswap_v4": {"dex.pool_manager": "v4_pool_manager", "dex.quoter": "v4_quoter", "dex.state_view": "v4_state_view"},
    "balancer_v3": {"dex.vault": "bv3_vault", "dex.quoter": "bv3_router"},
    "fluid_t1": {"dex.quoter": "fluid_resolver"},
    "lb_v20": {"dex.factory": "lb20_factory", "dex.quoter": "lb20_router"},
    "uniswap_v3": {"dex.factory": "v3_factory", "dex.quoter": "v3_quoter"},
    "uniswap_v2": {"dex.factory": "v2_factory"},
}
# Имена вида у форков с тем же шагом исполнителя (pools/exec_kind.rs: sectorone_lb_v20 — шаг LB20, Base).
SAME = {"lb_v20": ("lb_v20", "sectorone_lb_v20")}


def addresses(chain, venue, root=ROOT):
    """Адреса записи сети chain (площадка venue — область обёртки в first_run.toml): {вид: настройки строки} и
    «wnative». Ошибки: ValueError."""
    rows = json.load(open(os.path.join(root, "config", "first_run_dex.json"), encoding="utf-8"))
    out = {}
    for kind in FIELDS:
        found = [p for p in rows if p["chain_id"] == chain and p["settings"].get("dex.kind") in SAME.get(kind, (kind,))
                 and UNVERIFIED not in p["source"]]
        if len(found) != 1:
            raise ValueError(f"справочник: строк вида {kind} сети {chain} — {len(found)}, нужна одна")
        out[kind] = found[0]["settings"]
    toml = open(os.path.join(root, "config", "first_run.toml"), encoding="utf-8").read()
    for rec in toml.split("[[section.rec]]")[1:]:
        if re.search(r'^name = "dex\.native_wrapped"$', rec, re.M) and re.search(
                rf'^area = "Venue {venue}"$', rec, re.M):
            out["wnative"] = re.search(r'^value = "(0x[0-9a-fA-F]{40})"$', rec, re.M).group(1).lower()
    if "wnative" not in out:
        raise ValueError(f"first_run.toml: нет dex.native_wrapped у Venue {venue}")
    return out


def apply(a, addrs):
    """Ставит адреса справочника в аргументы (вместо значений по умолчанию exec_v5_live.py). Ошибок нет."""
    for kind, fields in FIELDS.items():
        for setting, field in fields.items():
            setattr(a, field, addrs[kind][setting])
    a.wnative = addrs["wnative"]
    a.base = [x.lower() for x in (a.base or [a.wnative])]
    a.v3_fee = a.v3_fee or [int(x) for x in addrs["uniswap_v3"]["dex.v3_fee_tiers"]]
    pct = addrs["uniswap_v2"]["dex.v2_fee_pct"]
    a.v2_fee_pips = round(float(pct) * 10000)


def create_address(x, nonce):
    """Адрес CREATE контракта x с номером nonce (1–127): keccak(rlp([x, nonce]))[12:]. Ошибок нет."""
    return "0x" + keccak256(b"\xd6\x94" + bytes.fromhex(x[2:]) + bytes([nonce]))[-20:].hex()


def place(modules, x_ov, x, free):
    """Дополняет подмену x_ov исполнителя x модулями [(слот, адрес, код)]: адрес — в слот X, код — на адрес.
    Принимает free(адрес) → пуст ли адрес на блоке записи. Ошибки: ValueError — адрес модуля занят."""
    for slot, addr, code in modules:
        if not free(addr):
            raise ValueError(f"адрес модуля {addr} не пуст на H")
        x_ov[x]["stateDiff"]["0x" + format(slot, "064x")] = "0x" + addr[2:].rjust(64, "0")
        x_ov[addr] = {"code": code}


def build(version, root=ROOT):
    """Сборка версии: {code, sha, note, modules(x) → [(слот, адрес, код)]}. Ошибки: ValueError."""
    folder = os.path.join(root, "contracts", "out", version)
    if not os.path.isdir(folder):
        raise ValueError(f"сборки {version} в этой ветке нет ({folder})")
    manifest = {}
    for line in open(os.path.join(folder, "ArbExecutor.sha256"), encoding="utf-8"):
        if "  " in line:
            sha, name = line.strip().split("  ", 1)
            manifest[name] = sha

    def pinned(name):
        raw = open(os.path.join(folder, name), "rb").read().replace(b"\r\n", b"\n")
        sha = hashlib.sha256(raw).hexdigest()
        if manifest.get(name) != sha:
            raise ValueError(f"SHA-256 {version}/{name} = {sha} не совпал с ArbExecutor.sha256")
        text = "".join(raw.decode("ascii").split())
        return sha, text if text.startswith("0x") else "0x" + text

    sha, code = pinned("ArbExecutor.bin-runtime")
    layout = json.load(open(os.path.join(folder, "ArbExecutor.layout.json"), encoding="utf-8"))
    slots = {s["label"]: int(s["slot"]) for s in layout["storage"]}
    if slots.get("owner") != 0 or slots.get("wnative") != 1:
        raise ValueError(f"{version}: раскладка не owner/wnative в слотах 0/1")
    mods = [(slots[label], *MODULES[label]) for label in MODULES if label in slots]
    unknown = set(slots) - {"owner", "wnative"} - set(MODULES)
    if unknown:
        raise ValueError(f"{version}: неизвестные слоты {sorted(unknown)} — модуль конструктора не описан")
    codes, shas = {}, {}
    for _, name, _ in mods:
        shas[name], codes[name] = pinned(name)

    def modules(x):
        return [(slot, create_address(x, nonce), codes[name]) for slot, name, nonce in mods]

    def engine_lines(x):
        """Строки README записи: модуль, его адрес, хеш и слот. У v6 строка с «SHA-256 runtime: <хеш>.» должна быть ровно
        одна — по ней бот привязывает запись к движку сборки (exec/executor/live_record.rs all)."""
        return [f"- Модуль {name}: {create_address(x, nonce)}, SHA-256 runtime: {shas[name]}. Слот {slot} исполнителя = адрес "
                "модуля." for slot, name, nonce in mods]

    note = f"сборка {version} (contracts/out/{version}, модули: {', '.join(n for _, n, _ in mods) or 'нет'})"
    return {"code": code, "sha": sha, "note": note, "modules": modules, "engine_lines": engine_lines}
