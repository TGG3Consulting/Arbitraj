# Решение 584 — клетки нативного шага Universal Router · base · 2026-12-23

- chainId: 8453
- universal_router: 0xd6145b2d3f379919e8cdeda7b97e37c4b2ca9c40
- universal_router_keccak: 0x816c75fe7f6ccf8fe8b14825091e8dff301fe7ffd4b962f89b2981a747facc08
- permit2: 0x000000000022d473030f116ddee9f6b43ac78ba3
- native_wrapped: 0x4200000000000000000000000000000000000006
- Версия роутера 2.1.2, код 24380 байт
- Блок 74397209, хеш `0x638a913cbd46f224531fc2c69afc402a8577c1730fa71d57098c51fd4e32909a`, время 1798069817 (finalized при записи)
- Узел: https://base-rpc.publicnode.com (reth/v2.8.1-2b20e42/x86_64-unknown-linux-gnu/base/v1.7.0) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк симуляции `0x6db487fc8ce0936233d9632cd741ff148d93f246` (адрес из хеша, ключа нет), вход клетки 100000000000000000 wei обёртки
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 274, "eth_getCode": 3, "eth_simulateV1": 16}
- Источник: `scripts/record_native_ur_cells.py`

Каждая строка summary.json — одна eth_simulateV1 на этом блоке (validation false, подмена: балансы и разрешения кошелька — overrides.json): балансы до, квотеры, контроли above_step (минимум шага = квотер + 1) и above_check (BALANCE_CHECK_ERC20 на единицу выше), обмен с минимумом = квотер, балансы после. Клетки — tools/native_record/cells.py; данные обмена — calls.json (input), сверка с кодированием бота — tests/v4native_584_ur_record.rs. Пулы выбраны до симуляций, пропуски с причинами — pools.json. Правило приёмки — src/venues/bsc_dex/pools/v4_native_ur.rs judge. Все запросы и ответы — raw_rpc.json.gz, SHA-256 файлов — SHA256SUMS. Транзакций нет.
