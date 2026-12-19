"""Файл: tools/arbitrum_record/gas_q3_parse.py
Что делает: решение 585 — разбор записи вопроса 3 решения 437 (gas_l1_q3.py): тело вызова
  NodeInterface.gasEstimateComponents(address,bool,bytes) (селектор 0xc94e6eeb — запись своего узла
  tests/data/arbitrum_node_2026-11-19/05_*.json), разбор его ответа (gasEstimate, gasEstimateForL1, baseFee,
  l1BaseFeeEstimate — node/arb_gas.rs) и сводка с квитанцией (gasUsed, gasUsedForL1 — поле квитанции Nitro, у других
  сетей его нет, effectiveGasPrice) и газом eth_simulateV1. Ошибок-исключений нет: отсутствующее поле — None.
Кто вызывает: gas_l1_q3.py; test_recorders_585.py (на записях Arbitrum 05_* и квитанции Base).
От чего зависит: стандартная библиотека.
"""

SELECTOR = "c94e6eeb"  # keccak("gasEstimateComponents(address,bool,bytes)")[:4] — запись 05_* своего узла


def _w(x):
    return format(x, "064x")


def components_call(to, data):
    """Данные eth_call gasEstimateComponents(to, false, data) (ABI: адрес, bool, смещение 0x60, длина, байты)."""
    raw = bytes.fromhex(data[2:] if data.startswith("0x") else data)
    body = _w(int(to, 16)) + _w(0) + _w(0x60) + _w(len(raw)) + raw.hex() + "00" * ((-len(raw)) % 32)
    return "0x" + SELECTOR + body


def components(result):
    """Ответ eth_call (hex) → {gas_estimate, gas_for_l1, base_fee, l1_base_fee}; не 4 слова — None."""
    h = result[2:] if isinstance(result, str) and result.startswith("0x") else None
    if not h or len(h) < 256:
        return None
    words = [int(h[64 * i:64 * (i + 1)], 16) for i in range(4)]
    return dict(zip(("gas_estimate", "gas_for_l1", "base_fee", "l1_base_fee"), words))


def _int(v):
    return int(v, 16) if isinstance(v, str) and v.startswith("0x") else None


def summary(receipt, sim, comp):
    """Сводка: квитанция, газ симуляции (первый вызов) и части оценки. Принимает ответы узла как есть
    ({result}/{error} у sim и comp). Ошибок нет."""
    calls = ((sim or {}).get("result") or [{}])[0].get("calls") or [{}]
    parts = components((comp or {}).get("result"))
    return {
        "receipt_gas_used": _int(receipt.get("gasUsed")),
        "receipt_gas_used_for_l1": _int(receipt.get("gasUsedForL1")),
        "receipt_effective_gas_price": _int(receipt.get("effectiveGasPrice")),
        "sim_gas_used": _int(calls[0].get("gasUsed")),
        "sim_status": calls[0].get("status"),
        "sim_error": (sim or {}).get("error"),
        "estimate": parts,
        "estimate_error": (comp or {}).get("error"),
    }
