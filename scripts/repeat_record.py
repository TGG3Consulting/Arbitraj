"""Повтор записи узла на втором публичном узле: те же запросы (файл *.raw.json.gz рекордеров two_swaps и woo), сразу
после записи — пока состояние блока доступно. Только чтение.

Запуск: python3 scripts/repeat_record.py --raw FILE.raw.json.gz --rpc URL --out FILE.repeat.json
Сверяется ответ каждого запроса по хешу блока: у eth_simulateV1 — родительский блок и status, returnData, gasUsed каждого
вызова (заголовок симулированного блока у узлов разный), у прочих — result целиком. Запросы без хеша блока (номер головы,
заголовок по номеру) не повторяются. Пишет узлы, хеш блока, число запросов, SHA-256 ответов обоих узлов и расхождения.
"""
import argparse
import concurrent.futures
import gzip
import hashlib
import json
import pathlib
import time
import urllib.request

OUT = pathlib.Path(__file__).resolve().parents[1] / "contracts/out"


def codes():
    """Подстановки рекордеров вместо кода исполнителя: имя или SHA-256 файла → код."""
    out = {}
    for f in OUT.rglob("*.bin-runtime"):
        text = f.read_text()
        code = text.strip().removeprefix("0x")
        for name in (f.name.removesuffix(".bin-runtime"), hashlib.sha256(text.encode()).hexdigest(),
                     hashlib.sha256(bytes.fromhex(code)).hexdigest()):
            out[(name, f)] = code
    return out


def restore(raw, marks):
    for (name, _), code in marks.items():
        for before in ('"0x', '"0xsha256:'):
            raw = raw.replace(f'"code":{before}{name}"', f'"code":"0x{code}"')
    return raw


def plain(method, result):
    if method != "eth_simulateV1":
        return result
    return [dict(parent=b["parentHash"], calls=[[c["status"], c["returnData"], c["gasUsed"]] for c in b["calls"]]) for b in result]


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--raw", required=True)
    a.add_argument("--rpc", required=True)
    a.add_argument("--out", required=True)
    o = a.parse_args()
    text = restore(gzip.open(o.raw, "rt").read(), codes())
    rows = [r for r in json.loads(text) if "blockHash" in json.dumps(r["params"]) and "result" in r["response"]]
    hashes = {p["blockHash"] for r in rows for p in r["params"] if isinstance(p, dict) and "blockHash" in p}

    def ask(r):
        body = json.dumps(dict(jsonrpc="2.0", id=1, method=r["method"], params=r["params"])).encode()
        for attempt in range(8):
            try:
                q = urllib.request.Request(o.rpc, body, {"content-type": "application/json", "user-agent": "rpc-client"})
                with urllib.request.urlopen(q, timeout=30) as f:
                    got = json.load(f)
                if "result" in got:
                    return got["result"]
                last = got.get("error")
            except Exception as e:
                last = str(e)
            time.sleep(0.5 * (attempt + 1))
        return dict(error=last)

    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        got = list(pool.map(ask, rows))
    first, second, diff = [], [], []
    for r, g in zip(rows, got, strict=True):
        ours = plain(r["method"], r["response"]["result"])
        other = g if isinstance(g, dict) and "error" in g else plain(r["method"], g)
        first.append(ours)
        second.append(other)
        if ours != other:
            diff.append(dict(method=r["method"], first=str(ours)[:200], second=str(other)[:200]))
    sha = lambda x: hashlib.sha256(json.dumps(x, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    body = dict(block_hashes=sorted(hashes), second_node=o.rpc, requests=len(rows), equal=len(rows) - len(diff),
                first_answers_sha256=sha(first), second_answers_sha256=sha(second), differences=diff)
    pathlib.Path(o.out).write_text(json.dumps(body, ensure_ascii=False, indent=1) + "\n")
    print(pathlib.Path(o.raw).name, "запросов", len(rows), "равны", body["equal"], [d["second"][:120] for d in diff[:2]])


if __name__ == "__main__":
    main()
