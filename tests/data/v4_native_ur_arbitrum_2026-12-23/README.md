# Решение 584 — клетки нативного шага Universal Router · arbitrum · 2026-12-23

- chainId: 42161
- universal_router: 0xa51afafe0263b40edaef0df8781ea9aa03e381a3
- universal_router_keccak: 0xc15e8e18812f640245cac34716a18270e3d3288e99b328a410401888ff484720
- permit2: 0x000000000022d473030f116ddee9f6b43ac78ba3
- native_wrapped: 0x82af49447d8a07e3bd95bd0d56f35241523fbab1
- Версия роутера 2.0, код 19499 байт
- Блок 536071923, хеш `0xadb586db9238c872ef4770017437d69e665d61da2e53f170738b633ba4fd0606`, время 1798055622 (finalized при записи)
- Узел: https://arb-one.api.pocket.network (nitro/v3.13.0+b72783f-20261116T155937Z/linux-amd64/go1.27.3) — публичный; хеш блока сверяет сервер публичным узлом https://arb1.arbitrum.io/rpc (промпт, часть 2)
- Кошелёк симуляции `0x9aacc56fb60d3cfc5555a37103d82631baf6bda3` (адрес из хеша, ключа нет), вход клетки 100000000000000000 wei обёртки
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 166, "eth_getCode": 6, "eth_simulateV1": 25}
- Источник: `scripts/record_native_ur_cells.py`

Каждая строка summary.json — одна eth_simulateV1 на этом блоке (validation false, подмена: балансы и разрешения кошелька — overrides.json): балансы до, квотеры, контроли above_step (минимум шага = квотер + 1) и above_check (BALANCE_CHECK_ERC20 на единицу выше), обмен с минимумом = квотер, балансы после. Клетки — tools/native_record/cells.py; данные обмена — calls.json (input), сверка с кодированием бота — tests/v4native_584_ur_record.rs. Пулы выбраны до симуляций, пропуски с причинами — pools.json. Правило приёмки — src/venues/bsc_dex/pools/v4_native_ur.rs judge. Все запросы и ответы — raw_rpc.json.gz, SHA-256 файлов — SHA256SUMS. Транзакций нет.
