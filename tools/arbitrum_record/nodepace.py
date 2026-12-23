"""Файл: tools/arbitrum_record/nodepace.py
Что делает: запись с ПУБЛИЧНОГО узла (https://arb1.arbitrum.io/rpc) — темп и повтор запросов к узлу в одном месте для
  всех скриптов папки (stdhttp.Session.post). Включается переменной ARB_RPS (её ставит record_all.py --rps); без неё —
  запросы идут как раньше (свой узел).
  1. Не больше ARB_RPS запросов HTTP в секунду; пачка делится на части ≤ BATCH_MAX вызовов и считается за
     len / BATCH_UNIT запросов: полная часть — раз в секунду при ARB_RPS = 5 (замер arb1.arbitrum.io 23.12.2026: пачка 50
     — ответ, 100 — HTTP 429; 25 вызовов раз в секунду — 1 отказ 429 на 15 пачек, 1 запрос в 0,5 с — 2 на 24).
  2. HTTP 429 (и 502 / 503 / 504 перед узлом) — это отказ очереди, а не ответ узла: тот же запрос повторяется после
     паузы, темп снижается в SLOWER раз и по ответам понемногу (FASTER) возвращается к ARB_RPS, не выше. В запись такой
     ответ не попадает. После PAUSES — RateLimited.
  3. «unsupported block number N» (факт 23.12.2026, nitro v3.14.0-rc.1) — за адресом несколько узлов, этот до блока N ещё
     не дошёл; «failed to call backend endpoint» — сбой балансировщика: тот же запрос на том же блоке повторяется через
     LAG_PAUSE с, до LAG_TRIES раз, затем RateLimited.
  Ответ узла с ошибкой вызова (откат и т. п.) не повторяется и не меняется.
Кто вызывает: tools/arbitrum_record/stdhttp.py. Тест — test_nodepace.py.
От чего зависит: стандартная библиотека.
Ошибки: RateLimited — узел отказывает и после всех пауз (наследник BaseException: скрипты не запишут его как ошибку вызова).
"""

import ipaddress
import os
import sys
import threading
import time
import urllib.parse

BATCH_MAX = 25
BATCH_UNIT = 5
BUSY = (429, 502, 503, 504)
PAUSES = (2, 4, 8, 15, 30, 60, 60)
SLOWER = 1.15
FASTER = 0.99
SLOWEST = 5.0  # темп не ниже ARB_RPS / 5: отказ 429 случаен (соседи по адресу), дальше помогает только пауза
LAG = (b"unsupported block number", b"failed to call backend endpoint")
LAG_TRIES, LAG_PAUSE = 20, 1.0
_lock = threading.Lock()
_state = {"next": 0.0, "factor": 1.0}


class RateLimited(BaseException):
    """Узел отвечает 429 / 5xx и после всех пауз — запись набора прерывается."""


def public(url):
    """Публичный ли узел: имя хоста с точкой или глобальный IP (localhost, частная сеть — свой). Ошибок нет."""
    host = urllib.parse.urlsplit(url).hostname or ""
    try:
        return ipaddress.ip_address(host).is_global
    except ValueError:
        return "." in host


def label(url):
    """Подпись источника записи: «публичный узел <адрес>» или «свой узел Arbitrum One» (адрес своего не пишется)."""
    return f"публичный узел {url}" if public(url) else "свой узел Arbitrum One"


def rps():
    """Предел запросов в секунду (ARB_RPS) или None — темп не задан. Ошибок нет: нечисло или ≤ 0 — None."""
    try:
        v = float(os.environ.get("ARB_RPS", ""))
    except ValueError:
        return None
    return v if v > 0 else None


def weight(calls):
    """Вес запроса: одиночный вызов — 1, пачка — len / BATCH_UNIT, не меньше 1. Ошибок нет."""
    return max(1.0, len(calls) / BATCH_UNIT) if isinstance(calls, list) else 1.0


def _turn(cost, rate):
    """Ждать своей очереди: запрос веса cost при rate запросах в секунду. Ошибок нет."""
    with _lock:
        now = time.monotonic()
        at = max(now, _state["next"])
        _state["next"] = at + cost * _state["factor"] / rate
    if at > now:
        time.sleep(at - now)


def paced(send, cost, rate):
    """Запрос с темпом и повтором при отказе очереди. Принимает: send() → Response, вес (weight), предел в
    секунду. Возвращает: Response. Ошибки: RateLimited; исключения send — как есть."""
    k, lag = 0, 0
    while k <= len(PAUSES):
        _turn(cost, rate)
        r = send()
        if any(m in r.content for m in LAG):
            lag += 1
            if lag > LAG_TRIES:
                raise RateLimited(f"узел {LAG_TRIES} раз не ответил на блок: {r.text[:200]}")
            time.sleep(LAG_PAUSE)
            continue
        if r.status_code not in BUSY:
            with _lock:
                _state["factor"] = max(1.0, _state["factor"] * FASTER)
            return r
        if k == len(PAUSES):
            break
        with _lock:
            _state["factor"] = min(SLOWEST, _state["factor"] * SLOWER)
        print(f"узел HTTP {r.status_code}: пауза {PAUSES[k]} с, темп {rate / _state['factor']:.2f} запросов/с",
              file=sys.stderr, flush=True)
        time.sleep(PAUSES[k])
        k += 1
    raise RateLimited(f"узел отвечает HTTP {r.status_code} после {len(PAUSES)} пауз")
