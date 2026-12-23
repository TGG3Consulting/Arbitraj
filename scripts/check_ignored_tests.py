#!/usr/bin/env python3
"""Файл: scripts/check_ignored_tests.py
Что делает: сверяет настоящий список игнорируемых тестов с таблицей сторожа tests/data/record_ignore_table.tsv
(решение 585 ч. 4, критика 6e663c336): сторож tests/record_ignore_guard.rs читает исходники, а этот скрипт — вывод
`cargo test … -- --list --ignored` той же части CI. Тест в списке без строки таблицы (метка из макроса, cfg_attr,
строка с опечаткой) — ошибка. Doc-тесты: блок ```ignore печатается как «src/файл.rs - имя (line N)» — тоже нужна строка.
Кто вызывает: .github/workflows/tests.yml, работа tests. Вход: stdin — вывод cargo (stdout и stderr вместе).
Ошибки: код 1 — тест без строки или в выводе нет ни одного списка.
"""
import re
import sys

TABLE = "tests/data/record_ignore_table.tsv"


def listed(text):
    """Пары (бинарник или исходник, имя функции) из вывода cargo test -- --list --ignored; число списков."""
    source, out, lists = "", [], 0
    for line in text.splitlines():
        line = re.sub(r"\x1b\[[0-9;]*m", "", line).strip()
        run = re.match(r"Running (?:unittests )?(\S+) \(", line)
        if run:
            source = run.group(1)
        elif line.startswith("Doc-tests"):
            source = "doc"
        elif line.endswith(": test"):
            out.append((source, line[: -len(": test")]))
        elif re.match(r"\d+ tests?, \d+ benchmarks?$", line):
            lists += 1
    return out, lists


def rows():
    """Строки таблицы: множество пар (файл, функция)."""
    with open(TABLE, encoding="utf-8") as f:
        keys = [x.split("\t")[0] for x in f.read().splitlines() if x and not x.startswith("#")]
    return {tuple(k.split("::", 1)) for k in keys if "::" in k}


def known(source, name, table):
    """Есть ли строка: набор tests/x.rs — его файл или модуль папки tests; src — файл по пути модулей."""
    parts = name.split("::")
    if source == "doc":
        file, _, rest = name.partition(" - ")
        return (file, rest.split(" (line")[0].split("::")[-1]) in table
    if source.startswith("tests/") and len(parts) == 1:
        return (source, name) in table
    root = "tests/" if source.startswith("tests/") else "src/"
    files = [f for f, fn in table if fn == parts[-1] and f.startswith(root)]
    # Модуль может лежать в файле с другим именем (#[path]): достаточно общей папки или имени модуля в пути файла.
    return any(set(parts[:-1]) & set(re.split(r"[/.]", f)) for f in files)


def main():
    found, lists = listed(sys.stdin.read())
    if not lists:
        sys.exit("в выводе cargo нет списков тестов — проверка не состоялась")
    table = rows()
    missing = [f"{s}::{n}" for s, n in found if not known(s, n, table)]
    print(f"списков {lists}, игнорируемых тестов {len(found)}, без строки таблицы {len(missing)}")
    if missing:
        sys.exit("нет строки в " + TABLE + ":\n" + "\n".join(missing))


if __name__ == "__main__":
    main()
