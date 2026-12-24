# Исполнитель v6 · arbitrum · 2026-12-01 — приёмка (решения 584, 617)

- chainId: 42161
- sha256 симулированного bin-runtime: f582c9cd8ba61f04d70daa01ea27c6110b84f990cb55e1f2dc4fe026f05f4d6b
- Модуль ArbExecutorV6Engine.bin-runtime: 0x10aa7e2c0f335a813eb168543d4d644a79a934ad, SHA-256 runtime: 7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5. Слот 2 исполнителя = адрес модуля.
- Блок 529228500, хеш `0x99443f8cc67ebd970c4c6d20769f0b1de0ea1130856ffb0c74856936d70a9b92`, время 1796149345 (исторический, --block)
- Узел: https://rpc.sentio.xyz/arbitrum-one (sentio-super-node/v2.605.1-0f1565e650948b013fbe4892afcccd7187de0ad9/linux-amd64/go1.26.3) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк `0xfe9f5d3a5ed35ac24ec4ace8dd80ef74c6cd27f8`, фронт `0xe057175daab6eb79f4326ea392754a4dc24e6fad`, остальные части `0x10aa7e2c0f335a813eb168543d4d644a79a934ad` (адреса из хеша)
- Обёртка 0x82af49447d8a07e3bd95bd0d56f35241523fbab1; запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_getCode": 3, "eth_getBalance": 3, "eth_call": 1378, "eth_simulateV1": 61}
- Источник: `scripts/record_v7_chain_live.py`

Подмена в eth_simulateV1: коды contracts/out/v6, слоты конструктора фронта, балансы и разрешения кошелька. summary.json — строки (а) / (б) правила live_rule.rs, "native": true — пул с нативной currency0. min_out.json — минимум = квотер проходит, + 1 — откат, остатки частей исполнителя. hooks_reject.json — откаты пулов с крючком. pools.json — выбранные и пропущенные пулы с причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — SHA256SUMS. Транзакций нет.
