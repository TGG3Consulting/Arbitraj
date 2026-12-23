#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/record_all.py
Что делает: решение 459 (T456-03, T457-02) — ОДНА команда записи своего узла Arbitrum: по очереди запускает все скрипты
  записи семейств (record_steps.py) и запись приёмки исполнителя v4 (exec_v4_live.py) с одним адресом узла. Каждый
  скрипт пишет свою папку tests/data/…; падение одного не останавливает остальные. Вопросов в процессе нет. В конце —
  сводка (что записано, что упало и почему) и один zip со всеми записями, журналами и сводкой — путь печатается.
  Только чтение узла: ключей, подписей и транзакций нет; приватных данных скрипт не просит и не печатает (--wallet —
  адрес, не ключ, и необязателен).
Кто вызывает: Тигран, из корня репозитория:
  Windows: py tools\\arbitrum_record\\record_all.py --rpc http://УЗЕЛ:8547
  Linux:   python3 tools/arbitrum_record/record_all.py --rpc http://УЗЕЛ:8547
  Решение 460: --only / --skip — имена через запятую; --date — дата папок записи (повтор упавших — дата первого
  запуска: ekubo_more.py дописывает папку ekubo.py, файлы у них разные); блок ядра Ekubo — из broadcast-файлов Ekubo
  (поиска по eth_getCode старых блоков больше нет: узел без истории состояния его не отдаёт); темп GeckoTerminal —
  общий файл ARB_GT_STAMP в рабочей папке запуска (gt.py).
  Повтор только упавших 20.11.2026 (одна строка для Тиграна — README этой папки).
От чего зависит: Python 3.8+ (только стандартная библиотека; HTTP — stdhttp.py), record_steps.py, скрипты этой папки;
  GeckoTerminal (api.geckoterminal.com) — списки пулов у kyber_elastic_v1, fluid_t1, balancer_v3, algebra_dir_fee, ekubo.
Ошибки: код выхода 0 — все скрипты прошли, 1 — хотя бы один упал (сводка и архив пишутся в обоих случаях).
"""

import argparse
import datetime
import hashlib
import json
import os
import subprocess
import sys
import time
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
DATA = os.path.join(ROOT, "tests", "data")
sys.path.insert(0, HERE)

import nodepace  # noqa: E402
import record_steps  # noqa: E402
from v4live_rpc import Node  # noqa: E402

def say(*parts):
    """Печать, не падающая на консоли Windows без UTF-8."""
    text = " ".join(str(p) for p in parts)
    try:
        print(text, flush=True)
    except UnicodeEncodeError:
        print(text.encode("ascii", "replace").decode(), flush=True)


def touched(since):
    """Папки tests/data, где после момента since изменён хотя бы один файл. Ошибок нет."""
    out = []
    for name in sorted(os.listdir(DATA)):
        d = os.path.join(DATA, name)
        if not os.path.isdir(d):
            continue
        for base, _, files in os.walk(d):
            if any(os.path.getmtime(os.path.join(base, f)) >= since for f in files):
                out.append(d)
                break
    return out


def run(name, script, argv, logs, timeout):
    """Запуск одного скрипта: вывод — в журнал logs/<имя>.log. Возвращает строку сводки. Ошибок-исключений нет."""
    start = time.time()
    env = dict(os.environ, PYTHONUTF8="1", PYTHONIOENCODING="utf-8")
    log = os.path.join(logs, name + ".log")
    with open(log, "w", encoding="utf-8") as fh:
        try:
            p = subprocess.run([sys.executable, os.path.join(HERE, script)] + argv, cwd=ROOT, env=env,
                               stdout=fh, stderr=subprocess.STDOUT, timeout=timeout)
            code, why = p.returncode, ""
        except subprocess.TimeoutExpired:
            code, why = -1, f"превышено время {timeout} с"
    if code and not why:
        with open(log, encoding="utf-8", errors="replace") as fh:
            tail = [ln.strip() for ln in fh.read().splitlines() if ln.strip()]
        why = tail[-1][:300] if tail else f"код выхода {code}"
    dirs = [os.path.relpath(d, ROOT) for d in touched(start)]
    return {"name": name, "ok": code == 0, "code": code, "seconds": round(time.time() - start), "dirs": dirs,
            "why": why, "log": os.path.relpath(log, ROOT)}


def relabel(dirs, rpc, script):
    """README папок записи (папки относительно корня, адрес узла, имя скрипта). Есть README и узел публичный — «своего
    узла» → «публичного узла <адрес>» (скрипты пишут «своего»); нет README — пишется: скрипт, узел, дата, SHA-256
    файлов (блок — в файлах записи). Ошибок нет (кроме ошибок диска)."""
    for d in dirs:
        full = os.path.join(ROOT, d)
        path = os.path.join(full, "README.md")
        if not os.path.exists(path):
            names = sorted(n for n in os.listdir(full) if os.path.isfile(os.path.join(full, n)))
            sums = "".join(f"{hashlib.sha256(open(os.path.join(full, n), 'rb').read()).hexdigest()}  {n}\n" for n in names)
            text = (f"# {os.path.basename(d)} — {nodepace.label(rpc)}\n\nЗаписано tools/arbitrum_record/{script}: только "
                    f"чтение, без ключей и отправки. Блок и поля — в файлах записи и шапке скрипта.\n\n## SHA-256\n\n{sums}")
        else:
            with open(path, encoding="utf-8") as fh:
                text = fh.read()
            if nodepace.public(rpc):
                for old, new in (("своего узла", f"публичного узла {rpc}"), ("свой узел", f"публичный узел {rpc}"),
                                 ("своим узлом", f"публичным узлом {rpc}")):
                    text = text.replace(old, new)
                if rpc not in text:
                    text = text.rstrip("\n") + f"\n\nУзел записи: {nodepace.label(rpc)}.\n"
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text)


def finish(work, head, results, error=None):
    """Сводка summary.json, zip (папки записей + рабочая папка) и итог в консоль; выход: 0 — всё прошло, 1 — иначе.
    Принимает: рабочую папку, голову узла (или None), итоги скриптов, причину отказа запуска (или None)."""
    with open(os.path.join(work, "summary.json"), "w", encoding="utf-8") as fh:
        json.dump({"head": head, "error": error, "results": results}, fh, ensure_ascii=False, indent=1)
    zpath = work + ".zip"
    dirs = sorted({d for r in results for d in r["dirs"]})
    with zipfile.ZipFile(zpath, "w", zipfile.ZIP_DEFLATED) as z:
        for rel in dirs + [os.path.relpath(work, ROOT)]:
            for base, _, files in os.walk(os.path.join(ROOT, rel)):
                for f in files:
                    full = os.path.join(base, f)
                    z.write(full, os.path.relpath(full, ROOT))
    ok = sum(r["ok"] for r in results)
    say("")
    if error:
        say(f"Запуск остановлен: {error}")
    say(f"Итог: прошло {ok} из {len(results)}.")
    for r in results:
        say(f"  {'ок  ' if r['ok'] else 'СБОЙ'} {r['name']}" + ("" if r["ok"] else f": {r['why']}"))
    say("")
    say(f"Архив для отправки: {zpath}")
    sys.exit(0 if ok == len(results) and not error else 1)


def main():
    ap = argparse.ArgumentParser(description="Все записи своего узла Arbitrum одной командой (решение 459)")
    ap.add_argument("--rpc", required=True, help="HTTP JSON-RPC своего узла Arbitrum One, например http://127.0.0.1:8547")
    ap.add_argument("--wallet", help="адрес кошелька для записи приёмки v4 (необязательно; адрес, не ключ)")
    ap.add_argument("--ekubo-from-block", type=int,
                    help="переопределить блок развёртывания ядра Ekubo (по умолчанию — из broadcast-файлов Ekubo)")
    ap.add_argument("--only", action="append", default=[],
                    help="запустить только эти скрипты (имя без .py; через запятую или несколько раз)")
    ap.add_argument("--skip", action="append", default=[], help="пропустить эти скрипты (через запятую или несколько раз)")
    ap.add_argument("--date", help="дата папок записи ГГГГ-ММ-ДД (по умолчанию — сегодня UTC); повтор упавших — дата "
                                   "первого запуска, чтобы ekubo_more.py дописал папку ekubo.py")
    ap.add_argument("--rps", type=float, default=None,
                    help="решение 585: предел запросов в секунду для exec_v6_live, exec_v7_live, gas_l1_q3 (без него — "
                         "они не запускаются, причина в сводке); задан — темп и повтор при 429 у всех скриптов "
                         "(nodepace.py, публичный узел)")
    ap.add_argument("--timeout", type=int, default=None, help="предел времени одного скрипта, с (по умолчанию нет)")
    a = ap.parse_args()
    # Решение 460: «--only a,b» — список через запятую (прогон 20.11.2026: повтор упавших одной строкой).
    a.only = [n.strip() for x in a.only for n in x.split(",") if n.strip()]
    a.skip = [n.strip() for x in a.skip for n in x.split(",") if n.strip()]
    known = [n for n, _, _ in record_steps.steps("", None, None, None)]
    bad = [n for n in a.only + a.skip if n not in known]
    if bad:
        ap.error(f"нет таких скриптов: {', '.join(bad)}; есть: {', '.join(known)}")
    if a.date:
        try:
            datetime.date.fromisoformat(a.date)
        except ValueError:
            ap.error(f"--date {a.date}: нужна дата ГГГГ-ММ-ДД")
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d_%H%M%S")
    work = os.path.join(ROOT, f"arbitrum_record_{stamp}")
    logs = os.path.join(work, "logs")
    os.makedirs(logs, exist_ok=True)
    # Ревью t233, п. 7: дата папок записи — одна на весь запуск (ekubo.py и ekubo_more.py пишут в одну папку).
    os.environ["ARB_RECORD_DATE"] = a.date or stamp[:10]
    # Решение 460: темп GeckoTerminal общий для всех скриптов запуска — время последнего запроса в файле (gt.py).
    if a.rps:
        os.environ["ARB_RPS"] = str(a.rps)
    os.environ["ARB_GT_STAMP"] = os.path.join(work, "gt_last_request.txt")
    try:
        head = int(Node(a.rpc).ok("eth_blockNumber", []), 16)
    except Exception as e:  # noqa: BLE001 — ревью t233, п. 8: узел недоступен — сводка с причиной и zip, код 1
        finish(work, None, [], f"узел {a.rpc} не ответил на eth_blockNumber: {type(e).__name__}: {str(e)[:300]}")
    say(f"Узел отвечает, голова {head}. Журналы: {logs}")
    want = lambda n: (not a.only or n in a.only) and n not in a.skip  # noqa: E731
    results = []
    for name, script, argv in record_steps.steps(a.rpc, a.wallet, a.ekubo_from_block, a.rps):
        if not want(name):
            continue
        say(f"[..] {name} …")
        r = run(name, script, argv, logs, a.timeout)
        relabel(r["dirs"], a.rpc, script)
        results.append(r)
        say(f"[{'ок' if r['ok'] else 'СБОЙ'}] {name} за {r['seconds']} с: "
            + (", ".join(r["dirs"]) or "папок нет") + ("" if r["ok"] else f" — {r['why']}"))
    finish(work, head, results)


if __name__ == "__main__":
    main()
