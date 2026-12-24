# Исполнитель v7 · arbitrum · 2026-12-01 — приёмка (решения 584, 617)

- chainId: 42161
- sha256 симулированного bin-runtime: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime фронта: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime движка: 7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5
- SHA-256 runtime модуля: 64147c4e4785f1bc5727ddac404db30b32c0fd8880580152b6a6425adc182b68
- Блок 529228500, хеш `0x99443f8cc67ebd970c4c6d20769f0b1de0ea1130856ffb0c74856936d70a9b92`, время 1796149345 (исторический, --block)
- Узел: https://rpc.sentio.xyz/arbitrum-one (sentio-super-node/v2.605.1-0f1565e650948b013fbe4892afcccd7187de0ad9/linux-amd64/go1.26.3) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк `0x1a242232329d2b809eb03a84eecafd19c1887901`, фронт `0x923257f5a31ec65ac8431e649d0ef243d1ed7362`, остальные части `0xf6305ccba8d6ce2e9892a45cf72f4bf99655212e`, `0x6e7f4a7420591a9eb110a3243b59ffc62b7890bd` (адреса из хеша)
- Обёртка 0x82af49447d8a07e3bd95bd0d56f35241523fbab1; запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_getCode": 4, "eth_getBalance": 4, "eth_call": 1422, "eth_simulateV1": 76}
- Источник: `scripts/record_v7_chain_live.py`

Подмена в eth_simulateV1: коды contracts/out/v7, слоты конструктора фронта, балансы и разрешения кошелька. summary.json — строки (а) / (б) правила live_rule.rs, "native": true — пул с нативной currency0. min_out.json — минимум = квотер проходит, + 1 — откат, остатки частей исполнителя. hooks_reject.json — откаты пулов с крючком. pools.json — выбранные и пропущенные пулы с причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — SHA256SUMS. Транзакций нет.
