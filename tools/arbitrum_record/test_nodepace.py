#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/test_nodepace.py
Что проверяет: темп и повтор публичного узла (nodepace.py) и признаки потерянного состояния (stdhttp.py) на ответах,
  которые arb1.arbitrum.io прислал 23.12.2026 (тексты ниже дословно), без сети: HTTP 429 повторяется и в запись не
  попадает; «unsupported block number» (отставший узел) повторяется; пачка больше BATCH_MAX делится и собирается по порядку; «missing trie node» и «historical state» — StaleState;
  ошибка вызова (откат) возвращается как есть; без ARB_RPS запрос один и темпа нет.
Кто вызывает: GitHub Actions «Tests (parallel)», часть lib.
Ошибки: AssertionError (код выхода 1).
"""

import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import nodepace  # noqa: E402
import stdhttp  # noqa: E402

BUSY = b'{"jsonrpc":"2.0","error":{"code":429,"message":"Too Many Requests"}}\n'
TRIE = (b'{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"missing trie node 2757028baa71635a89e6cd693cc4e09830d9'
        b'2027cfb15edcf3e75bc34b15ceeb (path ) state 0x2757028baa71635a89e6cd693cc4e09830d92027cfb15edcf3e75bc34b15ceeb '
        b'is not available, not found"}}\n')
HIST = (b'{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"historical state a45a7be81dc3815551dc9c9dfc0d76c8d917f'
        b'34306e0f560b63fa9fce26e6933 is not available"}}\n')
LAG = b'{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"unsupported block number 535993181"}}\n'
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
    del os.environ["ARB_RPS"]
    s, sent = session(lambda q, n: (429, BUSY))
    assert s.post("https://n/", json={"id": 1}).status_code == 429 and len(sent) == 1, "без ARB_RPS поведение прежнее"
    print("ok nodepace")


if __name__ == "__main__":
    main()
