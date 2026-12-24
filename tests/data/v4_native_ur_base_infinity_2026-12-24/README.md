# Решение 584 — клетки нативного шага Universal Router · base_infinity · 2026-12-24

- chainId: 8453
- universal_router: 0xd9c500dff816a1da21a48a732d3498bf09dc9aeb
- universal_router_keccak: 0xff0f54623048c027945896b2d5f07c2ed4e9ab5055f257991f5f88a71ad82822
- permit2: 0x31c2f6fcff4f8759b3bd5bf0e1084a055615c768
- native_wrapped: 0x4200000000000000000000000000000000000006
- Версия роутера pancakeswap_infinity, код 24350 байт
- Блок 74562373, хеш `0x5eaacc3854c117be9374af929b190271f2dc24b25e0cf77d4939e0eb2f53975a`, время 1798102850 (finalized при записи)
- Узел: https://base-rpc.publicnode.com (reth/v2.8.1-2b20e42/x86_64-unknown-linux-gnu/base/v1.7.0) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк симуляции `0xd299b481f39c1a114e29789a19b9308f818ec5cb` (адрес из хеша, ключа нет), вход клетки 100000000000000000 wei обёртки
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 225, "eth_getCode": 3, "eth_simulateV1": 18}
- Источник: `scripts/record_native_ur_cells.py`

Каждая строка summary.json — одна eth_simulateV1 на этом блоке (validation false, подмена: балансы и разрешения кошелька — overrides.json): балансы до, квотеры, контроли above_step (минимум шага = квотер + 1) и above_check (BALANCE_CHECK_ERC20 на единицу выше), обмен с минимумом = квотер, балансы после. Клетки — tools/native_record/cells.py; данные обмена — calls.json (input), сверка с кодированием бота — tests/v4native_584_ur_record.rs. Пулы выбраны до симуляций, пропуски с причинами — pools.json. Правило приёмки — src/venues/bsc_dex/pools/v4_native_ur.rs judge. Все запросы и ответы — raw_rpc.json.gz, SHA-256 файлов — SHA256SUMS. Транзакций нет.
