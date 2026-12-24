"""Запись «до правок 627»: какие байты уходят в каналы при прежнем коде (база 550614dd6) в сцене tests/private_buy_common.
Считает независимо от Rust: RLP, keccak-256, ECDSA secp256k1 с RFC 6979 и малым s. Проверка — пример из EIP-155.
Запуск: python3 make.py > before.json. Ключ — из примера EIP-155, денег на нём нет."""
import hashlib, hmac, json

P = 2**256 - 2**32 - 977
N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
G = (0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798, 0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8)
KEY = int("46" * 32, 16)


def keccak(data):
    rc, r = [], 1
    for _ in range(24):
        c = 0
        for j in range(7):
            if r & 1:
                c |= 1 << (2**j - 1)
            r = (r << 1) ^ (0x171 if r & 0x80 else 0)
        rc.append(c)
    rot = lambda v, n: ((v << n) | (v >> (64 - n))) & (2**64 - 1) if n else v
    a = [[0] * 5 for _ in range(5)]
    pad = bytearray(data) + b"\x01" + b"\0" * (135 - len(data) % 136)
    pad[-1] |= 0x80
    for o in range(0, len(pad), 136):
        for i in range(17):
            a[i % 5][i // 5] ^= int.from_bytes(pad[o + 8 * i : o + 8 * i + 8], "little")
        for c in rc:
            x5 = [a[x][0] ^ a[x][1] ^ a[x][2] ^ a[x][3] ^ a[x][4] for x in range(5)]
            d = [x5[(x - 1) % 5] ^ rot(x5[(x + 1) % 5], 1) for x in range(5)]
            a = [[a[x][y] ^ d[x] for y in range(5)] for x in range(5)]
            b = [[0] * 5 for _ in range(5)]
            x, y, cur = 1, 0, a[1][0]
            b[0][0] = a[0][0]
            for t in range(24):
                nx, ny = y, (2 * x + 3 * y) % 5
                b[nx][ny] = rot(a[x][y], (t + 1) * (t + 2) // 2 % 64)
                x, y = nx, ny
            a = [[b[x][y] ^ (~b[(x + 1) % 5][y] & b[(x + 2) % 5][y]) for y in range(5)] for x in range(5)]
            a[0][0] ^= c
    return b"".join(a[i % 5][i // 5].to_bytes(8, "little") for i in range(4))


def rlp(v):
    if isinstance(v, int):
        v = v.to_bytes((v.bit_length() + 7) // 8, "big")
    if isinstance(v, bytes):
        if len(v) == 1 and v[0] < 0x80:
            return v
        base, body = 0x80, v
    else:
        base, body = 0xC0, b"".join(map(rlp, v))
    if len(body) < 56:
        return bytes([base + len(body)]) + body
    n = len(body).to_bytes((len(body).bit_length() + 7) // 8, "big")
    return bytes([base + 55 + len(n)]) + n + body


def add(a, b):
    if a is None or b is None:
        return a or b
    if a[0] == b[0] and (a[1] + b[1]) % P == 0:
        return None
    m = (3 * a[0] * a[0] * pow(2 * a[1], -1, P) if a == b else (b[1] - a[1]) * pow(b[0] - a[0], -1, P)) % P
    x = (m * m - a[0] - b[0]) % P
    return x, (m * (a[0] - x) - a[1]) % P


def mul(k):
    r, q = None, G
    while k:
        r, q, k = (add(r, q) if k & 1 else r), add(q, q), k >> 1
    return r


def sign(h):
    mac = lambda k, *m: hmac.new(k, b"".join(m), hashlib.sha256).digest()
    x, z = KEY.to_bytes(32, "big"), (int.from_bytes(h, "big") % N).to_bytes(32, "big")
    v, k = b"\1" * 32, b"\0" * 32
    for b in (b"\0", b"\1"):
        k = mac(k, v, b, x, z)
        v = mac(k, v)
    v = mac(k, v)
    p = mul(int.from_bytes(v, "big"))
    r = p[0] % N
    s = pow(int.from_bytes(v, "big"), -1, N) * (int.from_bytes(h, "big") + r * KEY) % N
    return (p[1] & 1, r, s) if s <= N // 2 else (1 - (p[1] & 1), r, N - s)


def legacy(nonce, price, gas, to, value, data, chain):
    f = [nonce, price, gas, to, value, data]
    y, r, s = sign(keccak(rlp(f + [chain, 0, 0])))
    return "0x" + rlp(f + [35 + 2 * chain + y, r, s]).hex()


def type2(nonce, tip, cap, gas, to, value, data, chain):
    f = [chain, nonce, tip, cap, gas, to, value, data, []]
    y, r, s = sign(keccak(b"\2" + rlp(f)))
    return "0x02" + rlp(f + [y, r, s]).hex()


assert keccak(b"").hex() == "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470"
EIP155 = "0xf86c098504a817c800825208943535353535353535353535353535353535353535880de0b6b3a76400008025a028ef61340bd939bc2195fe537567866003e1a15d3c71ff63e1590620aa636276a067cbe9d8997f761aecb703304b3800ccf555c9f3dc64214b297fb1966a3b6d83"
assert legacy(9, 20 * 10**9, 21000, b"\x35" * 20, 10**18, b"", 1) == EIP155

NONCE, HEAD, GAS, TO, DATA = 7, 24_000_000, 178_150 * 12 // 10, b"\x42" * 20, bytes.fromhex("deadbeef")
GWEI = 10**9
pub = mul(KEY)
ME = keccak(pub[0].to_bytes(32, "big") + pub[1].to_bytes(32, "big"))[12:]
assert ME.hex() == "9d8a62f656a8d1615c1294fd71e9cfb3e4855a4f"
eth = type2(NONCE, 10**8, 135 * 10**7, GAS, TO, 0, DATA, 1)
call = lambda m, p: {"jsonrpc": "2.0", "id": 1, "method": m, "params": p}
swap = lambda price: legacy(NONCE, price, GAS, TO, 0, DATA, 56)
lanes = lambda raw: {
    "blockrazor": call("eth_sendRawTransaction", [raw]),
    "club48": call("eth_sendBundle", [{"txs": [raw], "maxBlockNumber": HEAD + 2}]),
}
print(json.dumps({
    # Цена узла 1 gwei, надбавки нет, минимумы каналов 0.05 gwei.
    "bsc": lanes(swap(GWEI)),
    # Надбавка 10 %.
    "bsc_markup": lanes(swap(11 * GWEI // 10)),
    # Надбавка 10 %, минимум одного канала 1.5 gwei — по нему платят все.
    "bsc_floor": lanes(swap(15 * GWEI // 10)),
    # Чаевые 0.001 BNB единственному каналу: обмен, затем перевод со следующим nonce.
    "bsc_tip": {"club48": call("eth_sendBundle", [{
        "txs": [swap(GWEI), legacy(NONCE + 1, GWEI, GAS, b"\x99" * 20, 10**15, b"", 56)], "maxBlockNumber": HEAD + 2,
    }])},
    # Отмена после bsc_floor: 0 монеты себе с тем же nonce, цена выше на 12.5 %.
    "bsc_cancel": legacy(NONCE, 16875 * GWEI // 10000, GAS, ME, 0, b"", 56),
    "ethereum": {"ethereum_public": call("eth_sendRawTransaction", [eth])},
}, indent=1))
