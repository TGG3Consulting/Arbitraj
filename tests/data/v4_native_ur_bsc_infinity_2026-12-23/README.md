# Решение 584 — клетки нативного шага Universal Router · bsc_infinity · 2026-12-23

- chainId: 56
- universal_router: 0xd9c500dff816a1da21a48a732d3498bf09dc9aeb
- universal_router_keccak: 0x475a0fac42fef6f5939a066498de529e7b79906eccfbb147ace899c8d21a898b
- permit2: 0x31c2f6fcff4f8759b3bd5bf0e1084a055615c768
- native_wrapped: 0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c
- Версия роутера pancakeswap_infinity, код 24350 байт
- Блок 141032818, хеш `0x02dc6898b354459461551d5a0272823dd64fb1d8a564d8edf98cb9ee2cfe7492`, время 1798032532 (finalized при записи)
- Узел: https://bsc-rpc.publicnode.com (reth-bsc/v1.0.1-287abd0/linux) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк симуляции `0x8c990849cd645f49e550d3aead8026391de3565b` (адрес из хеша, ключа нет), вход клетки 100000000000000000 wei обёртки
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 231, "eth_getCode": 3, "eth_simulateV1": 44}
- Источник: `scripts/record_native_ur_cells.py`

Каждая строка summary.json — одна eth_simulateV1 на этом блоке (validation false, подмена: балансы и разрешения кошелька — overrides.json): балансы до, квотеры, контроли above_step (минимум шага = квотер + 1) и above_check (BALANCE_CHECK_ERC20 на единицу выше), обмен с минимумом = квотер, балансы после. Клетки — tools/native_record/cells.py; данные обмена — calls.json (input), сверка с кодированием бота — tests/v4native_584_ur_record.rs. Пулы выбраны до симуляций, пропуски с причинами — pools.json. Правило приёмки — src/venues/bsc_dex/pools/v4_native_ur.rs judge. Все запросы и ответы — raw_rpc.json.gz, SHA-256 файлов — SHA256SUMS. Транзакций нет.
