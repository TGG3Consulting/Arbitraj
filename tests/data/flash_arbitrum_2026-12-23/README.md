# Займ FlashCycle на Arbitrum One — публичный узел https://arb1.arbitrum.io/rpc, 23.12.2026

tools/flash_record/flash_sim.py --net arbitrum --version v6, кошелёк — пустой адрес (подмена состояния), только симуляция.
WETH: блок 536009465, сумма 1 WETH; USDC: блок 536009528, сумма 1000 USDC. В сборку (deploy_gate.rs RECORDS) не вшита.

Снято сборщиком до решения 579, этап 4: в summary.json нет executor_runtime_sha256 (код исполнителя версии), поэтому имя папки — не
flash_v1_*_live_* и проверки exec/flash/records_tests.rs её не берут. Займ в сети 42161 закрыт; открыть — новая запись
tools/flash_record/flash_sim.py нынешнего вида и её приёмка.

## SHA-256

01e10abee9b709ae3bf86bf673da40f8283508f3083d82e329e635cc62c3aba0  weth/lenders.json
dddbb041581addda28bd0b46af03f5b554d5d252912745f0dfa2a3d46526eef2  weth/raw_rpc.json.gz
3a1fb2ae02ec48ff9f68b3b3cf3c3a6b6726297c26bc3c40c650b34196bc8e88  weth/summary.json
1572ed345f038d902996df47eaa0586c40d8a7bcc1e4d05b030ddeaae2736419  usdc/lenders.json
ff8d50a89aa03426d0a55668c433276e2fce33abb0002b5f8564ea159c0b4efc  usdc/raw_rpc.json.gz
e8c89038877dc09edcd16dc7315cdc1b0cf91aaed7811be8a83781e37041816a  usdc/summary.json
