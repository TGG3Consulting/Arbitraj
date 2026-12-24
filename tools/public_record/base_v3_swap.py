"""Файл: tools/public_record/base_v3_swap.py
Что делает: П6 (T-BASE-V3-SWAP-ABI) — событие Swap и slot0() пулов 9mm V3, Throne V3, Omni V3 на Base (вид base_native_v3):
  пулы — getPool фабрики справочника «Первый запуск» для пар хабов и комиссий dex.v3_fee_tiers; у пула — код (в нём ищется
  topic0 обоих событий: Uniswap V3 — 7 полей, PancakeSwap V3 — 9), slot0(), liquidity() и последние Swap любого из двух видов;
  рядом slot0() на блоке последнего Swap, если узел его ещё отдаёт (цена события = цена пула).
  Пишет tests/data/base_v3_swap_<дата>/{pools.json, code.json.gz, README.md}.
Кто вызывает: python3 tools/public_record/base_v3_swap.py [--back БЛОКОВ]. От чего зависит: pub.py, config/first_run_dex.json.
Ошибки: отказ узла — наружу; Swap не найден в окне — «swaps»: [] и просмотренное окно.
"""

import argparse
import hashlib
import itertools
import json

import pub

DEX = ("9mm-v3-base", "throne-v3-base", "omni-exchange-v3-base")
TOPICS = {"uniswap": "0xc42079f94a6350d7e6235f29174924f928cc2ac818eb64fed8004e115fbcca67",
          "pancake": "0x19b47279256b2a23a1665c810c8d55a1758940ee09377d4f8d26497a3577dc83"}
HUBS = ("0x4200000000000000000000000000000000000006", "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
        "0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf", "0xd9aaec86b65d86f6a7b5b1b0c42ffa531710b6ca",
        "0xfde4c96c8593536e31f229ea8f37b2ada2699bb2")
SLOT0, LIQ, GET_POOL = "0x3850c7bd", "0x1a686502", "0x1698ee82"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--back", type=int, default=2_000_000)
    ap.add_argument("--rps", type=float, default=4.0)
    a = ap.parse_args()
    node = pub.Rpc(8453, a.rps)
    node.pin()
    book = {p["id"]: p["settings"] for p in json.loads((pub.ROOT / "config/first_run_dex.json").read_text("utf-8"))}
    out, codes = {}, {}
    for dex in DEX:
        s, found = book[dex], []
        for x, y in itertools.combinations(sorted(HUBS), 2):
            for fee in s["dex.v3_fee_tiers"]:
                got = node.call(s["dex.factory"], GET_POOL + pub.word(x) + pub.word(y) + pub.word(int(fee)))["result"]
                if int(got, 16):
                    p = "0x" + got[-40:]
                    found.append({"pool": p, "token0": x, "token1": y, "fee": int(fee), "slot0": node.call(p, SLOT0),
                                  "liquidity": node.call(p, LIQ)})
        found.sort(key=lambda p: -int(p["liquidity"]["result"], 16))
        for p in found:
            code = node.ok("eth_getCode", [p["pool"], node.tag])
            if p is found[0]:
                codes[p["pool"]] = code
            p["code_sha256"] = hashlib.sha256(bytes.fromhex(code[2:])).hexdigest()
            p["topic_in_code"] = {k: "7f" + t[2:] in code for k, t in TOPICS.items()}
        for p in found[:2]:  # два самых ликвидных: последние Swap
            logs, low = node.logs(p["pool"], [list(TOPICS.values())], a.back, step=50_000)
            p["swaps"], p["swap_window"] = logs[-3:], [low, node.block["number"]]
            if logs:
                last = logs[-1]
                tag = {"blockHash": last["blockHash"], "requireCanonical": True}
                try:
                    p["slot0_at_last_swap_block"] = node.rpc("eth_call", [{"to": p["pool"], "data": SLOT0}, tag])
                except pub.Refused as e:
                    p["slot0_at_last_swap_block"] = {"refused": str(e)[:200]}
        out[dex] = {"factory": s["dex.factory"], "pools": found}
        print(dex, [(p["pool"][:10], p["topic_in_code"], len(p.get("swaps", []))) for p in found])
    day = pub.day(node)
    pub.save(f"base_v3_swap_{day}", {"pools.json": {"block": node.block, "dex": out}, "code.json": codes},
             "События Swap и slot0() пулов V3 на Base (П6, T-BASE-V3-SWAP-ABI)",
             [pub.source(node), "Скрипт: tools/public_record/base_v3_swap.py.",
              "Тест: tests/base_v3_swap_abi.rs — какое событие Swap в коде пула и в логах, разбор ABI бота.",
              "code.json.gz — код самого ликвидного пула каждой DEX (в нём тест ищет topic0 события бота)."], gz=("code.json",))


if __name__ == "__main__":
    main()
