"""Файл: tools/arbitrum_record/stdhttp.py
Что делает: решение 459 (T456-03) — замена пакета requests на стандартную библиотеку Python 3 для скриптов записи узла
  Arbitrum: Тигран запускает их на Windows и на Linux без pip. Та же малая часть интерфейса requests, что используют
  скрипты: post(url, json=, timeout=, headers=), get(url, params=, headers=, timeout=), Session().post / .get, ответ —
  status_code, text, content, json(), raise_for_status(). Узел — постоянное соединение http.client на хост (как
  Session у requests: сотни тысяч eth_call без нового TCP на каждый); при прокси из окружения (HTTP(S)_PROXY) и для
  https — urllib (он сам берёт прокси окружения).
  Решение 460: (1) ответ узла «historical state … is not available» (узел с короткой историей состояния — Nitro,
  state-scheme=path) — исключение StaleState сразу здесь, в одном месте для всех скриптов: такой ответ не может
  попасть в запись как «ошибка вызова»; (2) GeckoTerminal (api.geckoterminal.com) — темп и повтор при 429 (gt.py).
  23.12.2026 (публичный узел arb1.arbitrum.io): то же состояние узел теряет и со словами «missing trie node …» и
  «header not found» (за адресом несколько узлов) — тоже StaleState; темп и повтор при 429 — nodepace.py (ARB_RPS).
Кто вызывает: tools/arbitrum_record/*.py (`import stdhttp as requests`).
От чего зависит: только стандартная библиотека (http.client, urllib, json), gt.py (темп GeckoTerminal), nodepace.py.
Ошибки: HTTPError — raise_for_status при коде ≥ 400; StaleState — узел уже не хранит состояние запрошенного блока;
  сетевые — исключения http.client / urllib как есть (OSError); NodeRefused / LogsRefused — узел отказал (не итог вызова).
"""

import http.client
import socket
import json as _json
import urllib.error
import urllib.parse
import urllib.request

import gt
import nodepace

# Решение 460: текст ошибки узла без состояния блока — факт журнала lb_v22 прогона 20.11.2026 (Nitro, path):
# {'code': -32000, 'message': 'historical state <корень> is not available'}.
STALE_MARKS = (b"historical state", b"is not available")
# Факт 23.12.2026, arb1.arbitrum.io (nitro v3.14.0-rc.1): {'code': -32000, 'message': 'missing trie node … state 0x… is
# not available, not found'} — на том же блоке, где соседний узел отвечает «historical state … is not available».
STALE_MORE = (b'"message":"missing trie node', b'"message":"header not found')


class HTTPError(Exception):
    """Ответ с кодом ≥ 400 (как requests.HTTPError)."""


class StaleState(BaseException):
    """Решение 460: узел ответил «historical state … is not available» — состояния блока записи у него уже нет.
    Наследник BaseException, а не Exception: скрипты, которые пишут ошибку вызова в запись (`except Exception`), его не
    перехватывают — запись не получает «ошибку» вместо данных; ловит только recnode.fresh (новый блок) или выход."""


class NodeRefused(BaseException):
    """Критика 23.12.2026 (Р1): узел отказал в запросе (лимит, окно, параметры, сбой) — это не итог вызова контракта.
    Наследник BaseException: `except Exception` скриптов не превратит отказ в «пусто» или «ошибку вызова» записи."""


class LogsRefused(Exception):
    """Узел отказал в eth_getLogs (окно, объём, таймаут). Exception: recnode.logs_split делит окно; не поделилось —
    скрипт падает."""


# Ошибка, которая и есть итог исполнения: откат (код 3) и остановки EVM; у eth_simulateV1 — коды проверки транзакции
# −38000…−38099 (execution-apis). Любая другая ошибка — отказ узла. Тексты — ответы записей 20.11–23.12.2026 и geth core/vm/errors.go.
EVM_ERRORS = ("execution reverted", "invalid opcode", "out of gas", "invalid jump", "stack underflow", "stack limit",
              "write protection", "return data out of bounds", "contract creation code storage", "max code size",
              "max call depth", "gas uint64 overflow", "insufficient balance", "insufficient funds", "intrinsic gas")


def refused(err):
    """Ошибка JSON-RPC — отказ узла, а не итог исполнения? Ошибок нет."""
    if not isinstance(err, dict):
        return True
    code, text = err.get("code"), str(err.get("message", "")).lower()
    evm = code == 3 or (isinstance(code, int) and -38099 <= code <= -38000) or any(m in text for m in EVM_ERRORS)
    return not evm


def check_refusal(sent, got):
    """Ищет отказ узла в ответе. Принимает: запрос (или пачку) и ответ JSON. Ошибки: LogsRefused — отказ eth_getLogs;
    NodeRefused — отказ в остальных вызовах."""
    methods = {q.get("id"): q.get("method") for q in (sent if isinstance(sent, list) else [sent]) if isinstance(q, dict)}
    for a in got if isinstance(got, list) else [got]:
        err = a.get("error") if isinstance(a, dict) else None
        if err and refused(err):
            m = methods.get(a.get("id")) or next(iter(methods.values()), None)
            raise (LogsRefused if m == "eth_getLogs" else NodeRefused)(f"{m}: {_json.dumps(err, ensure_ascii=False)[:400]}")


class Response:
    """Ответ: код, тело байтами и текстом, заголовки (словарь, имена в нижнем регистре), разбор JSON."""

    def __init__(self, status, body, url, headers=None):
        self.status_code, self.content, self.url = status, body, url
        self.headers = {k.lower(): v for k, v in (headers or {}).items()}

    @property
    def text(self):
        return self.content.decode("utf-8", "replace")

    def json(self):
        """Тело как JSON. Ошибки: ValueError — не JSON."""
        return _json.loads(self.content.decode("utf-8"))

    def raise_for_status(self):
        """Ошибки: HTTPError — код ≥ 400 (текст ответа — в сообщении, первые 300 знаков)."""
        if self.status_code >= 400:
            raise HTTPError(f"HTTP {self.status_code} {self.url}: {self.text[:300]}")


def _proxied(scheme, host):
    """Есть ли прокси окружения для схемы и хоста (тогда — urllib). Ошибок нет."""
    proxies = urllib.request.getproxies()
    return scheme in proxies and not urllib.request.proxy_bypass(host)


class Session:
    """Постоянные соединения по хосту (http без прокси); https и прокси — через urllib."""

    def __init__(self):
        self._conn = {}

    def _send(self, method, url, body, headers, timeout):
        u = urllib.parse.urlsplit(url)
        if u.scheme != "http" or _proxied(u.scheme, u.hostname or ""):
            return _urllib(method, url, body, headers, timeout)
        key = (u.hostname, u.port or 80)
        path = (u.path or "/") + (("?" + u.query) if u.query else "")
        for attempt in (0, 1):
            conn = self._conn.get(key)
            if conn is None:
                conn = http.client.HTTPConnection(key[0], key[1], timeout=timeout)
                self._conn[key] = conn
            # Ревью t233, п. 3: таймаут — на каждый запрос (у открытого соединения — и у его сокета).
            conn.timeout = timeout
            if conn.sock is not None:
                conn.sock.settimeout(timeout)
            try:
                conn.request(method, path, body=body, headers=headers)
                r = conn.getresponse()
                data = r.read()
                return Response(r.status, data, url, dict(r.getheaders()))
            except (socket.timeout, TimeoutError):
                # Ревью t233, п. 4: таймаут чтения — без повтора, исключение сразу.
                conn.close()
                self._conn.pop(key, None)
                raise
            except (ConnectionError, http.client.RemoteDisconnected, http.client.CannotSendRequest,
                    http.client.BadStatusLine):
                # Узел закрыл простаивающее соединение (разрыв, BrokenPipe — подкласс ConnectionError) — одно новое
                # соединение, затем ошибка как есть.
                conn.close()
                self._conn.pop(key, None)
                if attempt:
                    raise
        raise OSError("недостижимо")

    def post(self, url, json=None, data=None, headers=None, timeout=60):
        """POST; json= — тело JSON. Возвращает Response. Ошибки: сетевые (OSError); StaleState — в ответе узла
        «historical state … is not available» (в т.ч. в одном из ответов пачки)."""
        h = dict(headers or {})
        body = data
        if json is not None:
            body = _json.dumps(json).encode("utf-8")
            h.setdefault("Content-Type", "application/json")
        rate = nodepace.rps()
        if rate and isinstance(json, list) and len(json) > nodepace.BATCH_MAX:
            return self._parts(url, json, headers, timeout)
        send = lambda: self._send("POST", url, body, h, timeout)  # noqa: E731
        r = nodepace.paced(send, nodepace.weight(json), rate) if rate else send()
        marks = [STALE_MARKS[0]] if all(m in r.content for m in STALE_MARKS) else [m for m in STALE_MORE if m in r.content]
        if marks:
            at = r.content.find(marks[0])
            raise StaleState(r.content[at:at + 200].decode("utf-8", "replace"))
        if json is not None and r.status_code < 400 and b'"error"' in r.content:
            check_refusal(json, r.json())
        return r

    def _parts(self, url, calls, headers, timeout):
        """Пачка частями ≤ nodepace.BATCH_MAX; ответ — один список, как у целой пачки. Ошибки: как post; часть с кодом
        ≥ 400 или не списком — её Response как есть."""
        out = []
        for s in range(0, len(calls), nodepace.BATCH_MAX):
            r = self.post(url, json=calls[s:s + nodepace.BATCH_MAX], headers=headers, timeout=timeout)
            if r.status_code >= 400 or not isinstance(r.json(), list):
                return r
            out += r.json()
        return Response(200, _json.dumps(out).encode("utf-8"), url)

    def get(self, url, params=None, headers=None, timeout=60):
        """GET; params= — строка запроса. GeckoTerminal — через gt.paced (темп, повтор при 429). Возвращает Response.
        Ошибки: сетевые (OSError)."""
        if params:
            url += ("&" if "?" in url else "?") + urllib.parse.urlencode(params)
        send = lambda: self._send("GET", url, None, dict(headers or {}), timeout)  # noqa: E731
        if gt.is_gt(url):
            r = gt.paced(send)
            if r.status_code == 429 or r.status_code >= 500:  # «пулов нет» и «не ответил» — разное (критика Р1)
                raise NodeRefused(f"GeckoTerminal HTTP {r.status_code} после повторов: {url}")
            return r
        return send()


def _urllib(method, url, body, headers, timeout):
    """Запрос через urllib (https, прокси окружения). Код ≥ 400 — Response, не исключение (как requests)."""
    h = dict(headers)
    h.setdefault("User-Agent", "arbitrum-record/1.0")
    req = urllib.request.Request(url, data=body, headers=h, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return Response(r.status, r.read(), url, dict(r.headers.items()))
    except urllib.error.HTTPError as e:
        return Response(e.code, e.read() or b"", url, dict(e.headers.items()) if e.headers else {})


_default = Session()


def post(url, **kw):
    """Как requests.post (общая сессия модуля)."""
    return _default.post(url, **kw)


def get(url, **kw):
    """Как requests.get (общая сессия модуля)."""
    return _default.get(url, **kw)
