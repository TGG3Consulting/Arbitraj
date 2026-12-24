# Исполнитель v7 · base · 2026-12-24 — пулы с крючком, доказательство (правило класс «с крючком» не принимает) (решения 584, 617)

- chainId: 8453
- sha256 симулированного bin-runtime: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime фронта: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime движка: 7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5
- SHA-256 runtime модуля: 64147c4e4785f1bc5727ddac404db30b32c0fd8880580152b6a6425adc182b68
- Блок 74556576, хеш `0x86e437e0c0c056a70488555d765b417a076804d373a1ee8974544fa7801f3f34`, время 1798101690 (finalized при записи)
- Узел: https://base-rpc.publicnode.com (reth/v2.8.1-2b20e42/x86_64-unknown-linux-gnu/base/v1.7.0) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк `0xaf58b14cbbdda26112be5b5ab0f4c17e2e7a67a1`, фронт `0x282a2a6d86239c69a94990f0889a14fc45fcc5cd`, остальные части `0x7ac9e8bd81ea4eb33d4c3a2590584c2afef98702`, `0xec9e55da4529aefedeff402210b242e17b14ac52` (адреса из хеша)
- Обёртка 0x4200000000000000000000000000000000000006; запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_getCode": 4, "eth_getBalance": 4, "eth_call": 648, "eth_simulateV1": 59}
- Источник: `scripts/record_v7_chain_live.py`

Подмена в eth_simulateV1: коды contracts/out/v7, слоты конструктора фронта, балансы и разрешения кошелька. summary.json — строки (а) / (б) правила live_rule.rs, "native": true — пул с нативной currency0. min_out.json — минимум = квотер проходит, + 1 — откат, остатки частей исполнителя. hooks_reject.json — откаты пулов с крючком. pools.json — выбранные и пропущенные пулы с причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — SHA256SUMS. Транзакций нет.
