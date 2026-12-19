# Запись решения 581, этап 2 — Fluid DEX Lite, внешняя цена центра (Ethereum)

`fluid_deployer_26665357.json.gz` (sha256 — `sha256.txt`): блок 26 665 357, публичный узел
https://ethereum-rpc.publicnode.com, только чтение. Скрипт — `rec_fluid_deployer.py` (rpc.py — из ../qpause_581_llamma).
Записано 19.12.2026.

- `code` — eth_getCode ядра DexLite 0xbbcb…6e00 на блоке;
- `nonces` — адреса AddressCalcs(DEPLOYER_CONTRACT, nonce) для nonce 1, 2, 127, 128, 255, 256, 300 и размер их кода.

На блоке у обеих пар DexLite Ethereum (USDC/USDT, 0x4c9e…68b3/USDT) nonce цены центра = 0 — внешней цены нет; запись
проверяет чтение DEPLOYER_CONTRACT и адрес контракта цены. Тест — tests/qpause_581_fluid_center.rs.
