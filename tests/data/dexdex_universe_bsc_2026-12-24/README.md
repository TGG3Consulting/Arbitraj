# Вселенная пулов DEX ↔ DEX, BSC (П12)

- Узел https://bsc-rpc.publicnode.com (публичный); блок 141194482, хеш 0xc5244ab2697f13e495d9fcb7882c7d65f76d0714f682a7c5e628add0687f2e0a, время 1798105319.
- Скрипт: tools/bsc_record/dexdex_universe.py (allPairs 1000–1099 фабрики PancakeSwap V2, 4 хаба; события создания за последние 4000
  блоков: Uniswap V4, Infinity CL, PancakeSwap V3; реестры пяти фабрик). Только чтение.
- Тесты: tests/dexdex_universe.rs, tests/dexdex_universe_kinds.rs.
- Не покрыто: Balancer V2 (в BSC его нет), Algebra; поведение eth_getLogs за окном узла владельца.

| Файл | SHA-256 |
| --- | --- |
| record.json | 5d693fbc60fcc8d32e9a5d9cac7db688d875e22121d0d3c3a9f35b802830ed92 |
