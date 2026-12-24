"""Файл: tools/public_record/wallet_reads.py
Что делает: чужие публичные кошельки BSC глазами бота (кошельки владельца не участвуют):
  transfers (П10, решение 525) — подписка logs Transfer USDT через WebSocket; для переводов из потока — квитанции по HTTP: три
      транзакции с одним Transfer кошелька и три с двумя и больше Transfer одной монеты у одного кошелька
      → tests/data/transfer_ws_receipt_<дата>/record.json;
  balances (П11, Н-4 решения 563, Т3 решения 579) — на одном блоке aggregate3 balanceOf двух кошельков по базам и одному адресу,
      который balanceOf не отвечает, те же balanceOf по одному и eth_getBalance → tests/data/wallet_bases_<дата>/record.json.
Кто вызывает: python3 tools/public_record/wallet_reads.py [transfers] [balances]. От чего зависит: pub.py, ws.py, bsc_families.py.
Ошибки: отказ узла, закрытый поток — наружу; за предел приёма нужных транзакций нет — RuntimeError.
"""

import collections
import json
import sys
import time

import pub
from bsc_families import BTCB, ETH, USDC, USDT, WBNB, sel
from ws import Socket

WS, MC = "wss://bsc-rpc.publicnode.com", "0xca11bde05977b3631167028862be2a173976ca11"
TRANSFER = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef"
# Кошельки из записей репозитория: биржа 0xf977… (sashimi_ethereum_wallets) и выдуманный владелец симуляций 0x9144… (пустой).
OWNERS = ("0xf977814e90da44bfa03b6295a0616a897441acec", "0x914416a6190364faa3703b8520ad7653cfc2a18b")
NOT_TOKEN = "0xc9a0f685f39d05d835c369036251ee3aeaaf3c47"  # роутер BabyDogeSwap: balanceOf нет — откат внутри пачки


def transfers():
    s, by_tx, need, until = Socket(WS), collections.OrderedDict(), {"single": [], "double": []}, time.time() + 60
    s.send(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "eth_subscribe", "params": ["logs", {"address": USDT, "topics": [TRANSFER]}]}))
    while time.time() < until and len(by_tx) < 400:
        m = json.loads(s.recv())
        if m.get("method") == "eth_subscription":
            log = m["params"]["result"]
            by_tx.setdefault(log["transactionHash"], []).append(log)
    s.close()
    time.sleep(5)
    node = pub.Rpc(56, 3.0)
    for tx, logs in list(by_tx.items())[:-20]:  # последние транзакции потока могли прийти не целиком
        seen = collections.Counter("0x" + t[-40:] for x in logs if int(x["data"], 16) for t in x["topics"][1:3] if x["topics"][1] != x["topics"][2])
        if not seen:
            continue
        wallet, n = seen.most_common(1)[0]
        kind = "double" if n > 1 else "single"
        if len(need[kind]) == 3 or int(wallet, 16) == 0 or len(logs) > 8:
            continue
        rc = node.ok("eth_getTransactionReceipt", [tx])
        if rc:
            need[kind].append({"tx": tx, "wallet": wallet, "ws": logs, "receipt": rc})
        if all(len(v) == 3 for v in need.values()):
            break
    if not all(need.values()):
        raise RuntimeError(f"не набрано: {({k: len(v) for k, v in need.items()})}")
    pub.save(f"transfer_ws_receipt_{pub.today()}", {"record.json": {"token": USDT, **need}}, "Один Transfer через WebSocket и через квитанцию (П10)",
             [f"Поток {WS}, eth_subscribe logs (Transfer USDT); квитанции — {node.url}. Блок и хеш — в каждом логе.",
              "Скрипт: tools/public_record/wallet_reads.py transfers. Тест: tests/transfer_ws_receipt.rs."])
    print({k: [(x["tx"][:10], len(x["ws"]), len(x["receipt"]["logs"])) for x in v] for k, v in need.items()})


def balances():
    node = pub.Rpc(56, 3.0)
    node.pin()
    bases = [WBNB, USDT, USDC, BTCB, ETH, NOT_TOKEN]
    calls = [(b, sel("balanceOf(address)") + pub.word(o)) for o in OWNERS for b in bases]
    head, tail = "", ""
    for to, data in calls:  # Call3(address target, bool allowFailure, bytes callData)
        raw = data[2:]
        body = pub.word(to) + pub.word(1) + pub.word(0x60) + pub.word(len(raw) // 2) + raw.ljust((len(raw) + 63) // 64 * 64, "0")
        head += pub.word(32 * len(calls) + len(tail) // 2)
        tail += body
    data = sel("aggregate3((address,bool,bytes)[])") + pub.word(0x20) + pub.word(len(calls)) + head + tail
    doc = {"block": node.block, "multicall3": MC, "owners": OWNERS, "bases": bases, "input": data, "result": node.call(MC, data)["result"],
           "single": [node.call(to, d) for to, d in calls], "native": [node.ok("eth_getBalance", [o, node.tag]) for o in OWNERS]}
    pub.save(f"wallet_bases_{pub.day(node)}", {"record.json": doc}, "aggregate3 balanceOf двух кошельков по базам (П11)",
             [pub.source(node), "Кошельки — публичные адреса из записей репозитория, не владельца.",
              "Скрипт: tools/public_record/wallet_reads.py balances. Тест: tests/wallet_bases_record.rs."])
    print([str(x)[:80] for x in doc["single"]], doc["native"])


if __name__ == "__main__":
    for name in sys.argv[1:] or ("transfers", "balances"):
        {"transfers": transfers, "balances": balances}[name]()
