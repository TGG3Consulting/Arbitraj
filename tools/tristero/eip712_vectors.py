#!/usr/bin/env python3
"""Файл: tools/tristero/eip712_vectors.py
Что делает: решение 585 ч. 4 (группа 4, суд 23.12) — векторы подписи ордера Tristero для теста
  src/venues/bsc_dex/tristero/wire_tests.rs. Типы EIP-712 — дословно из официального SDK tristero 0.4.2 (PyPI,
  src/tristero/permit2.py prepare_data_for_signature: домен name «Permit2», chainId, verifyingContract; типы
  TokenPermissions, OrderParameters, SignedOrder, PermitWitnessTransferFrom), кодирование — eth_account
  encode_typed_data (им же подписывает SDK: sign_typed_data). Пишет tests/data/tristero_eip712_vectors.json
  (входы, domain_separator, struct_hash, digest) и tests/data/tristero_eip712_vectors.json.sha256.
  Сеть, ключи и подписи не нужны: адреса и числа векторов — образцы.
Кто вызывает: разработчик вручную (python3 с eth-account 0.13.x): python3 tools/tristero/eip712_vectors.py
От чего зависит: eth_account (encode_typed_data), eth_utils.keccak. Ошибок нет (кроме ошибок библиотеки).
"""

import hashlib
import json
import os

from eth_account.messages import encode_typed_data
from eth_utils import keccak

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
OUT = os.path.join(ROOT, "tests", "data", "tristero_eip712_vectors.json")

# Дословно permit2.py prepare_data_for_signature (tristero 0.4.2).
TYPES = {
    "EIP712Domain": [
        {"name": "name", "type": "string"},
        {"name": "chainId", "type": "uint256"},
        {"name": "verifyingContract", "type": "address"},
    ],
    "TokenPermissions": [{"name": "token", "type": "address"}, {"name": "amount", "type": "uint256"}],
    "OrderParameters": [
        {"name": "srcAsset", "type": "address"}, {"name": "dstAsset", "type": "address"},
        {"name": "srcQuantity", "type": "uint256"}, {"name": "dstQuantity", "type": "uint256"},
        {"name": "minQuantity", "type": "uint256"}, {"name": "darkSalt", "type": "uint128"},
    ],
    "SignedOrder": [
        {"name": "sender", "type": "address"}, {"name": "parameters", "type": "OrderParameters"},
        {"name": "deadline", "type": "uint256"}, {"name": "target", "type": "address"},
        {"name": "filler", "type": "address"}, {"name": "orderType", "type": "string"},
        {"name": "customData", "type": "bytes[]"},
    ],
    "PermitWitnessTransferFrom": [
        {"name": "permitted", "type": "TokenPermissions"}, {"name": "spender", "type": "address"},
        {"name": "nonce", "type": "uint256"}, {"name": "deadline", "type": "uint256"},
        {"name": "witness", "type": "SignedOrder"},
    ],
}

SAMPLES = [
    {"chain_id": 42161, "permit2": "0x000000000022D473030F116dDEE9F6B43aC78BA3",
     "owner": "0x1111111111111111111111111111111111111111", "spender": "0x2222222222222222222222222222222222222222",
     "filler": "0x3333333333333333333333333333333333333333",
     "src": "0xaf88d065e77c8cC2239327C5EDb3A432268e5831", "dst": "0x82aF49447D8a07e3bd95BD0d56f35241523fBab1",
     "src_qty": 1000000, "dst_qty": 271234567890123, "min_qty": 270000000000000, "dark_salt": 123456789012345678901234567890,
     "nonce": 2 ** 140 + 77, "deadline": 1797000000, "order_type": "SPOT", "custom_data": []},
    {"chain_id": 42161, "permit2": "0x000000000022D473030F116dDEE9F6B43aC78BA3",
     "owner": "0x4444444444444444444444444444444444444444", "spender": "0x5555555555555555555555555555555555555555",
     "filler": "0x6666666666666666666666666666666666666666",
     "src": "0x82aF49447D8a07e3bd95BD0d56f35241523fBab1", "dst": "0xaf88d065e77c8cC2239327C5EDb3A432268e5831",
     "src_qty": 5 * 10 ** 17, "dst_qty": 1234567890, "min_qty": 1230000000, "dark_salt": 1,
     "nonce": 3 ** 90, "deadline": 1797000123, "order_type": "FEATHER", "custom_data": ["0xdeadbeef", "0x"]},
]


def vector(s):
    """Один вектор: вход и хеши по SDK. Ошибок нет."""
    data = {
        "types": TYPES, "primaryType": "PermitWitnessTransferFrom",
        "domain": {"name": "Permit2", "chainId": s["chain_id"], "verifyingContract": s["permit2"]},
        "message": {
            "permitted": {"token": s["src"], "amount": s["src_qty"]}, "spender": s["spender"],
            "nonce": s["nonce"], "deadline": s["deadline"],
            "witness": {
                "sender": s["owner"],
                "parameters": {"srcAsset": s["src"], "dstAsset": s["dst"], "srcQuantity": s["src_qty"],
                               "dstQuantity": s["dst_qty"], "minQuantity": s["min_qty"], "darkSalt": s["dark_salt"]},
                "deadline": s["deadline"], "target": s["owner"], "filler": s["filler"],
                "orderType": s["order_type"], "customData": s["custom_data"],
            },
        },
    }
    m = encode_typed_data(full_message=data)
    digest = keccak(b"\x19" + m.version + m.header + m.body)
    out = {k: (str(v) if isinstance(v, int) else v) for k, v in s.items()}
    out.update({"domain_separator": "0x" + m.header.hex(), "struct_hash": "0x" + m.body.hex(), "digest": "0x" + digest.hex()})
    return out


def main():
    body = json.dumps({"source": "tristero 0.4.2 permit2.py + eth_account encode_typed_data", "vectors": [vector(s) for s in SAMPLES]},
                      ensure_ascii=False, indent=1) + "\n"
    with open(OUT, "w", encoding="utf-8") as fh:
        fh.write(body)
    with open(OUT + ".sha256", "w", encoding="utf-8") as fh:
        fh.write(hashlib.sha256(body.encode()).hexdigest() + "  tristero_eip712_vectors.json\n")
    print("записано:", os.path.relpath(OUT, ROOT))


if __name__ == "__main__":
    main()
