# Исполнитель v7 · ethereum · 2026-11-05 — приёмка (решения 584, 617)

- chainId: 1
- sha256 симулированного bin-runtime: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime фронта: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime движка: 7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5
- SHA-256 runtime модуля: 64147c4e4785f1bc5727ddac404db30b32c0fd8880580152b6a6425adc182b68
- Блок 26351400, хеш `0xdaa72ffe9b0fb72a627d19ec8529ffcc3c19ede9f9a9412569e7d245963c67b9`, время 1793915039 (исторический, --block)
- Узел: https://rpc.sentio.xyz/mainnet (sentio-super-node/v2.605.1-0f1565e650948b013fbe4892afcccd7187de0ad9/linux-amd64/go1.26.3) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк `0x49243b4ec8f0bdb758c44fd7c77311df55f061f2`, фронт `0x3288b055a49b6feebf02ad5b43a7b4756e017f88`, остальные части `0xa0ab23117d56b675fac8ee74e4612b4c411546bd`, `0xfb305c8057ce1a409e2f02f5b0668c43ec486d36` (адреса из хеша)
- Обёртка 0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2; запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_getCode": 4, "eth_getBalance": 4, "eth_call": 1025, "eth_simulateV1": 46}
- Источник: `scripts/record_v7_chain_live.py`

Подмена в eth_simulateV1: коды contracts/out/v7, слоты конструктора фронта, балансы и разрешения кошелька. summary.json — строки (а) / (б) правила live_rule.rs, "native": true — пул с нативной currency0. min_out.json — минимум = квотер проходит, + 1 — откат, остатки частей исполнителя. hooks_reject.json — откаты пулов с крючком. pools.json — выбранные и пропущенные пулы с причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — SHA256SUMS. Транзакций нет.
