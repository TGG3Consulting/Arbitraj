#!/usr/bin/env python3
"""Файл: scripts/record_flash_sim.py
Что делает: решение 579, этап 4 (nocex/design.md §10 п. 4; решение 566, проект 14.1 flash_sim_<сеть>, 14.3) — запись
  живой симуляции заёмщика FlashCycle для RECORDS (venues/bsc_dex/exec/flash/records.rs) на сервере сети, ТОЛЬКО
  чтение: запускает tools/flash_record/flash_sim.py (eth_simulateV1 вызова flash с подменой кода заёмщика и исполнителя
  по каждой строке dex_dex.lenders, книга займа, признаки видов) с узлом, у которого:
  - белый список методов чтения (READ ниже); любой другой метод — ошибка без обращения к узлу (транзакций нет: ключей
    скрипт не знает, send* в списке нет);
  - предел --rps запросов в секунду на весь процесс (по одному запросу, пачек нет).
  Для каждой базы --base «метка:адрес:целых» — amount = целых × 10^decimals() токена (с узла), каталог
  <--out-root>/flash_v1_<--net>_live_<дата UTC>_<метка>/ (summary.json, lenders.json, raw_rpc.json). В конце печатает
  sha256 каждого файла, счётчик методов, таблицу кредиторов (ok, cycle_done, profit_ok, why) и готовую строку RECORDS:
  rec!("flash_v1_<сеть>_live_<дата>_<метка>", "<sha256 summary.json>"), — её с каталогом кладут в tests/data и
  records.rs одним коммитом (тесты Т9 сверят запись с raw_rpc.json и кодом сборки).
Запуск (из корня репозитория, на сервере сети; значения — из настроек площадки DEX бота, GET к его API):
  Круг с шагами (одна --base): --step "kind:pool:tokenIn:tokenOut:shareBps:data" … --min-out-whole N --fund-whole M
  --min-profit-whole K (случаи-отказы круга — tools/flash_record/flash_cycle.py);
  нативный шаг V4 (решение 584, v7): --step "19:<PoolManager>:<WETH>:<токен>:10000:v4key=0x0…0,<токен>,<fee>,<spacing>,<hooks>".
  python3 scripts/record_flash_sim.py --rpc <bsc.node_http_url площадки> --rps 5 --net ethereum \
    --wallet <публичный адрес кошелька списка DEX ↔ DEX> --wnative <dex.native_wrapped> \
    --version <dex.executor_deploy_version: v5 | v6> --lender "<строка 1 dex_dex.lenders>" … (все строки) \
    --base usd:<dex.settlement_contract>:1000 --base wnative:<dex.native_wrapped>:1 --out-root /tmp/rec/ethereum
Кто вызывает: серверный ИИ по промпту судьи (только чтение, бот не трогается).
От чего зависит: tools/flash_record/{flash_sim, lender_probe}.py, tools/bsc_record/rec_rpc.py (Node),
  tools/arbitrum_record/{stdhttp, curve_crypto_rpc}.py, contracts/out/{flash,v6}/*.
Ошибки: RuntimeError — метод не из списка, узел не выполнил запрос (нет состояния, лимит, отстал: файлы базы не
  пишутся), ответ узла с ошибкой там, где она недопустима; сетевые — как есть.
"""
import argparse
import datetime
import decimal
import hashlib
import json
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
for sub in ("tools/arbitrum_record", "tools/bsc_record", "tools/flash_record"):
    sys.path.insert(0, str(ROOT / sub))
import flash_sim  # noqa: E402
import flash_versions  # noqa: E402
from rec_rpc import Node  # noqa: E402

# Методы, которые зовёт flash_sim.py (и decimals здесь) — все только чтение.
READ = {"eth_chainId", "eth_blockNumber", "eth_getBlockByNumber", "eth_getTransactionCount", "eth_getCode",
        "eth_call", "eth_simulateV1"}


def executed(err):
    """Ошибка самого вызова контракта (откат — код 3 или текст EVM), а не узла. Прочее — нет состояния блока, лимит,
    отставший узел — в запись как ответ контракта попасть не должно (запись — один блок целиком, без склейки)."""
    text = str(err.get("message", "")).lower() if isinstance(err, dict) else ""
    evm = ("execution reverted", "invalid opcode", "out of gas", "invalid jump", "stack underflow", "write protection")
    return isinstance(err, dict) and (err.get("code") == 3 or any(m in text for m in evm))


class Paced(Node):
    """Узел с белым списком методов и общим на процесс пределом запросов в секунду."""
    rps = None
    last = 0.0
    count = {}

    def call(self, method, params):
        """Один вызов чтения не чаще 1/rps секунды после предыдущего. Ошибки: RuntimeError — метод не из READ."""
        if method not in READ:
            raise RuntimeError(f"метод {method} не из списка чтения — запрос не отправлен")
        wait = Paced.last + 1.0 / Paced.rps - time.monotonic()
        if wait > 0:
            time.sleep(wait)
        Paced.last = time.monotonic()
        Paced.count[method] = Paced.count.get(method, 0) + 1
        got = super().call(method, params)
        err = got.get("error")
        if err and not executed(err):
            raise RuntimeError(f"{method}: узел не выполнил запрос ({err}) — запись не пишется, снять всю заново")
        return got

    def batch(self, calls, size):
        """Пачек нет (предел считается по запросам). Ошибки: RuntimeError всегда."""
        raise RuntimeError("пачки запросов в записи не используются")


def sha256(path):
    """sha256 файла (hex)."""
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    a = argparse.ArgumentParser()
    for k in ("rpc", "net", "wallet", "wnative", "out-root"):
        a.add_argument("--" + k, required=True)
    a.add_argument("--rps", type=float, required=True)
    a.add_argument("--version", choices=list(flash_versions.VERSIONS), required=True)
    a.add_argument("--extra-code", action="append", default=[], help="метка:nonce:путь (flash_versions.py)")
    a.add_argument("--step", action="append", default=[], help="шаг круга (tools/flash_record/flash_steps.py)")
    a.add_argument("--min-out-whole", help="minOut исполнителя круга, целых базы (с --step)")
    a.add_argument("--fund-whole", default="0", help="доплата заёмщику сверх комиссии, целых базы (с --step)")
    a.add_argument("--cover-from", help="посторонний держатель базы для покрытия круга (с --step)")
    a.add_argument("--tip-to", help="получатель чаевых внутри займа (v6, v7; адрес без кода)")
    a.add_argument("--tip-wei", default="0", help="чаевые внутри займа, wei")
    a.add_argument("--min-profit-whole", help="minProfit случаев-отказов круга, целых базы (с --step, > 0)")
    a.add_argument("--block", help="закреплённый прошлый блок (узел с архивом); не задан — последний блок узла")
    a.add_argument("--lender", action="append", required=True)
    a.add_argument("--base", action="append", required=True, help="метка:адрес:целых, например usd:0x…:1000")
    o = a.parse_args()
    if o.rps <= 0:
        sys.exit("--rps должен быть больше 0")
    if o.step and (len(o.base) != 1 or o.min_out_whole is None or o.min_profit_whole is None
                   or not o.cover_from):
        sys.exit("--step — только с одной --base, с --min-out-whole, --min-profit-whole и --cover-from")
    Paced.rps = o.rps
    flash_sim.Node = Paced  # flash_sim.main создаёт узел через этот класс
    node = Paced(o.rpc)
    date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
    lines = []
    for spec in o.base:
        tag, token, whole = spec.split(":")
        dec = int(node.ok("eth_call", [{"to": token, "input": "0x" + flash_sim.sel("decimals()")}, "latest"]), 16)
        amount = int(decimal.Decimal(whole) * 10 ** dec)
        units = lambda w: str(int(decimal.Decimal(w) * 10 ** dec))  # noqa: E731
        name = f"flash_v1_{o.net}_live_{date}_{tag}"
        out = Path(o.out_root) / name
        argv = ["flash_sim.py", "--rpc", o.rpc, "--net", o.net, "--token", token, "--amount", str(amount),
                "--wallet", o.wallet, "--wnative", o.wnative, "--version", o.version, "--out", str(out)]
        for ln in o.lender:
            argv += ["--lender", ln]
        for k, vals in (("--extra-code", o.extra_code), ("--step", o.step)):
            for v in vals:
                argv += [k, v]
        argv += ["--block", o.block] if o.block else []
        if o.tip_to:
            argv += ["--tip-to", o.tip_to, "--tip-wei", o.tip_wei]
        if o.step:
            argv += ["--min-out", units(o.min_out_whole), "--fund", units(o.fund_whole),
                     "--min-profit", units(o.min_profit_whole), "--cover-from", o.cover_from]
        sys.argv = argv
        print(f"== {name}: база {token}, amount {amount} ({whole} × 10^{dec})", flush=True)
        flash_sim.main()
        summ = json.loads((out / "summary.json").read_text())
        print("  код исполнителя (sha256): " + ", ".join(summ["executor_runtime_sha256"]))
        for c in summ["cases"]:
            print(f"  {c['lender']}: ok={c['ok']} cycle_done={c['cycle_done']} profit_ok={c['profit_ok']} why={c['why']}"
                  + (f" чаевые={c['tip_paid']}" if "tip_paid" in c else ""))
            if o.step:
                print(f"    покрытие {c.get('cover')}, прибыль события {c.get('profit')}, чистая {c.get('net_profit')}")
                for r in c.get("refusals", []):
                    print(f"    {r['name']}: minProfit {r['min_profit']}, откат={r['reverted']}, {r['why']}")
        for f in ("summary.json", "lenders.json", "raw_rpc.json"):
            print(f"  sha256 {sha256(out / f)}  {out / f}")
        lines.append(f'    rec!("{name}", "{sha256(out / "summary.json")}"),')
    print("== методы узла: " + json.dumps(Paced.count, ensure_ascii=False))
    print("== строки RECORDS (venues/bsc_dex/exec/flash/records.rs):")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
