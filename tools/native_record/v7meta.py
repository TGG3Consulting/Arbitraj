"""Файл: tools/native_record/v7meta.py
Что делает: решения 584, 617 — постоянная часть записи приёмки исполнителя v7 / v6: коды сборки со сверкой манифеста, адреса сетей и
  прежних видов из справочника «Первый запуск», пулы двух ERC-20 прежних записей, текст README (строки привязки live_rule.rs /
  live_record.rs: chainId, sha256 симулированного bin-runtime, SHA-256 движка и модуля).
Кто вызывает: scripts/record_v7_chain_live.py.
От чего зависит: contracts/out/{v6,v7}, config/first_run_dex.json, scripts/record_native_ur_cells.py (NETS),
  tools/arbitrum_record/{exec_v67_conf, exec_v5_live}.py, tests/data/executor_v5_*live* (пулы Balancer V3 прежних записей).
Ошибки: SHA-256 не из манифеста — ValueError; файловые — как есть.
"""

import hashlib
import json

import nnode  # noqa: F401 — путь к tools/arbitrum_record
import exec_v67_conf as conf
from exec_v5_live import parser
from nnode import ROOT
from record_native_ur_cells import NETS

PARTS = {"v7": (("фронта", "ArbExecutor"), ("движка", "ArbExecutorV6Engine"), ("модуля", "ArbExecutorV7Native")),
         "v6": (("фронта", "ArbExecutor"), ("движка", "ArbExecutorV6Engine"))}
# Пулы двух ERC-20 прежних записей — первыми (Ethereum — executor_v5_ethereum_2026-11-26, BSC — записи v5 / v6), затем erc20.
ERC20 = {
    "ethereum": {"v4": ["0x0fb0e40cec3bb23e13abc585958a93c796fbea56955e19a23727a716a0423239",
                        "0x395f91b34aa34a477ce3bc6505639a821b286a62b1a164fc1887fa3a5ef713a5"]},
    "bsc": {"v4": ["0x92e5d26cf484a2dc2a48bf0f96e50e7b29cf54dfb520de664b7db88a959c1ddf",
                   "0xb12f0c5fe62a9a7eecce88bcf7926044ac0842e8935f43fcdab119c62b450e0d",
                   "0xc89b1f76929a5e88de04d43706e9a6aec4dc9593243aa9d962e9e98250e92817"],
            "infinity_cl": ["0xa005f46e21d51102360f3e34e9b19c363e6b959ddc9849ac23ec9c13ec36171f",
                            "0xdfe5344e064b6c7ea77724a1f5f0fe87fc8cfa0d55506a38560898e68e71eef8",
                            "0xed4de4a3e800f8ae9fd35210fe75d984330dd598eacca45fef81a96e24307803"]},
}
ERC20["arbitrum"] = ERC20["base"] = {"v4": []}  # пулы двух ERC-20 — только список кандидатов
CLASSIC = {"arbitrum": "arb_dex", "base": "base_dex"}  # сети со строками прежних видов (Fluid, LB v2.0, V3, V2): площадка
USD = {"base": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
       "arbitrum": "0xaf88d065e77c8cc2239327c5edb3a432268e5831", "ethereum": "0xdac17f958d2ee523a2206206994597c13d831ec7", "bsc": "0x55d398326f99059ff775485246999027b3197955"}
NAMES = {"bsc": ["bsc_uniswap", "bsc_infinity"], "base": ["base", "base_infinity"]}
# Записи v5 с принятыми пулами Balancer V3 — их пулы первыми.
BV3_SEEN = {"base": "executor_v5_base_live_2026-11-29", "arbitrum": "executor_v5_live_2026-11-21"}


def artefacts(version):
    """Коды out/<версия> со сверкой ArbExecutor.sha256: [(название, sha, 0x-код)]. Ошибка — ValueError."""
    d = ROOT / "contracts/out" / version
    listed = dict(reversed(s.split("  ")) for s in (d / "ArbExecutor.sha256").read_text().splitlines() if "  " in s)
    out = []
    for title, name in PARTS[version]:
        raw = (d / f"{name}.bin-runtime").read_bytes().replace(b"\r\n", b"\n")
        sha = hashlib.sha256(raw).hexdigest()
        if listed.get(f"{name}.bin-runtime") != sha:
            raise ValueError(f"{name}: SHA-256 {sha} ≠ ArbExecutor.sha256")
        out.append((title, sha, "0x" + raw.decode("ascii").strip().removeprefix("0x")))
    return out


def settings(a):
    """Адреса сети: словарь NETS с видами всех записей роутера; прежние виды и Balancer V3 — полями аргументов a."""
    names = NAMES.get(a.network, [a.network])
    net = dict(NETS[names[0]], families={k: v for n in names for k, v in NETS[n]["families"].items()})
    a.pools_per_kind, a.max_impact_pct, a.base = 5 if a.hooks else 3, 3.0, [net["wnative"], USD[a.network]]
    if a.network in CLASSIC:  # адреса прежних видов — справочник «Первый запуск» (exec_v67_conf.py)
        more = parser().parse_args(["--rpc", a.rpc or net["rpc"]])
        conf.apply(more, conf.addresses(net["chain_id"], CLASSIC[a.network]))
        for k, v in vars(more).items():
            if not hasattr(a, k):
                setattr(a, k, v)
    if a.network != "bsc":
        prof = next(p["settings"] for p in json.loads((ROOT / "config/first_run_dex.json").read_text("utf-8"))
                    if p["id"] == f"balancer-v3-{a.network}")
        seen = BV3_SEEN.get(a.network)
        rows = json.loads((ROOT / f"tests/data/{seen}/summary.json").read_text("utf-8")) if seen else []
        a.bv3_pool = list(dict.fromkeys(r["pool_id"] for r in rows if r.get("kind") == 23 and "pool_id" in r))
        a.bv3_vault, a.bv3_router, a.bv3_max_pools = prof["dex.vault"].lower(), prof["dex.quoter"].lower(), 20 if a.block else 12
        a.bv3_lists = {k: v for k, v in prof.items() if k.startswith("dex.bv3_") and isinstance(v, list)}
    return net


def readme(a, net, parts, header, node, ctx, date):
    """README.md записи. Ошибок нет."""
    what = "пулы с крючком, доказательство (правило класс «с крючком» не принимает)" if a.hooks else "приёмка"
    shas = "".join(f"- SHA-256 runtime {t}: {s}\n" for t, s, _ in parts) if a.version == "v7" else (
        "".join(s + "\n" for s in conf.build(a.version)["engine_lines"](ctx["x"])))
    when = "исторический, --block" if a.block else "finalized при записи"
    return (
        f"# Исполнитель {a.version} · {a.network} · {date} — {what} (решения 584, 617)\n\n- chainId: {net['chain_id']}\n"
        f"- sha256 симулированного bin-runtime: {parts[0][1]}\n{shas}"
        f"- Блок {int(header['number'], 16)}, хеш `{header['hash']}`, время {int(header['timestamp'], 16)} ({when})\n"
        f"- Узел: {node.url} ({header['client']}) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)\n"
        f"- Кошелёк `{ctx['w']}`, фронт `{ctx['x']}`, остальные части `{'`, `'.join(ctx['parts'][1:])}` (адреса из хеша)\n"
        f"- Обёртка {net['wnative']}; запросы: {json.dumps(node.counts)}\n- Источник: `scripts/record_v7_chain_live.py`\n\n"
        f"Подмена в eth_simulateV1: коды contracts/out/{a.version}, слоты конструктора фронта, балансы и разрешения кошелька. summary.json — "
        "строки (а) / (б) правила live_rule.rs, \"native\": true — пул с нативной currency0. min_out.json — минимум = квотер проходит, "
        "+ 1 — откат, остатки частей исполнителя. hooks_reject.json — откаты пулов с крючком. pools.json — выбранные и пропущенные пулы с "
        "причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — SHA256SUMS. Транзакций нет.\n")
