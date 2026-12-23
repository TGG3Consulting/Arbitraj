"""Файл: tools/arbitrum_record/record_steps_newfam.py
Что делает: решение 585 ч. 4 — шаги записи новых семейств DEX Arbitrum для record_all.py (проект newfam §10):
  alphix (R1), книги (R2), оракульные AMM (R3), состоявшиеся обмены RFQ (R4). Все — только чтение узла (newfam_rec.py:
  белый список методов, предел --rps), без ключей, подписей и транзакций. R5 (first_run_codes) — прежний шаг
  record_steps.py. Команда для серверного ИИ:
  python3 tools/arbitrum_record/record_all.py --rpc <узел Arbitrum> --only alphix,nabla,brownfi,modules_sim,swaap_txs,renegade_txs,books_clober,books_lighter,books_mangrove,books_sim,first_run_codes
Кто вызывает: tools/arbitrum_record/record_steps.py (steps).
От чего зависит: нет. Ошибок нет.
"""


def steps(rpc):
    """Список (имя, файл, аргументы) новых семейств. Принимает: адрес узла. Ошибок нет."""
    return [
        ("alphix", "alphix.py", ["--rpc", rpc]),
        ("nabla", "oracle_amm.py", ["--rpc", rpc, "--which", "nabla"]),
        ("brownfi", "oracle_amm.py", ["--rpc", rpc, "--which", "brownfi"]),
        ("modules_sim", "modules_sim.py", ["--rpc", rpc]),
        ("swaap_txs", "rfq_txs.py", ["--rpc", rpc, "--which", "swaap"]),
        ("renegade_txs", "rfq_txs.py", ["--rpc", rpc, "--which", "renegade"]),
        # R2 — книги ончейн (books.py).
        ("books_clober", "books.py", ["--rpc", rpc, "--which", "clober"]),
        ("books_lighter", "books.py", ["--rpc", rpc, "--which", "lighter"]),
        ("books_mangrove", "books.py", ["--rpc", rpc, "--which", "mangrove"]),
        ("books_sim", "books_sim.py", ["--rpc", rpc]),
    ]
