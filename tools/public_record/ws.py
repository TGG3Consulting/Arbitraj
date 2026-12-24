"""Файл: tools/public_record/ws.py
Что делает: минимальный клиент WebSocket (RFC 6455) на стандартной библиотеке для записи публичных потоков: рукопожатие поверх
  TLS (через HTTPS_PROXY методом CONNECT, если он задан), отправка текстовых кадров с маской, приём текстовых и двоичных
  сообщений (склейка фрагментов), ответ на ping. Сертификат проверяется всегда.
Кто вызывает: tools/public_record/{transfers, cex_public}.py. От чего зависит: стандартная библиотека Python 3.9+.
Ошибки: ConnectionError — отказ рукопожатия, прокси или закрытие потока; TimeoutError — тишина дольше timeout.
"""

import base64
import os
import socket
import ssl
import struct
from urllib.parse import urlparse


class Socket:
    def __init__(self, url, timeout=20):
        u, proxy = urlparse(url), os.environ.get("HTTPS_PROXY") or os.environ.get("https_proxy")
        port = u.port or 443
        if proxy:
            p = urlparse(proxy)
            raw = socket.create_connection((p.hostname, p.port), timeout)
            auth = ""
            if p.username:
                auth = "Proxy-Authorization: Basic " + base64.b64encode(f"{p.username}:{p.password}".encode()).decode() + "\r\n"
            raw.sendall(f"CONNECT {u.hostname}:{port} HTTP/1.1\r\nHost: {u.hostname}:{port}\r\n{auth}\r\n".encode())
            head = self._head(raw)
            if b" 200" not in head.split(b"\r\n")[0]:
                raise ConnectionError(f"прокси: {head[:120]!r}")
        else:
            raw = socket.create_connection((u.hostname, port), timeout)
        self.s = ssl.create_default_context().wrap_socket(raw, server_hostname=u.hostname)
        path = (u.path or "/") + (f"?{u.query}" if u.query else "")
        self.s.sendall((f"GET {path} HTTP/1.1\r\nHost: {u.hostname}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nUser-Agent: curl/8\r\n"
                        f"Sec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        head = self._head(self.s)
        if b" 101" not in head.split(b"\r\n")[0]:
            raise ConnectionError(f"рукопожатие: {head[:200]!r}")

    @staticmethod
    def _head(s):
        got = b""
        while not got.endswith(b"\r\n\r\n"):
            b = s.recv(1)
            if not b:
                raise ConnectionError(f"соединение закрыто: {got[:200]!r}")
            got += b
        return got

    def _read(self, n):
        got = b""
        while len(got) < n:
            b = self.s.recv(n - len(got))
            if not b:
                raise ConnectionError("поток закрыт")
            got += b
        return got

    def _frame(self, op, data):
        mask, n = os.urandom(4), len(data)
        size = bytes([0x80 | n]) if n < 126 else b"\xfe" + struct.pack(">H", n) if n < 65536 else b"\xff" + struct.pack(">Q", n)
        self.s.sendall(bytes([0x80 | op]) + size + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def send(self, text):
        self._frame(1, text.encode())

    def recv(self):
        """Следующее сообщение: str (текст) или bytes (двоичное)."""
        kind, body = None, b""
        while True:
            a, b = self._read(2)
            n = b & 0x7F
            n = struct.unpack(">H", self._read(2))[0] if n == 126 else struct.unpack(">Q", self._read(8))[0] if n == 127 else n
            data, op = self._read(n), a & 15
            if op == 9:
                self._frame(10, data)
            elif op == 8:
                raise ConnectionError(f"поток закрыт: {data[:200]!r}")
            elif op in (0, 1, 2):
                kind, body = kind or op, body + data
                if a & 0x80:
                    return body.decode() if kind == 1 else body

    def close(self):
        self.s.close()
