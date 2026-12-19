"""Файл: tools/flash_record/flash_abi.py
Что делает: решение 579, этап 4 (М7 критики: flash_sim.py ≤ 200 строк, Н9) — вынесенные из flash_sim.py без изменения
  поведения помощники ABI коллектора займа: селектор по сигнатуре, слово ABI, адрес CREATE, динамический bytes,
  каноническая сигнатура из артефакта ABI, слот переменной из раскладки solc.
Кто вызывает: tools/flash_record/{flash_sim, flash_steps_check}.py (flash_sim реэкспортирует имена — их берут
  scripts/record_flash_sim.py и передают в flash_versions.py / flash_steps.py).
От чего зависит: tools/arbitrum_record/curve_crypto_rpc.py (keccak256; путь добавляет вызывающий).
Ошибки: StopIteration — нет функции или метки в артефакте; ValueError — не hex.
"""
import json
from pathlib import Path

from curve_crypto_rpc import keccak256


def sel(sig):
    """Селектор функции по сигнатуре."""
    return keccak256(sig.encode())[:4].hex()


def word(v):
    """Слово ABI: адрес (str 0x…) или целое."""
    if isinstance(v, str):
        return v.lower().replace("0x", "").rjust(64, "0")
    return format(v, "064x")


def rlp_create(sender, nonce):
    """Адрес CREATE: keccak256(rlp([sender, nonce]))[12:] (Yellow Paper, раздел 7)."""
    a = bytes.fromhex(sender[2:])
    n = b"" if nonce == 0 else nonce.to_bytes((nonce.bit_length() + 7) // 8, "big")
    enc_n = n if len(n) == 1 and n[0] < 0x80 else bytes([0x80 + len(n)]) + n
    body = bytes([0x94]) + a + enc_n
    return "0x" + keccak256(bytes([0xC0 + len(body)]) + body)[12:].hex()


def bytes_arg(hexdata):
    """Динамический bytes: длина и данные с дополнением до 32 байт."""
    b = hexdata[2:] if hexdata.startswith("0x") else hexdata
    pad = (64 - len(b) % 64) % 64
    return word(len(b) // 2) + b + "0" * pad


def canon(t):
    """Каноническая запись типа ABI JSON (кортежи — по компонентам)."""
    if t["type"].startswith("tuple"):
        return "(" + ",".join(canon(c) for c in t["components"]) + ")" + t["type"][5:]
    return t["type"]


def abi_sig(path, name):
    """Сигнатура функции из артефакта ABI (числа и кортежи в скрипт не зашиваются)."""
    f = next(x for x in json.loads(Path(path).read_text()) if x.get("type") == "function" and x["name"] == name)
    return name + "(" + ",".join(canon(i) for i in f["inputs"]) + ")"


def layout_slot(path, label):
    """Слот переменной из раскладки solc."""
    v = json.loads(Path(path).read_text())
    return "0x" + word(int(next(s for s in v["storage"] if s["label"] == label)["slot"]))
