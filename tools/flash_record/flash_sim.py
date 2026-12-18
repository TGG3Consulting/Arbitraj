#!/usr/bin/env python3
"""Файл: tools/flash_record/flash_sim.py
Что делает: решение 566 (проект DEX↔DEX 14.1 flash_sim_<сеть>, 14.3; review-1: проба Aave и Morpho обязательна до
  первой отправки) — запись живой симуляции заёмщика FlashCycle по КАЖДОМУ кредитору строки dex_dex.lenders на одном
  свежем блоке своего узла, только чтение (eth_simulateV1, eth_call, eth_getCode), без ключей и без отправки:
  - код заёмщика (contracts/out/flash/FlashCycle.bin-runtime) и исполнителя версии --version (v5 — contracts/out/,
    v6 — contracts/out/v6/ + движок) подставляются подменой состояния на будущие адреса кошелька --wallet:
    заёмщик = wallet.create(nonce), исполнитель = заёмщик.create(1), движок v6 = исполнитель.create(1) (EIP-161);
  - вызов 1: кредитор-держатель (адрес с балансом базы — aToken у Aave, сам кредитор у прочих) переводит заёмщику
    комиссию займа (у кредитора без комиссии — 0): возврат amount + fee из пыли заёмщика (без цикла через пулы);
  - вызов 2: flash(Loan, execute(base, amount, base, amount, deadline, []), minProfit = 0, 0, 0) от кошелька — займ,
    колбэк, исполнитель (пустые шаги: вход и выход — база), возврат кредитору, выметание кошельку, CycleDone;
  - «чужой займ» Aave: flashLoanSimple с получателем = заёмщик от постороннего — должен откатиться (И3).
  Записи: raw_rpc.json (все запросы и ответы), summary.json — {chain_id, block, flash_runtime_sha256, cases:
  [{lender, ok, cycle_done, profit_ok, why}]} (формат exec/flash/deploy_gate.rs Summary), lenders.json — чтения книги
  займа (quote/flash_book.rs) на том же блоке: код кредитора (размер, keccak), getReserveData / FLASHLOAN_PREMIUM_TOTAL /
  balanceOf(aToken), balanceOf(кредитор), getProtocolFeesCollector / getFlashLoanFeePercentage, getReservesOf;
  признаки видов и отрицательный ответ — lender_probe.py (суд С-7-2).
Запуск (из корня репозитория, на сервере сети): python3 tools/flash_record/flash_sim.py --rpc http://127.0.0.1:8545
  --net bsc --token <база 0x…> --amount <единиц базы> --wallet <кошелёк 0x…> --wnative <обёртка 0x…> --version v6
  --lender "aave_v3 0x…" --lender "uniswap_v4 0x…" … (строки — как dex_dex.lenders сети).
Кто вызывает: человек / серверный ИИ (промпт судьи).
От чего зависит: tools/bsc_record/rec_rpc.py (Node), tools/arbitrum_record/curve_crypto_rpc.py (keccak256),
  tools/arbitrum_record/stdhttp.py, contracts/out/{flash,v6}/*.
Ошибки: RuntimeError — ответ узла с ошибкой там, где она недопустима; сетевые — как есть.
"""
import argparse
import datetime
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/arbitrum_record"))
sys.path.insert(0, str(ROOT / "tools/bsc_record"))
sys.path.insert(0, str(ROOT / "tools/flash_record"))
from curve_crypto_rpc import keccak256  # noqa: E402
from rec_rpc import Node  # noqa: E402
from lender_probe import negative, probe  # noqa: E402  (суд С-7-2: признаки видов кредиторов)

KINDS = ["aave_v3", "balancer_v2", "balancer_v3", "uniswap_v4", "morpho_blue", "pancake_infinity"]


def sel(sig):
    """Селектор функции по сигнатуре."""
    return keccak256(sig.encode())[:4].hex()


def word(v):
    """Слово ABI: адрес (str 0x…) или целое."""
    if isinstance(v, str):
        return v.lower().replace("0x", "").rjust(64, "0")
    return format(v, "064x")


def rlp_create(sender, nonce):
    """Адрес CREATE: keccak256(rlp([sender, nonce]))[12:] (Yellow Paper, раздел 7)."""
    a = bytes.fromhex(sender[2:])
    n = b"" if nonce == 0 else nonce.to_bytes((nonce.bit_length() + 7) // 8, "big")
    enc_n = n if len(n) == 1 and n[0] < 0x80 else bytes([0x80 + len(n)]) + n
    body = bytes([0x94]) + a + enc_n
    return "0x" + keccak256(bytes([0xC0 + len(body)]) + body)[12:].hex()


def bytes_arg(hexdata):
    """Динамический bytes: длина и данные с дополнением до 32 байт."""
    b = hexdata[2:] if hexdata.startswith("0x") else hexdata
    pad = (64 - len(b) % 64) % 64
    return word(len(b) // 2) + b + "0" * pad


def canon(t):
    """Каноническая запись типа ABI JSON (кортежи — по компонентам)."""
    if t["type"].startswith("tuple"):
        return "(" + ",".join(canon(c) for c in t["components"]) + ")" + t["type"][5:]
    return t["type"]


def abi_sig(path, name):
    """Сигнатура функции из артефакта ABI (числа и кортежи в скрипт не зашиваются)."""
    f = next(x for x in json.loads(Path(path).read_text()) if x.get("type") == "function" and x["name"] == name)
    return name + "(" + ",".join(canon(i) for i in f["inputs"]) + ")"


def execute_call(token, amount, deadline):
    """execute(base, amount, base, amount, deadline, []) — шагов нет; сигнатура — из contracts/out/ArbExecutor.abi."""
    head = sel(abi_sig(ROOT / "contracts/out/ArbExecutor.abi", "execute"))
    return "0x" + head + word(token) + word(amount) + word(token) + word(amount) + word(deadline) + word(6 * 32) + word(0)


def flash_call(kind, lender, token, amount, max_fee, deadline, exec_call):
    """flash((uint8,address,address,uint256,uint256,uint256),bytes,uint256,address,uint256)."""
    head = sel(abi_sig(ROOT / "contracts/out/flash/FlashCycle.abi", "flash"))
    loan = word(kind) + word(lender) + word(token) + word(amount) + word(max_fee) + word(deadline)
    tail = bytes_arg(exec_call)
    return "0x" + head + loan + word(10 * 32) + word(0) + word("0x" + "0" * 40) + word(0) + tail


def layout_slot(path, label):
    """Слот переменной из раскладки solc."""
    v = json.loads(Path(path).read_text())
    return "0x" + word(int(next(s for s in v["storage"] if s["label"] == label)["slot"]))


def main():
    a = argparse.ArgumentParser()
    for k in ("rpc", "net", "token", "wallet", "wnative"):
        a.add_argument("--" + k, required=True)
    a.add_argument("--amount", required=True, type=int)
    a.add_argument("--version", choices=["v5", "v6"], required=True)
    a.add_argument("--lender", action="append", required=True)
    a.add_argument("--out")
    o = a.parse_args()
    node, raw = Node(o.rpc), []

    def rpc(method, params, must=True):
        j = node.call(method, params)
        raw.append({"method": method, "params": params, "response": j})
        return Node.must(j, method)["result"] if must else j

    block = int(rpc("eth_blockNumber", []), 16)
    tag, chain = hex(block), int(rpc("eth_chainId", []), 16)
    head = rpc("eth_getBlockByNumber", [tag, False])
    now = int(head["timestamp"], 16)
    out = ROOT / "contracts/out"
    flash_rt = (out / "flash/FlashCycle.bin-runtime").read_text().strip()
    vdir = out / ("v6" if o.version == "v6" else "")
    exec_rt = (vdir / "ArbExecutor.bin-runtime").read_text().strip()
    nonce = int(rpc("eth_getTransactionCount", [o.wallet, tag]), 16)
    b = rlp_create(o.wallet, nonce)
    x = rlp_create(b, 1)
    eng = rlp_create(x, 1)
    lay = out / "ArbExecutor.layout.json"
    exec_state = {layout_slot(lay, "owner"): "0x" + word(b), layout_slot(lay, "wnative"): "0x" + word(o.wnative)}
    over = {
        b: {"code": "0x" + flash_rt, "state": {"0x" + word(0): "0x" + word(o.wallet), "0x" + word(1): "0x" + word(x)}},
        x: {"code": "0x" + exec_rt, "state": exec_state},
    }
    if o.version == "v6":
        exec_state["0x" + word(2)] = "0x" + word(eng)
        over[eng] = {"code": "0x" + (out / "v6/ArbExecutorV6Engine.bin-runtime").read_text().strip(), "state": {}}

    def call(to, data):
        return rpc("eth_call", [{"to": to, "input": data}, tag], must=False)

    bal = lambda holder: call(o.token, "0x" + sel("balanceOf(address)") + word(holder))  # noqa: E731
    cases, books, done_topic = [], [], "0x" + keccak256(b"CycleDone(address,address,uint256,uint256,uint256)").hex()
    for line in o.lender:
        kind_s, lender = line.split()
        kind = KINDS.index(kind_s)
        code = rpc("eth_getCode", [lender, tag])
        book = {"lender": line, "code_len": (len(code) - 2) // 2,
                "code_keccak": "0x" + keccak256(bytes.fromhex(code[2:])).hex()}
        holder, fee = lender, 0
        if kind_s == "aave_v3":
            rd = call(lender, "0x" + sel("getReserveData(address)") + word(o.token))
            pr = call(lender, "0x" + sel("FLASHLOAN_PREMIUM_TOTAL()"))
            book.update(getReserveData=rd, FLASHLOAN_PREMIUM_TOTAL=pr)
            if "result" not in rd or "result" not in pr:
                cases.append({"lender": line, "ok": False, "cycle_done": False, "profit_ok": False,
                              "why": f"чтение резерва Aave: {rd.get('error') or pr.get('error')}"})
                books.append(book)
                continue
            holder = "0x" + rd["result"][2 + 64 * 8 + 24:2 + 64 * 9]
            fee = -(-o.amount * int(pr["result"], 16) // 10000)
        elif kind_s == "balancer_v2":
            col = call(lender, "0x" + sel("getProtocolFeesCollector()"))
            pct = call("0x" + col.get("result", "0x" + "0" * 40)[-40:], "0x" + sel("getFlashLoanFeePercentage()"))
            book.update(getProtocolFeesCollector=col, getFlashLoanFeePercentage=pct)
            fee = -(-o.amount * int(pct.get("result", "0x0"), 16) // 10 ** 18)
        elif kind_s == "balancer_v3":
            book["getReservesOf"] = call(lender, "0x" + sel("getReservesOf(address)") + word(o.token))
        probe(call, sel, kind_s, lender, book)
        book["balanceOf_holder"] = bal(holder)
        books.append(book)
        deadline = now + 600
        data = flash_call(kind, lender, o.token, o.amount, fee, deadline, execute_call(o.token, o.amount, deadline))
        fund = "0x" + sel("transfer(address,uint256)") + word(b) + word(fee)
        calls = [{"from": holder, "to": o.token, "input": fund}, {"from": o.wallet, "to": b, "input": data}]
        if kind_s == "aave_v3":
            foreign = "0x" + sel("flashLoanSimple(address,address,uint256,bytes,uint16)") + word(b) + word(o.token) + \
                word(o.amount) + word(5 * 32) + word(0) + bytes_arg("0x" + word(0))
            calls.append({"from": o.wnative, "to": lender, "input": foreign})
        payload = {"blockStateCalls": [{"calls": calls, "stateOverrides": over,
                                        "blockOverrides": {"time": hex(now + 1)}}], "validation": False}
        res = rpc("eth_simulateV1", [payload, tag], must=False)
        got = (res.get("result") or [{}])[0].get("calls", [])
        main_c = got[1] if len(got) > 1 else {}
        ok = main_c.get("status") == "0x1"
        logs = main_c.get("logs", [])
        cd = [lg for lg in logs if lg.get("address", "").lower() == b.lower() and lg.get("topics", [""])[0] == done_topic]
        why = None if ok else str(main_c.get("error") or res.get("error"))[:300]
        foreign_ok = None
        if kind_s == "aave_v3":
            foreign_ok = len(got) > 2 and got[2].get("status") == "0x0"
            if not foreign_ok:
                why = (why or "") + "; чужой займ Aave не откатился (И3)"
        cases.append({"lender": line, "ok": ok and foreign_ok is not False, "cycle_done": bool(cd),
                      "profit_ok": bool(cd), "why": why, "fee": fee, "gas": main_c.get("gasUsed")})
    sha = hashlib.sha256((out / "flash/FlashCycle.bin-runtime").read_bytes()).hexdigest()
    summary = {"chain_id": chain, "block": block, "flash_runtime_sha256": sha, "net": o.net,
               "executor_version": o.version, "token": o.token, "amount": str(o.amount), "cases": cases}
    date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
    dst = Path(o.out) if o.out else ROOT / f"tests/data/flash_v1_{o.net}_live_{date}"
    dst.mkdir(parents=True, exist_ok=True)
    (dst / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=1))
    (dst / "lenders.json").write_text(json.dumps({"block": block, "token": o.token, "books": books,
                                                   "negative": negative(call, sel, o.lender)}, indent=1))
    (dst / "raw_rpc.json").write_text(json.dumps(raw))
    print(json.dumps(summary, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
