# Приёмка исполнителя v7 · bsc · 2026-12-23 (решение 584)

- chainId: 56
- sha256 симулированного bin-runtime: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime фронта: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime движка: 7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5
- SHA-256 runtime модуля: 64147c4e4785f1bc5727ddac404db30b32c0fd8880580152b6a6425adc182b68
- Блок 141034664, хеш `0x64a009eb9077a7da3a75ca61b4a223d88e9262c9b7b4b24a23cb45aa2948638a`, время 1798033363 (finalized при записи)
- Узел: https://bsc-rpc.publicnode.com (reth-bsc/v1.0.1-287abd0/linux) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк `0xe65c254dfc7ae45624a27163bc3479d574881dbd`, фронт `0x728c88cf74adbd662b95e0d5435ef15dd859d712`, движок `0x92c997895e9cb490d67880034acfe333c6f9483b`, модуль `0x30096b39377ae95dc5f9f0b22af28204c0975bd9` (адреса из хеша)
- Обёртка 0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c; запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_getCode": 4, "eth_getBalance": 4, "eth_call": 473, "eth_simulateV1": 91}
- Источник: `scripts/record_v7_chain_live.py`

Подмена в eth_simulateV1: код фронта, движка, модуля (contracts/out/v7), слоты конструктора фронта, балансы и разрешения кошелька. summary.json — строки (а) / (б) правила live_rule.rs, "native": true — пул с нативной currency0 (классы 19N / 20N / 21N). min_out.json — минимум = квотер проходит, + 1 — откат, остатки фронта, движка и модуля. pools.json — выбранные и пропущенные пулы с причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — SHA256SUMS. Транзакций нет.
