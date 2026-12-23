# Приёмка исполнителя v7 · arbitrum · 2026-12-23 (решение 584)

- chainId: 42161
- sha256 симулированного bin-runtime: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime фронта: 59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c
- SHA-256 runtime движка: 7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5
- SHA-256 runtime модуля: 64147c4e4785f1bc5727ddac404db30b32c0fd8880580152b6a6425adc182b68
- Блок 536071923, хеш `0xadb586db9238c872ef4770017437d69e665d61da2e53f170738b633ba4fd0606`, время 1798055622 (finalized при записи)
- Узел: https://arb-one.api.pocket.network (nitro/v3.14.0-rc.1+5a27b86-20261212T005543Z/linux-arm64/go1.27.3) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк `0x1a242232329d2b809eb03a84eecafd19c1887901`, фронт `0x923257f5a31ec65ac8431e649d0ef243d1ed7362`, движок `0xf6305ccba8d6ce2e9892a45cf72f4bf99655212e`, модуль `0x6e7f4a7420591a9eb110a3243b59ffc62b7890bd` (адреса из хеша)
- Обёртка 0x82af49447d8a07e3bd95bd0d56f35241523fbab1; запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_getCode": 7, "eth_getBalance": 5, "eth_call": 2376, "eth_simulateV1": 205}
- Источник: `scripts/record_v7_chain_live.py`

Подмена в eth_simulateV1: код фронта, движка, модуля (contracts/out/v7), слоты конструктора фронта, балансы и разрешения кошелька. summary.json — строки (а) / (б) правила live_rule.rs, "native": true — пул с нативной currency0 (классы 19N / 20N / 21N). min_out.json — минимум = квотер проходит, + 1 — откат, остатки фронта, движка и модуля. pools.json — выбранные и пропущенные пулы с причинами. Все запросы и ответы — raw_rpc.json.gz, SHA-256 — SHA256SUMS. Транзакций нет.
