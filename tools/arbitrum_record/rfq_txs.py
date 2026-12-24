#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/rfq_txs.py
Что делает: решение 585 ч. 4, запись R4 (проект newfam §6, §10) — состоявшиеся обмены RFQ своим узлом, только чтение:
  --which swaap: события Swap Vault Swaap (docs.swaap.xyz/deployments, Arbitrum 0xd315…6293; ABI Sourcify exact_match
  «Vault»: Swap(bytes32,address,address,uint256,uint256)) — последние --max транзакций: input, квитанция, код Vault.
  --which renegade: логи Darkpool v2 (docs.renegade.fi addresses v2, Arbitrum 0xc5d1…6500) — последние --max
  транзакций, где Darkpool что-то записал: input, квитанция, код Darkpool (keccak — для renegade.roles).
  Поиск идёт назад от головы окнами --step блоков, пока не набрано --max транзакций или не пройдено --log-blocks.
  Пишет tests/data/arbitrum_rfq_txs_<дата>/{swaap.json | renegade.json}, raw_rpc.json, meta.json.
  Тесты — tests/arbitrum_swaap_receipts.rs, tests/arbitrum_renegade_receipts.rs.
Кто вызывает: record_all.py (--only swaap_txs,renegade_txs) или вручную:
  python3 tools/arbitrum_record/rfq_txs.py --rpc URL --which swaap
От чего зависит: newfam_rec.py (только чтение узла, предел --rps). Ключей API, подписей, транзакций нет.
Ошибки: код выхода 2 — у контракта нет кода; иначе 0 (ноль найденных обменов — тоже запись, факт).
"""

import argparse
import sys

import newfam_rec as r

SWAP = r.topic("Swap(bytes32,address,address,uint256,uint256)")
TRANSFER = r.topic("Transfer(address,address,uint256)")
DEFAULT = {"swaap": "0xd315a9c38ec871068fec378e4ce78af528c76293",
           "renegade": "0xc5d1b8096bbdec83bc6049e42822c7483bba6500"}


def main():
    ap = argparse.ArgumentParser(description="Запись обменов RFQ (решение 585 ч. 4, R4)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--which", choices=sorted(DEFAULT), required=True)
    ap.add_argument("--address", default=None, help="контракт (по умолчанию — из официальных адресов)")
    ap.add_argument("--rps", type=float, default=20.0, help="предел запросов в секунду к узлу")
    ap.add_argument("--max", type=int, default=50, help="сколько последних транзакций записать")
    ap.add_argument("--step", type=int, default=500_000, help="окно поиска eth_getLogs, блоков")
    ap.add_argument("--log-blocks", type=int, default=60_000_000, help="предел поиска назад от головы, блоков")
    ap.add_argument("--receipt-rpc", default=None, help="узел квитанций, если узел --rpc старые не отдаёт (arb1, 24.12.2026: "
                    "failed to decode receipt); блок квитанции сверяется с блоком транзакции")
    a = ap.parse_args()
    addr = (a.address or DEFAULT[a.which]).lower()
    node = r.ReadNode(a.rpc, a.rps)
    second = r.ReadNode(a.receipt_rpc, a.rps) if a.receipt_rpc else node
    d = r.out_dir("rfq_txs")
    b = r.head(node)
    contract = r.code(node, addr, hex(b))
    if contract["bytes"] == 0:
        r.finish(node, d, {"error": f"у {addr} нет кода", "block": b, "which": a.which})
        sys.exit(2)
    topics = [SWAP] if a.which == "swaap" else []
    hashes, seen, hi = [], set(), b
    while len(hashes) < a.max and hi > max(0, b - a.log_blocks):
        lo = max(0, hi - a.step + 1, b - a.log_blocks)
        for lg in reversed(r.logs(node, addr, topics, lo, hi)):
            h = lg["transactionHash"]
            if h not in seen:
                seen.add(h)
                hashes.append(h)
        hi = lo - 1
    rows = []
    for h in hashes[: a.max]:
        tx = node.ok("eth_getTransactionByHash", [h])
        rc = second.ok("eth_getTransactionReceipt", [h])
        if rc["blockHash"] != tx["blockHash"]:
            raise RuntimeError(f"{h}: квитанция другого блока")
        rows.append({"hash": h, "tx": {k: tx.get(k) for k in ("from", "to", "input", "value", "nonce", "blockNumber")},
                     "receipt": {"status": rc.get("status"), "blockHash": rc.get("blockHash"),
                                 "gasUsed": rc.get("gasUsed"), "logs": rc.get("logs", [])}})
    r.save(d, f"{a.which}.json", {"block": b, "contract": addr, "code": contract, "transfer_topic": TRANSFER,
                                  "swap_topic": SWAP if a.which == "swaap" else None, "txs": rows})
    r.finish(node, d, {"block": b, "which": a.which, "contract": addr, "txs": len(rows),
                       "searched_from": hi + 1, "receipts_from": a.receipt_rpc or "тот же узел"})


if __name__ == "__main__":
    main()
