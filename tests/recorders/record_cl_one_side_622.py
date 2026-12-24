"""Запись решения 622 (К22): пулы Uniswap V4 без крючка с ликвидностью только с одной стороны цены, сеть Ethereum.

Только чтение публичного узла (eth_call на одном закреплённом блоке), транзакций нет. Пишет
tests/data/cl_one_side_622/raw_rpc.json: {chain, block, pools: [{id, words}], calls: [{name, params, result | error}]}.
Круг проверяет сам контракт: V4Quoter.quoteExactInput с путём USDC → монета → USDC через ОДИН пул проводит оба обмена
подряд в одном unlock — второй видит состояние после первого.
Запуск: python3 tests/recorders/record_cl_one_side_622.py <адрес узла> <файл> (нужен pycryptodome).
"""
import json
import sys
import urllib.request

from Crypto.Hash import keccak

URL, OUT = sys.argv[1], sys.argv[2]
# Развёртывания Uniswap V4 в Ethereum: https://docs.uniswap.org/contracts/v4/deployments
VIEW = "0x7ffe42c4a5deea5b0fec41c94c136cf115597227"
POSM = "0xbd216513d74c8cf14cf4747e6aaa6420ff64ee9e"
QUOTER = "0x52f0e24d1c21c8a0cb1e5a5dd6198556bd9e1203"
USDC = 0xA0B86991C6218B36C1D19D4A2E9EB0CE3606EB48
# Первые три — ликвидность только выше цены (одни монеты), последний — только ниже (один USDC).
POOLS = [
    "0x8c948ed777207e1c47189a92d6c39089da54ea1c6b3eade43c642d70eea9327b",
    "0x78152e512f08928a30a2887b6116550a1614ed048e48e5c2b1536d3190be456c",
    "0x66b8f861532c705bb9921104c8d6aee9b6c274fe1291274324fd849fd0bbc42f",
    "0x0ba569cb120c28c24a8cfdd74f6459a71b50382575f7da28046031d424281425",
]
AMOUNT = 20 * 10**6


def rpc(method, params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    head = {"content-type": "application/json", "user-agent": "curl/8"}
    with urllib.request.urlopen(urllib.request.Request(URL, body, head), timeout=30) as r:
        return json.load(r)


def data(sig, *words):
    return "0x" + keccak.new(digest_bits=256, data=sig.encode()).hexdigest()[:8] + "".join(
        f"{w % (1 << 256):064x}" for w in words)


def signed(x):
    return x - (1 << 256) if x >> 255 else x


block = rpc("eth_blockNumber", [])["result"]
calls, pools = [], []


def call(name, to, payload):
    params = [{"to": to, "data": payload}, block]
    r = rpc("eth_call", params)
    calls.append({"name": name, "params": params, **{k: r[k] for k in ("result", "error") if k in r}})
    return r.get("result")


def words(hexed):
    return [int(hexed[2 + i:66 + i], 16) for i in range(0, len(hexed) - 2, 64)]


for pool in POOLS:
    pid = int(pool, 16)
    key = words(call(f"{pool} poolKeys", POSM, data("poolKeys(bytes25)", pid >> 56 << 56)))
    slot = words(call(f"{pool} getSlot0", VIEW, data("getSlot0(bytes32)", pid)))
    call(f"{pool} getLiquidity", VIEW, data("getLiquidity(bytes32)", pid))
    spacing, at = signed(key[3]), (signed(slot[1]) // signed(key[3])) >> 8
    for w in range(at - 2, at + 3):
        bits = words(call(f"{pool} getTickBitmap {w}", VIEW, data("getTickBitmap(bytes32,int16)", pid, w)))[0]
        for i in range(256):
            if bits >> i & 1:
                tick = (w * 256 + i) * spacing
                call(f"{pool} getTickLiquidity {tick}", VIEW, data("getTickLiquidity(bytes32,int24)", pid, tick))
    coin = key[1] if key[0] == USDC else key[0]

    def path(tokens, amount):
        """quoteExactInput: exactCurrency = USDC, все шаги — этот же пул."""
        out, heads, tails = [0x20, USDC, 0x60, amount, len(tokens)], [], []
        for t in tokens:
            heads.append(32 * len(tokens) + 32 * len(tails))
            tails += [t, key[2], key[3], key[4], 0xA0, 0]
        return data("quoteExactInput((address,(address,uint24,int24,address,bytes)[],uint128))", *out, *heads, *tails)

    call(f"{pool} quote buy {AMOUNT}", QUOTER, path([coin], AMOUNT))
    call(f"{pool} quote round {AMOUNT}", QUOTER, path([coin, USDC], AMOUNT))
    pools.append({"id": pool, "words": [at - 2, at + 2]})

with open(OUT, "w") as f:
    json.dump({"chain": 1, "block": block, "pools": pools, "calls": calls}, f, indent=1)
    f.write("\n")
