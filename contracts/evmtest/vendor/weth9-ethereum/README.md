# WETH9 Ethereum — код в сети (решение 584, запись З6 по WETH9)

- `WETH9.runtime.hex` — код в сети WETH9 Ethereum `0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2` (hex без 0x, 3 124 байта):
  `eth_getCode(…, "latest")` публичного узла https://ethereum-rpc.publicnode.com, 19.12.2026, блок 0x196e0fc (26 669 308).
- keccak256 кода = `0xd0a06b12ac47863b5c7be4185c2deaad1c61557033f56c7d4ea74429cbb25e23` — совпадает с codeHash
  `eth_getProof` своего узла Ethereum на блоке 26 665 180 (release-big/server-answer-1b.txt, п. 31: weth9.hex, 3 124 байта).
  Код WETH9 неизменяем — одна и та же запись на любом блоке.
- Зачем: evmtest `v4native.mjs` — `withdraw` настоящего WETH9 шлёт ETH `msg.sender.transfer` (стипендия 2300 газа) во фронт
  исполнителя v7 → fallback → `receive` движка (design.md 584, B1, Н4). Код кладётся на адрес обёртки в цепи теста как есть
  (хранилище пустое: имя / символ не нужны), тест сверяет keccak256 с codeHash выше.
