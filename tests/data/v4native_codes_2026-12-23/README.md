# Коды в сети для решения 584 (критик реализации, В2) — 23.12.2026

Только чтение, публичные узлы (bsc-rpc.publicnode.com, ethereum-rpc.publicnode.com): eth_blockNumber → eth_getCode на этом блоке
(голова), keccak256 кода. Скрипт — fetch_codes.py (`python3 -I fetch_codes.py <сеть> <url> <папка> имя=адрес …`).
SHA-256 файлов — SHA256SUMS.

## BSC — блок 141 025 035 (хеш 0x6b84867e…dad35), bsc/
| Код | Адрес | Байт | keccak256 = запись |
|---|---|---|---|
| PoolManager Uniswap V4 | 0x28e2ea09…e9df | 24 009 | 0x48752321…a005 = v4native_bsc_2026-12-19/code35.json |
| Vault Infinity | 0x238a3588…e6c4 | 8 347 | 0x678bab6a…1908 = code35.json |
| CLPoolManager | 0xa0FfB9c1…058b | 20 885 | 0x3caf7283…2a0f = code35.json |
| BinPoolManager | 0xC697d289…A4a9 | 23 821 | 0x9e95edb5…835f = code35.json |
| Universal Router Uniswap 2.0 | 0x1906c1d6…ae07 | 19 499 | 0x4899c516…e63b = ur.json (и exec/ur_tip.rs ROUTERS) |
| Universal Router PancakeSwap Infinity | 0xd9C500Df…9AEB | 24 350 | 0x475a0fac…898b = ur.json (и ROUTERS) |

Состояние на том же блоке (eth_call, bsc/codes.json «состояние_на_блоке»): BinPoolManager.maxBinStep() = 100,
Vault.isAppRegistered(CLPoolManager) = true, vault() обоих менеджеров = Vault выше (immutable в коде). Публичный узел BSC
eth_getProof не отдаёт (codeHash_getProof = null) — сверка по записи своего узла (code35.json, ur.json).

## Ethereum — блок 26 693 102 (хеш 0xdd5cb23c…4ccd), ethereum/
| Код | Адрес | Байт | keccak256 = codeHash eth_getProof |
|---|---|---|---|
| PoolManager Uniswap V4 | 0x000000000004444c5dc75cB358380D2e3dE08A90 | 24 009 | 0x785f1014…1293 (= ответ сервера 584) |
| Universal Router 2.1.2 | 0x23617e59…De85 | 24 380 | 0x55e6b334…d2ac (= first_run_dex_2026-11-26/ethereum.json) |

## Кто читает
- tests/v4native_584_codes.rs — keccak файлов = записи (code35.json, ur.json, codes.json).
- contracts/evmtest/v4native.mjs (v4native_env.mjs, v4native_inf.mjs) — исполнитель v7 на кодах менеджеров из сети по их
  настоящим адресам (immutable — адрес самого кода и Vault); vendor-сборка менеджеров — вторая проверка. Хранилище кода из сети
  пусто: владелец = 0, поэтому состояние блока (регистрация менеджеров в Vault, maxBinStep = 100) ставится вызовом владельца
  от адреса 0 — только в EVM-тесте.
