"""Файл: tools/public_record/swap_quotes.py
Что делает: решение 770, П1.2 — первые кадры WebSocket пары обмена USDC ↔ USDT: из них бот берёт коэффициент K. BingX — USDC-USDT, Poloniex —
  перевёрнутая USDT_USDC. Пишет tests/data/swap_quotes_<дата>/<биржа>_ws.jsonl и README.md; кадры BingX (GZIP) — распакованный текст.
Кто вызывает: python3 tools/public_record/swap_quotes.py — GitHub Actions, временная ветка.
От чего зависит: two_quotes.py, pub.py, cex_public.py. Только публичные адреса, ключей и подписи нет.
Ошибки: отказ биржи печатается и называется в README; другой адрес вместо неё не берётся.
"""

import time

import pub
import two_quotes as q
from cex_public import unzip


def bingx():
    pong = lambda m: "Pong" if m == "Ping" else None
    ask = q.dump(id="1", reqType="sub", dataType="USDC-USDT@depth20")
    q.frames("bingx", "wss://open-api-ws.bingx.com/market", [ask], ["USDC-USDT"], decode=unzip, reply=pong)


def poloniex():
    ask = q.dump(event="subscribe", channel=["book"], symbols=["USDT_USDC"], depth=20)
    q.frames("poloniex", "wss://ws.poloniex.com/ws/public", [ask], ["USDT_USDC"], 60, ping=q.dump(event="ping"), every=5)


def main():
    facts = []
    for f in (bingx, poloniex):
        at = time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime())
        try:
            f()
            facts.append(f"{f.__name__}: {at}.")
        except (pub.Refused, OSError, ConnectionError, ValueError) as e:
            facts.append(f"{f.__name__}: {at} — ОТКАЗ: {type(e).__name__}: {str(e)[:160]}.")
        print(facts[-1], flush=True)
    print(pub.save(f"swap_quotes_{pub.today()}", q.OUT, "Пара обмена USDC ↔ USDT в потоке BingX и Poloniex (решение 770)",
                   ["GitHub Actions; адреса и подписки — tools/public_record/swap_quotes.py. Ключей нет."] + facts))


if __name__ == "__main__":
    main()
