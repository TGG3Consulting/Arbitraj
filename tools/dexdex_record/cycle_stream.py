#!/usr/bin/env python3
"""Файл: tools/dexdex_record/cycle_stream.py
Что делает: решение 573 (этап 3 DEX↔DEX, тест cycle_wallets — «один кошелёк — последовательность решений, причин и
записей signal_rec та же, что у текущего кода») — выгрузка ЗАПИСАННОГО потока циклов живого бота для теста: только
чтение. Из папки данных бота (--data, где arb.sqlite / state.sqlite и signal_log/) за окно --hours:
  1) journal.jsonl — строки журнала видов core.cycle, core.cycle_scan, core.cycle_dry, core.op_error (цикл),
     send.queue*, wallets.changed (по времени);
  2) signals.jsonl — строки журнала сигналов по циклам DEX ↔ DEX (signal_log/*.jsonl.zst, поле kind = "cycle"),
     распакованные (нужен zstd в PATH: `zstd -dc`);
  3) wallet_queue.json — текущие строки таблицы wallet_queue (состояние очередей nonce кошельков).
Ключи, адреса кошельков-секретов и суммы прибыли не выгружаются (поля data журнала — как есть: в них нет секретов;
суммы прибыли в журнале цикла — в тексте сообщения; тест их не сравнивает).
Итог — папка tests/data/dexdex_cycle_stream_<дата UTC>/ и zip для отправки.
Запуск (сервер бота, корень репозитория): python3 tools/dexdex_record/cycle_stream.py --data /путь/к/данным --hours 24
Зависимости: Python 3.8+, стандартная библиотека; zstd (для signal_log).
"""
import argparse, datetime, glob, json, os, shutil, sqlite3, subprocess, sys

KINDS = ("core.cycle", "core.cycle_scan", "core.cycle_dry", "core.op_error", "wallets.changed")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", required=True, help="папка данных бота")
    ap.add_argument("--hours", type=int, default=24)
    ap.add_argument("--out", default=None)
    a = ap.parse_args()
    db = next((p for p in (os.path.join(a.data, n) for n in ("arb.sqlite", "state.sqlite")) if os.path.exists(p)), None)
    if not db:
        sys.exit("нет arb.sqlite / state.sqlite в --data")
    since = (datetime.datetime.utcnow() - datetime.timedelta(hours=a.hours)).isoformat()
    day = datetime.datetime.utcnow().strftime("%Y-%m-%d")
    out = a.out or os.path.join("tests", "data", f"dexdex_cycle_stream_{day}")
    os.makedirs(out, exist_ok=True)
    c = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    with open(os.path.join(out, "journal.jsonl"), "w", encoding="utf-8") as f:
        q = "SELECT at, level, kind, venue, message, data FROM journal WHERE at >= ? ORDER BY id"
        for at, level, kind, venue, msg, data in c.execute(q, (since,)):
            if kind in KINDS or kind.startswith("send.queue"):
                f.write(json.dumps({"at": at, "level": level, "kind": kind, "venue": venue, "message": msg,
                                    "data": json.loads(data) if data else None}, ensure_ascii=False) + "\n")
    rows = [dict(zip([d[0] for d in cur.description], r)) for cur in [c.execute("SELECT * FROM wallet_queue")] for r in cur]
    json.dump(rows, open(os.path.join(out, "wallet_queue.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    n = 0
    with open(os.path.join(out, "signals.jsonl"), "w", encoding="utf-8") as f:
        for p in sorted(glob.glob(os.path.join(a.data, "signal_log", "*.jsonl.zst"))):
            text = subprocess.run(["zstd", "-dc", p], capture_output=True, check=True).stdout.decode("utf-8", "replace")
            for line in text.splitlines():
                if '"cycle"' in line:
                    f.write(line + "\n")
                    n += 1
    with open(os.path.join(out, "README.md"), "w", encoding="utf-8") as f:
        f.write(f"# {os.path.basename(out)}\n\nЗаписанный поток циклов DEX ↔ DEX живого бота за {a.hours} ч до {day} "
                f"(tools/dexdex_record/cycle_stream.py): journal.jsonl, signals.jsonl ({n} строк), wallet_queue.json.\n"
                "Тест: src/core/cycle_wallets — один кошелёк, последовательность решений как у текущего кода.\n")
    z = shutil.make_archive(out, "zip", out)
    print(f"Архив для отправки: {z}")


if __name__ == "__main__":
    main()
