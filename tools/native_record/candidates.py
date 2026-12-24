#!/usr/bin/env python3
"""Файл: tools/native_record/candidates.py
Что делает: список кандидатов Uniswap V4 (или PancakeSwap Infinity — --family) сети для записей решения 584 (формат native_candidates_2026-12-23.json): PoolId, имя и
  резерв из открытого API GeckoTerminal, порядок — по резерву; pools — пары с адресом 0x0, erc20 — остальные. Только поиск:
  ключ, крючок и квотер проверяет сборщик на узле.
Кто вызывает: разработчик: python3 tools/native_record/candidates.py arbitrum uniswap-v4-arbitrum --out ФАЙЛ [--pages 3] [--sort h24_volume_usd_desc h24_tx_count_desc].
От чего зависит: tools/arbitrum_record/stdhttp.py (темп GeckoTerminal — gt.py).
Ошибки: отказ GeckoTerminal — NodeRefused; иной код ответа — RuntimeError.
"""

import argparse
import datetime
import hashlib
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "arbitrum_record"))
import stdhttp  # noqa: E402

ZERO = "0x" + "0" * 40


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("network")
    ap.add_argument("dex", help="id DEX у GeckoTerminal")
    ap.add_argument("--pages", type=int, default=3)
    ap.add_argument("--sort", nargs="+", default=["h24_volume_usd_desc"], help="порядки выдачи; списки складываются")
    ap.add_argument("--family", default="v4", choices=("v4", "infinity_cl", "infinity_bin"))
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()
    src, native, erc = [], {}, {}
    for sort, page in [(s, p) for s in a.sort for p in range(1, a.pages + 1)]:
        url = f"https://api.geckoterminal.com/api/v2/networks/{a.network}/dexes/{a.dex}/pools?page={page}&sort={sort}"
        r = stdhttp.get(url, headers={"Accept": "application/json"}, timeout=60)
        if r.status_code != 200:
            raise RuntimeError(f"{url}: HTTP {r.status_code}")
        data = r.json()["data"]
        src.append({"url": url, "sha256_ответа": hashlib.sha256(r.content).hexdigest(), "пулов": len(data)})
        for x in data:
            t, rel = x["attributes"], x["relationships"]
            ids = [rel[s]["data"]["id"].split("_", 1)[1].lower() for s in ("base_token", "quote_token")]
            row = {"pool_id": t["address"].lower(), "name": t["name"], "reserve_usd": int(float(t["reserve_in_usd"] or 0))}
            (native if ZERO in ids else erc)[row["pool_id"]] = row
    order = lambda d: sorted(d.values(), key=lambda x: -x["reserve_usd"])
    key = f"{a.network}:{a.family}"
    doc = {"источник": src, "прочитано": datetime.datetime.now(datetime.timezone.utc).date().isoformat(),
           "порядок": "по reserve_in_usd, убывание; pools — пулы с адресом 0x0 в паре, erc20 — остальные; проверяет скрипт на узле",
           "pools": {key: order(native)}, "erc20": {key: order(erc)}}
    a.out.write_text(json.dumps(doc, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    print({k: len(doc[k][key]) for k in ("pools", "erc20")})


if __name__ == "__main__":
    main()
