#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/exec_v67_live.py
Что делает: решение 585 (суд 19.12.2026, п. 3) — запись приёмки исполнителя v6 или v7 на живых пулах Arbitrum One
  (chainId 42161) по правилу решения 400, тем же ходом, что exec_v5_live.py (подбор пулов, (а)/(б), квотеры, журнал
  raw_rpc.json; v4live_*.py), но код — сборка contracts/out/<версия>: исполнитель + модули его конструктора (v6 —
  ArbExecutorV6Engine, первый CREATE; v7 — ещё ArbExecutorV7Native, второй CREATE — contracts/ArbExecutorV7.sol
  ветки 584) на адресах CREATE(X, 1/2), их адреса — в слотах X по имени из ArbExecutor.layout.json (engine, native4).
  Адреса DEX — только из справочника «Первый запуск» сети (config/first_run_dex.json, строки chain_id 42161 без
  пометки «требует проверки узлом», по одной на вид) и обёртка — config/first_run.toml (dex.native_wrapped, Venue
  arb_dex); адресов в коде нет. Только чтение узла (eth_call, eth_getLogs, eth_getCode, eth_getBalance,
  eth_getStorageAt, eth_simulateV1), не чаще --rps запросов в секунду; транзакций, ключей и подписей нет.
  Пишет tests/data/executor_<версия>_live_<дата H>/ (формат v4live_write.py; вердикт выносит live_rule.rs в CI).
Кто вызывает: tools/arbitrum_record/record_all.py (шаги exec_v6_live, exec_v7_live) или вручную:
  python3 tools/arbitrum_record/exec_v67_live.py --rpc http://УЗЕЛ:8547 --version v6 --rps 20
От чего зависит: exec_v5_live.py (parser, state_phase), exec_v67_conf.py (адреса и сборка), recnode.py, v4live_*.py.
Ошибки: сборки версии нет / SHA-256 не совпал / адреса нет в справочнике / не сеть 42161 — выход с кодом 2.
"""

import datetime
import os
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import exec_v5_live as v5  # noqa: E402
import exec_v67_conf as conf  # noqa: E402
import recnode  # noqa: E402
import v4live_mgr as mgr  # noqa: E402
from v4live_rpc import Node  # noqa: E402
from v4live_write import write  # noqa: E402

CHAIN = 42161
# Площадка сети в «Первом запуске» (профиль settings/evm_profiles.rs) — область dex.native_wrapped в first_run.toml.
VENUE = "arb_dex"


class PacedNode(Node):
    """Node с пределом частоты запросов (--rps): не чаще rps запросов в секунду на весь процесс."""

    def __init__(self, url, rps):
        super().__init__(url)
        self.gap, self.next_at, self.pace = 1.0 / rps, 0.0, threading.Lock()

    def rpc(self, method, params, timeout=120):
        with self.pace:
            wait = self.next_at - time.monotonic()
            if wait > 0:
                time.sleep(wait)
            self.next_at = max(self.next_at, time.monotonic()) + self.gap
        return super().rpc(method, params, timeout)


def main():
    ap = v5.parser()
    ap.add_argument("--version", choices=("v6", "v7"), required=True)
    ap.add_argument("--rps", type=float, required=True, help="предел запросов к узлу в секунду")
    a = ap.parse_args()
    if a.rps <= 0:
        v5.fail("--rps должен быть больше 0")
    try:
        conf.apply(a, conf.addresses(CHAIN, VENUE))
        build = conf.build(a.version)
    except ValueError as e:
        v5.fail(str(e))
    node = PacedNode(a.rpc, a.rps)
    if int(node.ok("eth_chainId", []), 16) != CHAIN:
        v5.fail(f"узел не Arbitrum One (chainId ≠ {CHAIN})")
    skipped = []
    v4_found = mgr.v4_inits(node, int(node.ok("eth_blockNumber", []), 16), a, skipped)

    def extra(x_ov, x, free):
        try:
            conf.place(build["modules"](x), x_ov, x, free)
        except ValueError as e:
            v5.fail(str(e))

    head, ht, x, wl, rec, ctx = recnode.fresh(
        lambda: int(node.ok("eth_blockNumber", []), 16),
        lambda h: v5.state_phase(node, a, build["code"], v4_found, skipped, h, extra))
    date = datetime.datetime.fromtimestamp(ht, datetime.timezone.utc).strftime("%Y-%m-%d")
    out = a.out or os.path.join(a.data_root, f"executor_{a.version}_live_{date}")
    for r in rec["summary"]:
        r["chain_id"] = CHAIN
    write(out, dict(label=a.version, script="exec_v67_live.py", build=build["note"], chain_id=CHAIN, a=a,
                    sha=build["sha"], engine_lines=build["engine_lines"](x), head=head, ht=ht, x=x, w=wl, rec=rec, slots=ctx["slots"], log=node.log))
    print("записано:", out, file=sys.stderr)


if __name__ == "__main__":
    main()
