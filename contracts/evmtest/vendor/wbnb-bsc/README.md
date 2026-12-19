# WBNB BSC — код в сети (решение 584, дополнение И, запись ЗИ5 по WBNB)

- `WBNB.runtime.hex` — код в сети WBNB `0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c` (hex без 0x, 3 124 байта):
  `eth_getCode(…, "latest")` публичного узла https://bsc-rpc.publicnode.com, 19.12.2026, блок 0x85c8197 (140 280 215).
- keccak256 кода = `0xb7d84205eaaf83ce7b3940c6beaad6d22790255e34a9a2b486aa8cdfff118fe6`. Сверка с codeHash своего узла BSC
  (`eth_getProof`, ЗИ5 части 1в) — ждёт ответа сервера; код WBNB неизменяем.
- Зачем: evmtest `v4native_inf.mjs` — `withdraw` WBNB шлёт BNB `msg.sender.transfer` (стипендия 2300 газа) во фронт
  исполнителя v7 → fallback → `receive` движка (design-infinity.md И3). Код кладётся на адрес обёртки как есть.
