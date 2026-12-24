"""Файл: tools/public_record/bsc_abi.py
Что делает: общее скриптов записи: селектор по сигнатуре, чтение eth_call на закреплённом блоке, слова ответа ABI и адреса
  монет-хабов BSC (USDT, WBNB, USDC, BTCB, ETH, THE; NATIVE — метка нативной монеты в стейблсвапах).
Кто вызывает: tools/public_record/*.py. От чего зависит: pub.py, tools/arbitrum_record/camelot_v2.py (keccak256).
Ошибки: отказ узла — pub.Refused наружу; откат и пустой ответ у get — None.
"""

import sys

import pub

sys.path.insert(0, str(pub.ROOT / "tools/arbitrum_record"))
from camelot_v2 import keccak256  # noqa: E402

W = pub.word
USDT, WBNB = "0x55d398326f99059ff775485246999027b3197955", "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c"
USDC, BTCB, ETH = ("0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d", "0x7130d2a12b9bcbfae4f2634d864a1ee1ce3ead9c",
                   "0x2170ed0880ac9a755fd29b2688956bd959f933f8")
NATIVE = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
THE = "0xf4c8e32eadec4bfe97e0f595add0f4450a863a11"


def sel(sig):
    return "0x" + keccak256(sig.encode()).hex()[:8]


def get(node, to, sig, *args):
    """Ответ eth_call на закреплённом блоке или None (откат, пусто)."""
    r = node.call(to, sel(sig) + "".join(W(a) for a in args)).get("result")
    return r if r and r != "0x" else None


def num(h, i=0):
    return int(h[2 + 64 * i:66 + 64 * i], 16)


def adr(h, i=0):
    return "0x" + h[26 + 64 * i:66 + 64 * i]


def decimals(node, t):
    return 18 if t == NATIVE else num(get(node, t, "decimals()"))
