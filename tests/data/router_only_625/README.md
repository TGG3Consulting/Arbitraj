# Запись решения 625 (К31): пара, принимающая обмен только от своего роутера

Коллектор — scripts/record_router_only.py (только чтение, без ключей и транзакций): BSC, блок 141194335, хеш
0x94bf2cc1e26888523c40ee84f0de0948a5a13dbdd68d6ab3bc293c248a5ef4fe, два публичных узла на одном блоке (хеш сверен):
bsc-rpc.publicnode.com (reth-bsc) и bsc-dataseed.bnbchain.org (Geth).

- `record.json` — `cases`: три пары BabyDogeSwap (роутер 0xc9a0…3c47) и PancakeSwap V2 WBNB-USDT для сравнения, обе стороны, вход 1 %
  резерва. `direct` — семь вызовов прямого обмена шагом V2 исполнителя (код исполнителя подменён, contracts/out); `router_swap` —
  восемь вызовов обмена через роутер DEX с пустого кошелька (вход даёт сама пара). `fee_pips` — комиссия роутера
  (1 000 000 − transactionFee), у PancakeSwap — 2500. События опущены.
- `router_code.json.gz` — код обоих роутеров на том же блоке (у узлов одинаков).

Итог: BabyDogeSwap откатывает прямой обмен «Not Allowed» во всех случаях, через свой роутер он проходит, и пара отдаёт ровно формулу V2 с
комиссией роутера. PancakeSwap V2 принимает оба.

sha256: record.json 4a9fe79c5482bcced4b5adba24c1d6f04f72bfe6ab4c952cc6df082ba511723a,
router_code.json.gz e012dd383ddd47daeb12416231aed814ee104f8c89daf6b1f690fa0f3e96b902.
