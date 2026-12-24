# Запись решения 620 (К14): причина отказа пары V2 лежит в error.data

Коллектор — scripts/record_v2_pair_reason.py (только чтение; четыре сети, по два публичных узла на одном блоке, хеш сверен).
Вызовы — ровно quote/v2_pair_calls.rs build: PancakeSwap V2 WBNB-USDT (BSC), Uniswap V2 WETH-USDC (Base, Ethereum, Arbitrum); вход —
token0, 1 % его резерва; комиссия шага — настоящая и на 1 пипс ниже. Код исполнителя — contracts/out (подмена). События опущены.

- С настоящей комиссией обмен проходит; на 1 пипс ниже пара откатывает «…: K».
- На всех узлах `returnData` пуст, `Error(string)` — в `error.data`.

sha256: bsc 59a0998d394123ae6131d614aae4e1a15ccc31d167f45919cc4b1e4f57c55821,
base 041ed4bb1a5214c1624e48e2c0589ddfeae0bcdc70d09850d32cbf8b67a94bd2,
ethereum f218a09144f30707dfa62efe3b1b1dda052ed47b0e8b4cbd9684590652150a72,
arbitrum 60edf5acfc28f4fb27b7fd7cc710f166a97f125be44a1ab14f3c941ac1ed59b8.
