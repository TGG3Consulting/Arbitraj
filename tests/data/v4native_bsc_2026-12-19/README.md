# Записи BSC для решения 584, дополнение И (Infinity с нативным BNB) — 19.12.2026

Сервер (только чтение, свой узел BSC, не архивный): общий промпт судьи, часть 1в, пп. 32–36; скрипт — inf.py, ответ — answer.txt.
SHA-256 файлов совпали с ответом сервера (SHA256SUMS).
- Блоки: B = 140 279 587 (коды, хеш 0xf9c8403a98455ac2c50b0f34663e179b3fec8804fa212a654f227ebc4a46be68), логи — до 140 279 596
  (диапазон 139 684 597 – 140 279 596; глубже узел отвечает «header not found»).
- scale.json, initialize_pools.json — Initialize PoolManager Uniswap V4 BSC, CLPoolManager и BinPoolManager Infinity: нативных
  без крючка — V4 96, Infinity CL 363, Bin 0; в справочнике бота пар с 0x0 нет.
- ur.json — dex.universal_router / версия / dex.permit2 / dex.native_wrapped / менеджеры DEX bsc_dex: длина, keccak кода =
  codeHash eth_getProof на B.
- code35.json — коды WBNB, Vault, CLPoolManager, BinPoolManager, PoolManager V4 BSC (длина, keccak = codeHash; сами коды — на
  сервере). WBNB — тот же код, что contracts/evmtest/vendor/wbnb-bsc (keccak 0xb7d84205…8fe6).
- real_tx.json — настоящих транзакций UR по нативным пулам за доступный диапазон нет (образца calldata с цепи нет: клетки A
  сверяются записью eth_simulateV1 — ЗИ3, часть 2).
- wallets.json — кошельки bsc_dex: исполнитель v5 (w11 — без исполнителя), заёмщиков нет.
