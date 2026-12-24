# Исполнитель v7 · ethereum · 2026-12-24 — пулы с крючком, доказательство (правило класс «с крючком» не принимает) (решения 584, 617)

- chainId: 1
- sha256 симулированного bin-runtime: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime фронта: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime движка: 7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5
- SHA-256 runtime модуля: 64147c4e4785f1bc5727ddac404db30b32c0fd8880580152b6a6425adc182b68
- Блок 26699142, хеш `0xe63367e1ba3c44fa8fd7eace34a0d4e348bc871d8ba750b7921ed95a222bf1ff`, время 1798102103 (finalized при записи)
- Узел: https://ethereum-rpc.publicnode.com (reth/v2.12.1-749867f/x86_64-unknown-linux-gnu) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк `0x49243b4ec8f0bdb758c44fd7c77311df55f061f2`, фронт `0x3288b055a49b6feebf02ad5b43a7b4756e017f88`, остальные части `0xa0ab23117d56b675fac8ee74e4612b4c411546bd`, `0xfb305c8057ce1a409e2f02f5b0668c43ec486d36` (адреса из хеша)
- Обёртка 0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2; запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_getCode": 4, "eth_getBalance": 4, "eth_call": 190, "eth_simulateV1": 21}
- Источник: `scripts/record_v7_chain_live.py`

Подмена в eth_simulateV1: коды contracts/out/v7, слоты конструктора фронта, балансы и разрешения кошелька. summary.json — строки (а) / (б) правила live_rule.rs, "native": true — пул с нативной currency0. min_out.json — минимум = квотер проходит, + 1 — откат, остатки частей исполнителя. hooks_reject.json — откаты пулов с крючком. pools.json — выбранные и пропущенные пулы с причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — SHA256SUMS. Транзакций нет.
