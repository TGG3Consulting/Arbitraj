#!/usr/bin/env python3
"""Файл: scripts/record_native_ur_cells.py
Что делает: решение 584 — запись З3 (Ethereum, Universal Router Uniswap 2.1.2) и ЗИ3 (BSC: Universal Router Uniswap 2.0 —
  Uniswap V4; Universal Router PancakeSwap Infinity — Infinity CL и Bin) для правила pools/v4_native_ur.rs judge (G_rec):
  клетки нативного шага, путь из двух нативных пулов, контроли «минимум + 1», остаток роутера (tools/native_record/cells.py).
  Всё состояние — один закреплённый блок (finalized, {"blockHash", "requireCanonical"}); только чтение, без ключей.
  Пишет tests/data/v4_native_ur_<запись>_<дата блока>/: README.md (строки привязки judge), summary.json, pools.json,
  calls.json, overrides.json, raw_rpc.json.gz, SHA256SUMS. Папка есть — ошибка (запись не переписывается).
Кто вызывает: разработчик / судья: python3 scripts/record_native_ur_cells.py ethereum|arbitrum|base|base_infinity|bsc_uniswap|bsc_infinity
  [--rpc URL] [--rps 4] [--out ПАПКА] [--glue].
  --glue (решение 617) — только пути из двух нативных пулов, каждый дважды: с оборотом между шагами (path) и без него
  (path_glue; в BSC ещё и с платежом ur_tip — tip_path_glue); папка v4_native_ur_glue_<запись>_<дата>, в сборку не вшивается.
От чего зависит: tools/native_record/{cells, npools, nnode, urenc}.py, tests/data/native_candidates_*.json (список сети — cand_file).
Адреса: config/first_run_dex.json и docs/BASE_ETHEREUM_SETTINGS.md (Ethereum), tests/data/v4native_bsc_2026-12-19/ur.json
  (BSC — настройки живой площадки), pools/README.md; менеджеры квотеров и фабрики V3 сверяются вызовами на блоке.
"""

import argparse
import datetime
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools/native_record"))
import nnode  # noqa: E402
import cells  # noqa: E402
from curve_crypto_rpc import keccak256  # noqa: E402
from v4live_rpc import adr, sel  # noqa: E402

MC3 = "0xca11bde05977b3631167028862be2a173976ca11"
VAULT = "0x238a358808379702088667322f80ac48bad5e6c4"
P2, P2_CAKE = "0x000000000022d473030f116ddee9f6b43ac78ba3", "0x31c2f6fcff4f8759b3bd5bf0e1084a055615c768"
BSC = dict(chain_id=56, rpc="https://bsc-rpc.publicnode.com", wnative="0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
           ticker="BNB", hop=False, tips=True)
NETS = {
    "ethereum": dict(
        chain_id=1, rpc="https://ethereum-rpc.publicnode.com", wnative="0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2",
        ticker="ETH", hop=True, tips=False, router="0x23617e59a5925b2a4bf75d73ff6711cd0b29de85", version="2.1.2", permit2=P2,
        v3_factory="0x1f98431c8ad98523631ae4a59f267346ea31f984", v3_quoter="0x61ffe014ba17989e743c5f6cb21bf9697530b21e",
        v3_fees=[100, 500, 3000, 10000], families={"v4": dict(
            manager="0x000000000004444c5dc75cb358380d2e3de08a90", quoter="0x99bd42b2b22e531f283b7f8a86dff631eb16a9d1",
            position_manager="0xbd216513d74c8cf14cf4747e6aaa6420ff64ee9e")}),
    # Arbitrum One (решение 585 ч. 8): адреса — строки uniswap-v4-arbitrum и uniswap_v3_arbitrum config/first_run_dex.json; узел —
    # с историей состояния (finalized отстаёт от головы на ≈ 4500 блоков, arb1.arbitrum.io столько надёжно не хранит).
    "arbitrum": dict(
        chain_id=42161, rpc="https://arb-one.api.pocket.network", wnative="0x82af49447d8a07e3bd95bd0d56f35241523fbab1",
        ticker="ETH", hop=False, tips=False, stale_tries=30, router="0xa51afafe0263b40edaef0df8781ea9aa03e381a3", version="2.0", permit2=P2,
        v3_factory="0x1f98431c8ad98523631ae4a59f267346ea31f984", v3_quoter="0x61ffe014ba17989e743c5f6cb21bf9697530b21e",
        v3_fees=[100, 500, 3000, 10000], families={"v4": dict(
            manager="0x360e68faccca8ca495c1b759fd9eee466db9fb32", quoter="0x8928074ca1b241d8ec02815881c1af11e8bc5219",
            position_manager="0xd88f38f930b7952f2db2432cb002e7abbf3dd869")}),
    # Base (OP Stack): адреса — строки uniswap-v4-base и uniswap-v3-base config/first_run_dex.json; finalized отстаёт от головы, узлы
    # за одним адресом разные — тот же запрос на том же блоке повторяется (stale_tries).
    "base": dict(
        chain_id=8453, rpc="https://base-rpc.publicnode.com", wnative="0x4200000000000000000000000000000000000006",
        ticker="ETH", hop=True, tips=False, stale_tries=30, router="0xd6145b2d3f379919e8cdeda7b97e37c4b2ca9c40", version="2.1.2", permit2=P2,
        v3_factory="0x33128a8fc17869897dce68ed026d694621f6fdfd", v3_quoter="0x3d4e44eb1374240ce5f1b871ab261cd16335b76a",
        v3_fees=[100, 200, 300, 400, 500, 3000, 10000], families={"v4": dict(
            manager="0x498581ff718922c3f8e6a244956af099b2652b2b", quoter="0xe1a6c5803e3c44368b171bd680c7d32dfc92ca47",
            position_manager="0x7c5f5a4bbd8fd63184577525326123b519429bdc")}),
    # PancakeSwap Infinity на Base (решение 617): строки pancakeswap-infinity-clmm-base / -lbamm-base и pancakeswap-v3-base справочника.
    "base_infinity": dict(
        chain_id=8453, rpc="https://base-rpc.publicnode.com", wnative="0x4200000000000000000000000000000000000006",
        ticker="ETH", hop=False, tips=False, stale_tries=30, router="0xd9c500dff816a1da21a48a732d3498bf09dc9aeb",
        version="pancakeswap_infinity", permit2=P2_CAKE, v3_factory="0x0bfbcf9fa4f9c56b0f40a671ad40e0805a091865",
        v3_quoter="0xb048bbc1ee6b733fffcfb9e9cef7375518e25997", v3_fees=[100, 500, 2500, 10000], families={
            "infinity_cl": dict(vault=VAULT, manager="0xa0ffb9c1ce1fe56963b0321b32e7a0302114058b",
                                quoter="0xd0737c9762912dd34c3271197e362aa736df0926"),
            "infinity_bin": dict(vault=VAULT, manager="0xc697d2898e0d09264376196696c51d7abbbaa4a9",
                                 quoter="0xc631f4b0fc2dd68ad45f74b2942628db117dd359")}),
    "bsc_uniswap": dict(
        BSC, router="0x1906c1d672b88cd1b9ac7593301ca990f94eae07", version="2.0", permit2=P2,
        v3_factory="0xdb1d10011ad0ff90774d0c6bb92e5c5c8b4461f7", v3_quoter="0x78d78e420da98ad378d7799be8f4af69033eb077",
        v3_fees=[100, 500, 3000, 10000], families={"v4": dict(
            manager="0x28e2ea090877bf75740558f6bfb36a5ffee9e9df", quoter="0x95c086d7fe28add842ee220fef225a777474d781",
            position_manager="0x7a4a5c919ae2541aed11041a1aeee68f1287f95b")}),
    "bsc_infinity": dict(
        BSC, router="0xd9c500dff816a1da21a48a732d3498bf09dc9aeb", version="pancakeswap_infinity", permit2=P2_CAKE,
        v3_factory="0x0bfbcf9fa4f9c56b0f40a671ad40e0805a091865", v3_quoter="0xb048bbc1ee6b733fffcfb9e9cef7375518e25997",
        v3_fees=[100, 500, 2500, 10000], families={
            "infinity_cl": dict(vault=VAULT, manager="0xa0ffb9c1ce1fe56963b0321b32e7a0302114058b",
                                quoter="0xd0737c9762912dd34c3271197e362aa736df0926"),
            "infinity_bin": dict(vault=VAULT, manager="0xc697d2898e0d09264376196696c51d7abbbaa4a9",
                                 quoter="0xc631f4b0fc2dd68ad45f74b2942628db117dd359")}),
}

# Списки кандидатов: общий (Ethereum, BSC) и свои у сетей, снятых позже (tools/native_record/candidates.py).
CANDS = {"arbitrum": ("native_candidates_arbitrum_2026-12-23.json",),
         "base": ("native_candidates_base_2026-12-23.json", "native_candidates_base_infinity_2026-12-24.json")}


def cand_lists(net):
    """Кандидаты сети из её файлов tests/data: {"pools": {ключ: список}, "erc20": {…}}. Ошибки — файловые как есть."""
    out = {"pools": {}, "erc20": {}}
    for name in CANDS.get(net, ("native_candidates_2026-12-23.json",)):
        doc = json.loads((ROOT / "tests/data" / name).read_text("utf-8"))
        for part in out:
            out[part].update(doc[part])
    return out


def phase(node, c, cands, limit, glue=False):
    """Фаза состояния на закреплённом блоке: привязка, выбор пулов, подмена, клетки. Возвращает словарь записи."""
    def body(header, tag):
        c.update(wallet=cells.adr_of(f"arb.584.{c['name']}.wallet"), payee=cells.adr_of(f"arb.584.{c['name']}.payee"),
                 deadline=int(header["timestamp"], 16) + 600, slots={}, funded={})
        checks = [(f["quoter"], "poolManager()", f["manager"]) for f in c["families"].values()]
        for to, fn, want in checks + [(c["v3_quoter"], "factory()", c["v3_factory"])]:
            got, err = node.call(to, "0x" + sel(fn), tag)
            if not got or adr(got, 0) != want:
                raise ValueError(f"{to}.{fn} = {got or err}, ожидался {want}")
        codes = {k: node.ok("eth_getCode", [c[k], tag]) for k in ("router", "permit2", "wnative")}
        skipped, chosen = [], []
        c["slots"][c["wnative"]], err = cells.slots.find(node, tag, c["wnative"], c["wallet"], c["permit2"])
        if err:
            raise RuntimeError(f"слоты обёртки: {err}")
        for fam in c["families"]:
            chosen += cells.choose(node, tag, c, fam, cands.get(f"{c['net']}:{fam}", []), limit, skipped)
        need = {c["wnative"]: 2 * c["amount"], **{p["tokens"][1]: 0 for p in chosen}}
        for p in chosen:
            need[p["tokens"][1]] = max(need[p["tokens"][1]], 2 * p["token_out"])
        c["overrides"] = cells.fund(node, tag, c, need)
        for t in need:
            c["funded"][t] = int(node.ok("eth_call", [{"to": t, "data": "0x" + sel("balanceOf(address)") + cells.ad(c["wallet"])},
                                                     tag, c["overrides"]]), 16)
        jobs = [] if glue else [j for p in chosen for j in cells.pool_cells(c, p, c["tips"])]
        for p, r in [(p, r) for p in chosen for r in chosen if p["tokens"][1] != r["tokens"][1]][:4 * len(c["families"])]:
            out, err = cells.npools.quote_at(node, tag, r, c["wallet"], c["wnative"], r["tokens"][1], p["back"])
            if out:
                cell = cells.path_cell(c, p, dict(r, path_out=out))
                jobs += [cell, cells.glued(cell)] if glue else [cell]
        jobs += [cells.tipped(j) for j in jobs[1:4:2] if glue and c["tips"]]
        rows, calls = [], []
        for j in jobs:
            row, call = cells.run(node, tag, c, *j)
            rows.append(row)
            calls.append(call)
            print(c["name"], row["case"], row["family"], row["pool_id"][:10], row["status"], row["got"] == row["quoter_out"],
                  row["min_plus_one_reverted"], row["router_eth_after"], row["router_weth_after"], row["revert"][:80], flush=True)
        return dict(summary=rows, calls=calls, pools=dict(chosen=chosen, skipped=skipped), codes=codes)
    return body


def readme(c, header, rec, node, date):
    """README.md: строки привязки judge (chainId, адреса, keccak кода роутера) и описание. Ошибок нет."""
    code = bytes.fromhex(rec["codes"]["router"][2:])
    return (
        f"# Решение 584 — клетки нативного шага Universal Router · {c['name']} · {date}\n\n"
        f"- chainId: {c['chain_id']}\n- universal_router: {c['router']}\n- universal_router_keccak: 0x{keccak256(code).hex()}\n"
        f"- permit2: {c['permit2']}\n- native_wrapped: {c['wnative']}\n- Версия роутера {c['version']}, код {len(code)} байт\n"
        f"- Блок {int(header['number'], 16)}, хеш `{header['hash']}`, время {int(header['timestamp'], 16)} (finalized при записи)\n"
        f"- Узел: {node.url} ({header['client']}) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)\n"
        f"- Кошелёк симуляции `{c['wallet']}` (адрес из хеша, ключа нет), вход клетки {c['amount']} wei обёртки\n"
        f"- Запросы: {json.dumps(node.counts, ensure_ascii=False)}\n- Источник: `scripts/record_native_ur_cells.py`\n\n"
        "Каждая строка summary.json — одна eth_simulateV1 на этом блоке (validation false, подмена: балансы и разрешения "
        "кошелька — overrides.json): балансы до, квотеры, контроли above_step (минимум шага = квотер + 1) и above_check "
        "(BALANCE_CHECK_ERC20 на единицу выше), обмен с минимумом = квотер, балансы после. Клетки — tools/native_record/cells.py; "
        "данные обмена — calls.json (input), сверка с кодированием бота — tests/v4native_584_ur_record.rs. Пулы выбраны до "
        "симуляций, пропуски с причинами — pools.json. Правило приёмки — src/venues/bsc_dex/pools/v4_native_ur.rs judge. "
        "Все запросы и ответы — raw_rpc.json.gz, SHA-256 файлов — SHA256SUMS. Транзакций нет.\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("name", choices=sorted(NETS))
    ap.add_argument("--rpc")
    ap.add_argument("--rps", type=float, default=4.0)
    ap.add_argument("--amount", type=int, default=10**17, help="вход клетки, wei обёртки")
    ap.add_argument("--pools", type=int, default=3)
    ap.add_argument("--glue", action="store_true")
    ap.add_argument("--candidates", type=Path, help="по умолчанию — список сети в tests/data")
    ap.add_argument("--out", type=Path)
    a = ap.parse_args()
    c = dict(NETS[a.name], name=a.name, net=a.name.split("_")[0], amount=a.amount, multicall3=MC3)
    node = nnode.Node(a.rpc or c["rpc"], a.rps, c.get("stale_tries", 0))
    cands = (json.loads(a.candidates.read_text("utf-8")) if a.candidates else cand_lists(c["net"]))["pools"]
    header, rec = nnode.pinned(node, c["chain_id"], phase(node, c, cands, a.pools, a.glue))
    date = datetime.datetime.fromtimestamp(int(header["timestamp"], 16), datetime.timezone.utc).strftime("%Y-%m-%d")
    out = a.out or ROOT / f"tests/data/v4_native_ur_{'glue_' * a.glue}{a.name}_{date}"
    docs = dict(summary=rec["summary"], calls=rec["calls"], pools=rec["pools"], overrides=c["overrides"])
    nnode.write(out, docs, readme(c, header, rec, node, date), node.log)
    print(out)


if __name__ == "__main__":
    main()
