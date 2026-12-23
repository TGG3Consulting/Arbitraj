#!/usr/bin/env python3
"""Файл: tools/arbitrum_record/books_scene.py
Что делает: решение 585 ч. 4, запись R2 (сцены) — непустые книги Clober, Mangrove и Lighter и обмен через модуль на 3+
  суммах в обе стороны. Одна сумма = один eth_simulateV1 поверх закреплённого блока, код протоколов НЕ меняется:
  1) создание модуля из contracts/out/newfam пустым адресом D; 2) условный мейкер M (баланс монет и натива — подменой
  слота) даёт разрешение и ставит заявки обычными функциями протокола (MarketRouter.limitBid / limitAsk,
  Mangrove.newOfferByTick, Router.createLimitOrder); живые заявки книги остаются; 3) чтения книги — те же вызовы, что у
  загрузчика бота; 4) квотер протокола на сумме; 5) тейкер W: approve, модуль.swap; 6) балансы W и модуля; 7) чтения
  книги после обмена. Транзакции в сеть не уходят.
  Каждый запрос сразу подряд уходит обоим узлам на ОДНОМ блоке (второй узел — первым: он хранит состояние около
  20 с); ответы сравниваются целиком (вызовы: статус, данные, газ). Разные ответы или ошибка второго узла — в запись.
  Пишет tests/data/arbitrum_books_scene_<дата>/scene.json, meta.json, README.md. Тест — tests/arbitrum_books_scene.rs.
Кто вызывает: вручную: python3 tools/arbitrum_record/books_scene.py --rpc URL1 --rpc2 URL2.
От чего зависит: newfam_rec.py, modules_sim.py (artifact, slot, swap_data, D, W), books_makers.py (сцены протоколов).
Ошибки: код выхода 1 — ни одной сцены; сбой случая пишется в запись.
"""

import argparse
import os

import books_makers as makers
import newfam_rec as r
from modules_sim import D, W, artifact, slot, swap_data

M = "0x00000000000000000000000000000000000a11ce"
RICH = 1 << 100


def module_address():
    """Адрес модуля: CREATE пустого адреса D с nonce 0."""
    return "0x" + r.keccak256(bytes([0xd6, 0x94]) + bytes.fromhex(D[2:]) + bytes([0x80]))[12:].hex()


def payload(scene, slots, tin, tout, amount, tag, time):
    """Запрос eth_simulateV1 одной суммы и имена его вызовов."""
    mod = module_address()
    over = {M: {"balance": hex(10 ** 21)}}
    for t in (scene["a"], scene["b"]):
        diff = {r.mapslot(r.ad(M), slots[t]): "0x" + r.w(RICH)}
        if t == tin:
            diff[r.mapslot(r.ad(W), slots[t])] = "0x" + r.w(amount)
        over[t] = {"stateDiff": diff}
    bal = lambda t, who: {"from": W, "to": t, "input": "0x" + r.sel("balanceOf(address)") + r.ad(who)}  # noqa: E731
    steps = [("module", {"from": D, "input": "0x" + artifact(scene["module"]) + scene["ctor"]})]
    steps += [("maker", dict(c, **{"from": M})) for c in scene["maker"]]
    steps += [("read", {"from": W, "to": to, "input": data}) for to, data in scene["reads"]]
    if scene.get("quoter"):
        to, data = scene["quoter"](tin, tout, amount)
        steps.append(("quoter", {"from": W, "to": to, "input": data}))
    steps.append(("approve", {"from": W, "to": tin, "input": "0x" + r.sel("approve(address,uint256)") + r.ad(mod) + r.w(amount)}))
    steps.append(("swap", {"from": W, "to": mod, "input": swap_data(scene["pool_id"], tin, tout, amount, 1, time + 600)}))
    steps += [("balance", bal(t, who)) for who in (W, mod) for t in (tin, tout)]
    steps += [("after", {"from": W, "to": to, "input": data}) for to, data in scene["reads"]]
    body = [{"blockStateCalls": [{"stateOverrides": over, "calls": [c for _, c in steps],
                                  "blockOverrides": {"time": hex(time + 1)}}], "validation": False}, tag]
    return [n for n, _ in steps], body


def ask(node, body):
    """Вызовы ответа (статус, данные, газ) или {"error"}."""
    try:
        j = node.rpc("eth_simulateV1", body, timeout=120)
    except Exception as e:  # noqa: BLE001 — сбой узла идёт в запись
        return {"error": str(e)[:300]}
    if "result" not in j:
        return {"error": j.get("error")}
    return [{"status": c["status"], "data": c["returnData"], "gas": c["gasUsed"], "error": (c.get("error") or {}).get("message")}
            for c in j["result"][0]["calls"]]


def pinned(n1, n2, back):
    """Свежий общий блок: голова второго узла − back; (номер, хеш, время), хеш обоих узлов совпал."""
    b = min(r.head(n1), r.head(n2)) - back
    two, one = (n.ok("eth_getBlockByNumber", [hex(b), False]) for n in (n2, n1))
    if not one or not two or one["hash"] != two["hash"]:
        raise RuntimeError(f"блок {b}: нет у одного из узлов или хеши разные")
    return b, one["hash"], int(one["timestamp"], 16)


def main():
    ap = argparse.ArgumentParser(description="Сцены книг: заявки мейкера и обмен модулем (решение 585 ч. 4)")
    ap.add_argument("--rpc", required=True)
    ap.add_argument("--rpc2", required=True)
    ap.add_argument("--rps", type=float, default=4.0)
    ap.add_argument("--back", type=int, default=2)
    a = ap.parse_args()
    n1, n2 = r.ReadNode(a.rpc, a.rps), r.ReadNode(a.rpc2, a.rps)
    tag = "latest"  # сборка сцен: только неизменяемое и лучшие цены неподвижных книг
    out, rows = [], []
    for build in makers.SCENES:
        sc = build(n1, tag)
        slots = {t: slot(n1, t, tag) for t in (sc["a"], sc["b"])}
        rec = {k: v for k, v in sc.items() if k not in ("quoter",)} | {"slots": slots, "maker_from": M, "cases": []}
        rec["reads"] = [list(x) for x in sc["reads"]]
        for tin, tout, amounts in sc["sizes"]:
            for amount in amounts:
                b, hsh, time = pinned(n1, n2, a.back)
                names, body = payload(sc, slots, tin, tout, amount, hex(b), time)
                two, one = ask(n2, body), ask(n1, body)
                same = one == two
                rec["cases"].append({"token_in": tin, "token_out": tout, "amount": str(amount), "block": b, "hash": hsh, "names": names,
                                     "node1": one, "node2": "тот же ответ" if same else two})
                sw = one[names.index("swap")] if isinstance(one, list) else one
                rows.append((sc["name"], tin[:8], amount, b, hsh[:12], "да" if same else "НЕТ", sw.get("status") or "ошибка", sw.get("error") or ""))
                print(*rows[-1], [x["error"] for x in one if x["error"]][:2] if isinstance(one, list) else one, flush=True)
        out.append(rec)
    d = r.out_dir("books_scene")
    r.save(d, "scene.json", {"module": module_address(), "wallet": W, "scenes": out})
    r.save(d, "meta.json", {"node1": a.rpc, "node2": a.rpc2, "requests": [n1.n, n2.n]})
    text = ["# Сцены книг (решение 585 ч. 4, R2) — tools/arbitrum_record/books_scene.py", "",
            f"Узел 1: {a.rpc}. Узел 2: {a.rpc2}. Каждый запрос — обоим узлам подряд на одном блоке; «совпало» — весь ответ",
            "(статус, данные и газ каждого вызова). Заявки мейкера стоят только внутри eth_simulateV1.", "",
            "| сцена | вход | сумма | блок | хеш | узлы совпали | обмен |", "|---|---|---|---|---|---|---|"]
    text += [f"| {n} | {t} | {x} | {b} | {h} | {s} | {st} {e} |" for n, t, x, b, h, s, st, e in rows]
    with open(os.path.join(d, "README.md"), "w", encoding="utf-8") as fh:
        fh.write("\n".join(text) + "\n")
    return 0 if out else 1


if __name__ == "__main__":
    raise SystemExit(main())
