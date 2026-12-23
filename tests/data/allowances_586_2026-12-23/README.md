# Разрешения: Permit2 lockdown и выпуск монеты (решение 586, запись 23.12.2026)

Сырые ответы публичных узлов publicnode (адрес — поле `node`), только чтение: ничего не подписано и не отправлено.
Владельцы — чужие публичные адреса из событий Permit / Approval тех же контрактов.

- `permit2_uniswap.json`, `permit2_pancakeswap.json` — BSC, оба Permit2. eth_simulateV1 от имени владельца, три вызова
  подряд: allowance(владелец, монета, получатель) → lockdown → тот же allowance. `token_spender` — поля в порядке
  (монета, получатель): остаток 2^160 − 1 → 0. `swapped` — поля переставлены: остаток не меняется.
- `supply.json` — allowance, totalSupply, decimals на одном блоке: USDT BSC → роутер PancakeSwap V2, максимум минус
  потраченное; USDT BSC → он же, малая сумма; UNI Ethereum → Permit2, ровно 2^96 − 1.

Тесты: src/venues/bsc_dex/allow/tests.rs.
