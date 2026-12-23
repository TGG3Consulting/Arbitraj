# Запись решения 581, этап 2 — Ambient (Ethereum)

`ambient_26666113.json.gz` (sha256 — `sha256.txt`): блок 26 666 113, публичный узел https://ethereum-rpc.publicnode.com,
только чтение. Скрипт — `rec_ambient.py` (rpc.py — из ../qpause_581_llamma; порт для выбора слов — `croc.py` и `croc_census.py` рядом). Записано 19.12.2026.

- `pools` — ETH/USDC и ETH/USDT, poolIdx 420: CrocImpact.calcImpact (0x3e3e…d0c0, tip 0) на 8 суммах в каждом из четырёх
  режимов (buy × inBase), предел цены как у бота (MAX_SQRT_RATIO − 1 / MIN_SQRT_RATIO), ответ узла как есть;
- `slots` — все слова CrocSwapDex.readSlot (0xaaaa…f688), которые читает порт на этих суммах (677 слов), побайтно как ответ узла.

При записи порт на Python совпал с узлом во всех 64 точках. Тест — tests/qpause_581_ambient.rs.
