#!/usr/bin/env python3
"""Файл: scripts/record_ur_routes.py
Что делает: решение 617 (T-584-ROUTES-BE) — запись маршрутов обычных пулов Uniswap V2 / V3 / V4 через Universal Router 2.1.2 на
  Base и Ethereum для теста «байт в байт» tests/ur_routes_617.rs (tools/native_record/routes.py): один закреплённый блок
  finalized публичного узла, только чтение, подмена баланса и разрешений кошелька. Пишет tests/data/routes_ur_<сеть>_<дата>/:
  README.md, routes.json, pools.json, overrides.json, raw_rpc.json.gz, SHA256SUMS. Папка есть — ошибка.
Кто вызывает: разработчик / судья: python3 scripts/record_ur_routes.py base|ethereum [--rpc URL] [--rps 4] [--out ПАПКА].
От чего зависит: scripts/record_native_ur_cells.py (адреса сетей, кандидаты), tools/native_record/{routes, cells, nnode}.py,
  config/first_run_dex.json (фабрика V2).
"""

import argparse
import datetime
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "tools/native_record"), str(ROOT / "scripts")]
import nnode  # noqa: E402
import cells  # noqa: E402
import routes  # noqa: E402
from record_native_ur_cells import NETS, cand_file  # noqa: E402
from v4live_rpc import ad, sel  # noqa: E402

# USD и третья монета круга: Base — USDC и cbBTC, Ethereum — USDC и USDT; суммы входа по монете.
COINS = {"base": ("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf", 10**5),
         "ethereum": ("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", "0xdac17f958d2ee523a2206206994597c13d831ec7", 10**8)}


def phase(node, c, ids):
    """Фаза состояния: пулы круга, подмена, маршруты."""
    def body(header, tag):
        c.update(wallet=cells.adr_of(f"arb.617.{c['name']}.wallet"), deadline=int(header["timestamp"], 16) + 600, slots={}, funded={})
        c["amounts"] = {c["wnative"]: 10**16, c["usd"]: 2 * 10**7, c["third"]: c["third_amount"] // 5}
        ps = routes.pools(node, tag, c, ids)
        for t in c["amounts"]:
            c["slots"][t], err = cells.slots.find(node, tag, t, c["wallet"], c["permit2"])
            if err:
                raise RuntimeError(f"слоты {t}: {err}")
        c["overrides"] = cells.fund(node, tag, c, {t: 2 * a for t, a in c["amounts"].items()})
        for t in c["amounts"]:
            call = {"to": t, "data": "0x" + sel("balanceOf(address)") + ad(c["wallet"])}
            c["funded"][t] = int(node.ok("eth_call", [call, tag, c["overrides"]]), 16)
        rows = []
        for name, route in routes.routes(ps):
            rows.append(routes.run(node, tag, c, name, route))
            r = rows[-1]
            print(c["name"], name, [s["fam"] for s in r["steps"]], r["status"], r["got"] == r["quoter_out"], r["min_plus_one_status"],
                  r["gas"], r["revert"][:90], flush=True)
        return dict(routes=rows, pools=ps)
    return body


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("name", choices=sorted(COINS))
    ap.add_argument("--rpc")
    ap.add_argument("--rps", type=float, default=4.0)
    ap.add_argument("--out", type=Path)
    a = ap.parse_args()
    usd, third, size = COINS[a.name]
    c = dict(NETS[a.name], name=a.name, net=a.name, usd=usd, third=third, third_amount=size)
    book = json.loads((ROOT / "config/first_run_dex.json").read_text("utf-8"))
    c["v2_factory"] = next(p["settings"]["dex.factory"].lower() for p in book
                           if p["chain_id"] == c["chain_id"] and p["settings"].get("dex.kind") == "uniswap_v2")
    node = nnode.Node(a.rpc or c["rpc"], a.rps, c.get("stale_tries", 0))
    ids = [x["pool_id"] for x in json.loads(cand_file(a.name).read_text("utf-8"))["erc20"][f"{a.name}:v4"]]
    header, rec = nnode.pinned(node, c["chain_id"], phase(node, c, ids))
    date = datetime.datetime.fromtimestamp(int(header["timestamp"], 16), datetime.timezone.utc).strftime("%Y-%m-%d")
    out = a.out or ROOT / f"tests/data/routes_ur_{a.name}_{date}"
    text = (
        f"# Решение 617 — маршруты обычных пулов через Universal Router {c['version']} · {a.name} · {date}\n\n- chainId: {c['chain_id']}\n"
        f"- universal_router: {c['router']}\n- permit2: {c['permit2']}\n- Блок {int(header['number'], 16)}, хеш `{header['hash']}` (finalized)\n"
        f"- Узел: {node.url} ({header['client']}) — публичный; кошелёк симуляции `{c['wallet']}` (адрес из хеша, ключа нет)\n"
        f"- Запросы: {json.dumps(node.counts)}\n- Источник: `scripts/record_ur_routes.py`\n\n"
        "routes.json — по строке на маршрут: шаги (пул, вход, выход, минимум = квотер), баланс-база проверки, срок, данные execute (input), итог "
        "одной eth_simulateV1; min_plus_one_status = 0 — тот же обмен с минимумом на единицу выше откатился. Сверка данных с ботом — "
        "tests/ur_routes_617.rs. Все запросы — raw_rpc.json.gz. Транзакций нет.\n")
    nnode.write(out, dict(rec, overrides=c["overrides"]), text, node.log)
    print(out)


if __name__ == "__main__":
    main()
