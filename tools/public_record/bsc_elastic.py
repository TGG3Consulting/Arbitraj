"""Файл: tools/public_record/bsc_elastic.py
Что делает: П2 — запись пулов KyberSwap Elastic v2 BSC (до трёх с ликвидностью у пар хабов) на закреплённом блоке: состояние, тики и
  ответы QuoterV2 в формате tools/arbitrum_record/kyber_elastic_ticks.py record_pool.
Кто вызывает: bsc_families.py elastic. От чего зависит: pub.py, bsc_abi.py, kyber_elastic_ticks.py, stdhttp.py (NodeRefused).
Ошибки: отказ узла — NodeRefused / pub.Refused наружу; квотер не ответил ни разу — RuntimeError.
"""

import argparse

import pub
from bsc_abi import BTCB, ETH, USDC, USDT, WBNB, adr, get, num
from kyber_elastic_ticks import record_pool
from stdhttp import NodeRefused


class ElasticNode:
    """Узел для kyber_elastic_ticks.record_pool: откат — RuntimeError (пишется в запись), отказ узла — NodeRefused наружу."""

    def __init__(self, node):
        self.node = node

    def eth_call(self, to, data, tag):
        try:
            r = self.node.rpc("eth_call", [{"to": to, "data": "0x" + data}, tag])
        except pub.Refused as e:
            raise NodeRefused(str(e)) from e
        if "error" in r:
            raise RuntimeError(str(r["error"]))
        return r["result"]


def elastic(node):
    ver = {"factory": "0xc7a590291e07b9fe9e64b86c58fd8fc764308c4a", "quoter": "0x4d47fd5a29904dae0ef51b1c450c9750f15d7856",
           "reader": "0x8fd8cb948965d9305999d767a02bf79833eadbb3"}  # KyberSwap Elastic v2, docs.kyberswap.com (адреса сетей общие)
    hubs, found = (WBNB, USDT, USDC, ETH, BTCB, "0xe9e7cea3dedca5984780bafc599bd69add087d56"), []
    for i, x in enumerate(hubs):
        for y in hubs[i + 1:]:
            for fee in (8, 10, 40, 300, 1000):
                got = get(node, ver["factory"], "getPool(address,address,uint24)", x, y, fee)
                if got and num(got):
                    live = num(get(node, adr(got), "getLiquidityState()"))
                    found.append((live, adr(got)))
    pools = [a for live, a in sorted(found, reverse=True) if live][:3]
    args = argparse.Namespace(tick_chunk=1000, sizes="0.0001,0.01,1,10")
    recs = [record_pool(ElasticNode(node), a, ver, args, node.tag) for a in pools]
    if not any("ok" in q for r in recs for q in r["quotes"]):
        raise RuntimeError("квотер Elastic не ответил ни разу")
    return f"elastic_{pub.day(node)}", "responses.json", {"found": len(found), "pools": recs}, "KyberSwap Elastic v2", "bsc_dex_elastic_record.rs"
