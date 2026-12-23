# Запись решения 581, этап 2 — LLAMMA (Ethereum)

`llamma_26665324.json.gz` (sha256 — `sha256.txt`): блок 26 665 324 (`hash`, `timestamp` в файле), публичный узел
https://ethereum-rpc.publicnode.com, только чтение (eth_getCode, eth_getStorageAt, eth_call по селектору
{blockHash, requireCanonical}). Скрипт записи — `rec_llamma.py` (+ `rpc.py`), запуск из этой папки любым python 3 с
pycryptodome. Записано 19.12.2026.

- `amms` — четыре AMM сборок v1 (vyper 0.3.10): код, слоты fee … prev_p_o_time (раскладка v1), адрес и price()
  оракула, геттеры price_oracle / dynamic_fee / get_base_price / get_rate_mul, coins и decimals, полосы bands_x / bands_y
  окна active_band ± 50 (∩ [min_band, max_band]) и p_oracle_up(active_band), get_dxdy(i, 1 − i, q) обеих сторон
  на 14 суммах 10^(decimals − 7) … 10^(decimals + 6).
- `other` — код AMM других классов (mint 0.3.7 0x136e…a696, V2 0.4.3 0xbf6f…7442) для проверки «формулы нет».

Тест — tests/qpause_581_llamma.rs.
