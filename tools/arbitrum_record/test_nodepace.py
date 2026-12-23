#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/test_nodepace.py
Что проверяет: темп и повтор публичного узла (nodepace.py) и признаки потерянного состояния (stdhttp.py) на ответах,
  которые arb1.arbitrum.io прислал 23.12.2026 (тексты ниже дословно), без сети: HTTP 429 повторяется и в запись не
  попадает; «unsupported block number» (отставший узел) повторяется; пачка больше BATCH_MAX делится и собирается по порядку; «missing trie node» и «historical state» — StaleState;
  ошибка вызова (откат) возвращается как есть; отказ
  узла по окну — исключение (LogsRefused / NodeRefused), окно делится (recnode); без ARB_RPS запрос один и темпа нет.
Кто вызывает: GitHub Actions «Tests (parallel)», часть lib.
Ошибки: AssertionError (код выхода 1).
"""

import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import nodepace  # noqa: E402
import recnode  # noqa: E402
import stdhttp  # noqa: E402

BUSY = b'{"jsonrpc":"2.0","error":{"code":429,"message":"Too Many Requests"}}\n'
TRIE = (b'{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"missing trie node 2757028baa71635a89e6cd693cc4e09830d9'
        b'2027cfb15edcf3e75bc34b15ceeb (path ) state 0x2757028baa71635a89e6cd693cc4e09830d92027cfb15edcf3e75bc34b15ceeb '
        b'is not available, not found"}}\n')
HIST = (b'{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"historical state a45a7be81dc3815551dc9c9dfc0d76c8d917f'
        b'34306e0f560b63fa9fce26e6933 is not available"}}\n')
LAG = b'{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"unsupported block number 535993181"}}\n'
WINDOW = (b'{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"query spans 1999992 blocks (534003914 to 536003905), but '
          b'only 100000 are allowed for this request; narrow the block range, or send one value per position"}}\n')
REVERT = b'{"jsonrpc":"2.0","id":1,"error":{"code":3,"message":"execution reverted"}}\n'


def session(answers):
    """Сессия, у которой транспорт отдаёт записанные ответы по очереди; sent — тела запросов."""
    s, sent = stdhttp.Session(), []

    def send(method, url, body, headers, timeout):
        sent.append(json.loads(body))
        a = answers(sent[-1], len(sent))
        return stdhttp.Response(a[0], a[1], url)
    s._send = send
    return s, sent


def main():
    nodepace.PAUSES = (0, 0)
    os.environ["ARB_RPS"] = "100000"
    s, sent = session(lambda q, n: (429, BUSY) if n == 1 else (200, REVERT))
    assert s.post("https://n/", json={"id": 1}).json()["error"]["code"] == 3 and len(sent) == 2, "429 не повторён"
    s, sent = session(lambda q, n: (429, BUSY))
    try:
        s.post("https://n/", json={"id": 1})
        raise AssertionError("вечный 429 принят за ответ")
    except nodepace.RateLimited:
        assert len(sent) == 3
    nodepace.LAG_PAUSE = 0
    s, sent = session(lambda q, n: (200, LAG if n < 3 else REVERT))
    assert s.post("https://n/", json={"id": 1}).json()["error"]["code"] == 3 and len(sent) == 3, "отставший узел"
    s, sent = session(lambda q, n: (200, json.dumps([{"id": x["id"], "result": hex(x["id"])} for x in q]).encode()))
    n = 2 * nodepace.BATCH_MAX + 1
    got = s.post("https://n/", json=[{"id": i} for i in range(n)]).json()
    assert [x["id"] for x in got] == list(range(n)) and [len(x) for x in sent] == [nodepace.BATCH_MAX] * 2 + [1]
    assert nodepace.weight([{}] * 25) == 25 and nodepace.weight({}) == 1, "темп считает вызовы, а не запросы HTTP"
    for text in (TRIE, HIST):
        s, sent = session(lambda q, n, t=text: (200, t))
        try:
            s.post("https://n/", json={"id": 1})
            raise AssertionError("потерянное состояние принято за ошибку вызова")
        except stdhttp.StaleState:
            assert len(sent) == 1
    # Критика Р1: отказ узла — ошибка, а не «пусто»; eth_getLogs — LogsRefused (окно делится), остальное — NodeRefused.
    for method, want in (("eth_getLogs", stdhttp.LogsRefused), ("eth_call", stdhttp.NodeRefused)):
        s, sent = session(lambda q, n: (200, WINDOW))
        try:
            s.post("https://n/", json={"id": 1, "method": method})
            raise AssertionError(f"{method}: отказ узла принят за ответ")
        except want as e:
            assert recnode.is_timeout(e) and issubclass(want, Exception) == (method == "eth_getLogs")
    s, sent = session(lambda q, n: (200, WINDOW if n < 3 else b'{"jsonrpc":"2.0","id":1,"result":[1]}'))
    fetch = lambda a, b: s.post("https://n/", json={"id": 1, "method": "eth_getLogs"}).json()["result"]  # noqa: E731
    assert recnode.logs_split(fetch, 0, 7999, 1000) == [1, 1, 1] and len(sent) == 5, "окно не поделено"
    asked = []
    got = recnode.recent_logs(lambda a, b: asked.append((a, b)) or ([7] if a <= 500_000 else []), 2_000_000)
    assert got["logs"] == [7] and got["to"] == 2_000_000 and asked[0] == (1_900_001, 2_000_000) and len(asked) == 3
    del os.environ["ARB_RPS"]
    s, sent = session(lambda q, n: (429, BUSY))
    assert s.post("https://n/", json={"id": 1}).status_code == 429 and len(sent) == 1, "без ARB_RPS поведение прежнее"
    print("ok nodepace")


if __name__ == "__main__":
    main()
