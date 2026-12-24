# RouterLedger (SashimiSwap Ethereum): адаптер и касса держателя (580-R2, R3; П14)

- Узел https://eth.drpc.org (публичный); блок 26494988, хеш 0x2372196a2961b307333be48d3dad74a2e723fd459c2cb01e225a0a97f50e7a7a, время 1795643351 (2026-11-25 21:49:11 UTC). Это блок adapter.json (stateRoot = запись sashimi_ethereum_registry).
- cash.json: блоки 26659408 (0x886632254a3980e02db0dd3388767d6a88e03be1eceae6c5ea7bcfa0c144b946) и 26659409 (0xf6f72932f203c085a6d4db04547b9f537c5a43ab9031405dc7c5da237257b1c3).
- Скрипт: tools/public_record/router_ledger.py. Подмен состояния нет.
- Тесты: tests/router_ledger_adapter.rs.
- Записано: 2026-12-24 09:10:32 UTC. Только чтение, без ключей и транзакций.

| Файл | SHA-256 |
| --- | --- |
| adapter.json.gz | d2da2ad4352e734e6653a32f9df28c4624d5b0024cf46fbfd10748b879dc5928 |
| cash.json.gz | 07c17a1a43725a85ff3be6326c712f686c3bff6ce9edde90294973cb467fc016 |
