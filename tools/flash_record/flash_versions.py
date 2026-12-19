"""Файл: tools/flash_record/flash_versions.py
Что делает: решение 579, этап 4 (поручение координатора: займ и с исполнителем v7 решения 584) — таблица «версия
  исполнителя → код фронта, раскладка фронта, доп. коды» для подмены состояния в живой симуляции заёмщика FlashCycle
  (flash_sim.py) и список SHA-256 подставленных кодов (поле executor_runtime_sha256 записи; в боте его сверяет
  venues/bsc_dex/exec/flash/exec_set.rs runtime_set — тот же порядок: фронт, затем доп. коды по строкам таблицы).
  Доп. код — (метка слота в раскладке фронта, nonce CREATE от фронта, путь runtime): адрес = фронт.create(nonce),
  он пишется в слот метки фронта. Слоты — по меткам solc-раскладки, числа слотов не зашиваются. Строки таблицы можно
  заменить ключом --extra-code «метка:nonce:путь» (повторяемый; пути от contracts/out/).
  v7 — по проекту решения 584 (архитектор 584, 19.12.2026): фронт ArbExecutorV7, движок = v6 побайтно (фронт.create(1),
  слот engine), модуль ArbExecutorV7Native (фронт.create(2), слот native4); файлов contracts/out/v7/ до сборки 584 нет —
  запуск с v7 тогда падает с причиной «нет файла».
Кто вызывает: tools/flash_record/flash_sim.py.
От чего зависит: contracts/out/{,v6/,v7/}ArbExecutor.*, rlp_create и word из flash_sim.py (передаются аргументами).
Ошибки: RuntimeError — нет версии / файла / метки слота в раскладке.
"""
import hashlib
import json
from pathlib import Path

VERSIONS = {
    "v5": {"front": "ArbExecutor.bin-runtime", "layout": "ArbExecutor.layout.json", "extra": []},
    "v6": {"front": "v6/ArbExecutor.bin-runtime", "layout": "v6/ArbExecutor.layout.json",
           "extra": [("engine", 1, "v6/ArbExecutorV6Engine.bin-runtime")]},
    "v7": {"front": "v7/ArbExecutor.bin-runtime", "layout": "v7/ArbExecutor.layout.json",
           "extra": [("engine", 1, "v7/ArbExecutorV6Engine.bin-runtime"),
                     ("native4", 2, "v7/ArbExecutorV7Native.bin-runtime")]},
}


def extra_arg(text):
    """Разбор --extra-code «метка:nonce:путь» → (метка, nonce, путь)."""
    label, nonce, path = text.split(":", 2)
    return label, int(nonce), path


def _read(out, rel):
    """Текст артефакта contracts/out/<rel> (hex) и SHA-256 файла. Ошибка — RuntimeError с путём."""
    p = Path(out) / rel
    if not p.is_file():
        raise RuntimeError(f"нет файла {p} — артефакт версии не собран в этом коде")
    return p.read_text().strip(), hashlib.sha256(p.read_bytes()).hexdigest()


def _slot(layout, label, word):
    """Слот метки раскладки solc (0x + слово). Ошибка — RuntimeError."""
    for s in json.loads(Path(layout).read_text())["storage"]:
        if s["label"] == label:
            return "0x" + word(int(s["slot"]))
    raise RuntimeError(f"в раскладке {layout} нет метки {label}")


def executor_state(out, version, extra_cli, front_addr, owner, wnative, rlp_create, word):
    """Подмена исполнителя версии: {адрес: {code, state}} фронта и доп. кодов и список SHA-256 [фронт, доп. коды].
    Принимает: каталог contracts/out, версию, --extra-code (заменяют строки таблицы), адрес фронта, владельца
    (заёмщик), обёртку натива, rlp_create(sender, nonce) и word(v)."""
    if version not in VERSIONS:
        raise RuntimeError(f"версия {version} не в таблице ({', '.join(VERSIONS)})")
    spec = VERSIONS[version]
    layout = Path(out) / spec["layout"]
    code, sha = _read(out, spec["front"])
    state = {_slot(layout, "owner", word): "0x" + word(owner), _slot(layout, "wnative", word): "0x" + word(wnative)}
    over, shas = {front_addr: {"code": "0x" + code, "state": state}}, [sha]
    for label, nonce, rel in (extra_cli or spec["extra"]):
        addr = rlp_create(front_addr, nonce)
        code, sha = _read(out, rel)
        state[_slot(layout, label, word)] = "0x" + word(addr)
        over[addr] = {"code": "0x" + code, "state": {}}
        shas.append(sha)
    return over, shas
