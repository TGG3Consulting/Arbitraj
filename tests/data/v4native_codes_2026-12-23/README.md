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

## Arbitrum One — блок 536 122 088 (хеш 0xa3f7a971…6f1e, arb1.arbitrum.io), arbitrum/ — решение 585 ч. 8
| Код | Адрес | Байт | keccak256 = codeHash eth_getProof |
|---|---|---|---|
| Universal Router Uniswap 2.0 | 0xa51afafe…81a3 | 19 499 | 0xc15e8e18…4720 (= README записи v4_native_ur_arbitrum_2026-12-23) |

## Base — блок 74 413 787 (хеш 0xc508759f…74b4, mainnet.base.org), base/ — решение 584
| Код | Адрес | Байт | keccak256 = codeHash eth_getProof |
|---|---|---|---|
| Universal Router Uniswap 2.1.2 | 0xd6145b2d…9c40 | 24 380 | 0x816c75fe…cc08 (= README записи v4_native_ur_base_2026-12-23) |

## Base, PancakeSwap Infinity — блок 74 591 540 (хеш 0xdd364766…7598, mainnet.base.org, 24.12.2026), base_infinity/ — решение 617
| Код | Адрес | Байт | keccak256 = codeHash eth_getProof |
|---|---|---|---|
| Universal Router PancakeSwap Infinity | 0xd9c500df…9aeb | 24 350 | 0xff0f5462…2822 (= README записи v4_native_ur_base_infinity_2026-12-24) |

## Permit2 (T-584-UR-NET) — ethereum_permit2/ (блок 26 693 514), bsc_permit2/ (блок 141 036 180)
Ethereum 0x0000…8BA3 — 9 152 байт, 0xc67d1657…1131 = codeHash; BSC 0x0000…8BA3 — 9 152 байт, 0x48774d93…310f, и PancakeSwap
0x31c2F6fc…c768 — 7 020 байт, 0xb8e27757…f9d6 (оба = ur.json своего узла).

## Кто читает
- tests/v4native_584_codes.rs — keccak файлов = записи (code35.json, ur.json, codes.json).
- contracts/evmtest/v4native_ur.mjs — клетки Universal Router на кодах роутера, Permit2 и менеджеров из сети.
- contracts/evmtest/v4native.mjs (v4native_env.mjs, v4native_inf.mjs) — исполнитель v7 на кодах менеджеров из сети по их
  настоящим адресам (immutable — адрес самого кода и Vault); vendor-сборка менеджеров — вторая проверка. Хранилище кода из сети
  пусто: владелец = 0, поэтому состояние блока (регистрация менеджеров в Vault, maxBinStep = 100) ставится вызовом владельца
  от адреса 0 — только в EVM-тесте.
