#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/tristero_quote.py
Что делает: решение 585 ч. 4 (R5) — один публичный запрос котировки Tristero V3 (POST …/v3/quotes/, SDK npm tristero
  3.0.0-beta.4, dist/v3/raw.js getQuote) без ключа и подписи; ответ с ценой пишет в
  tests/data/arbitrum_tristero_api_<дата>/quote.json (request, status, at, response). Ничего не подписывает и не
  публикует. Тест — src/venues/bsc_dex/tristero/fills_tests.rs recorded_live_reply_is_parsed.
Кто вызывает: вручную (python3 tools/arbitrum_record/tristero_quote.py --src 0x… --dst 0x… --qty 5000000 --wallet 0x…).
От чего зависит: newfam_rec.py (папка записи). Ошибки: код 2 — ответа с ценой нет (печатает статус и текст).
"""

import argparse
import json
import sys
import time
import urllib.error
import urllib.request

import newfam_rec as r

BASE = "https://v3-prod-api.curly-shadow-6797.workers.dev/v3"


def main():
    ap = argparse.ArgumentParser(description="Котировка Tristero V3 (решение 585 ч. 4, R5)")
    ap.add_argument("--base", default=BASE)
    ap.add_argument("--src", required=True)
    ap.add_argument("--dst", required=True)
    ap.add_argument("--qty", required=True, help="сумма входа в сырых единицах")
    ap.add_argument("--wallet", required=True, help="адрес кошелька (только адрес)")
    ap.add_argument("--chain", default="42161")
    a = ap.parse_args()
    body = {"src_chain_id": a.chain, "dst_chain_id": a.chain, "src_token_address": a.src, "dst_token_address": a.dst,
            "src_token_quantity": a.qty, "src_wallet_address": a.wallet, "dst_wallet_address": a.wallet}
    req = urllib.request.Request(a.base + "/quotes/", json.dumps(body).encode(),
                                 {"content-type": "application/json", "user-agent": "curl/8"})
    at = int(time.time())
    try:
        with urllib.request.urlopen(req, timeout=60) as res:
            status, text = res.status, res.read().decode()
    except urllib.error.HTTPError as e:
        status, text = e.code, e.read().decode()
    print(status, text[:2000])
    if status != 200:
        sys.exit(2)
    d = r.out_dir("tristero_api")
    r.save(d, "quote.json", {"request": body, "status": status, "at": at, "response": json.loads(text)})


if __name__ == "__main__":
    main()
