# Модуль Nabla до развёртывания — Arbitrum One, блок 536017609 (решение 585 ч. 4)

tools/arbitrum_record/modules_sim.py, 23.12.2026, только чтение (eth_simulateV1, транзакций в сеть нет). Модули созданы в
симуляции из contracts/out/newfam/*.json. Тест — tests/arbitrum_modules_sim.rs.

Узел — https://arb1.arbitrum.io/rpc, команда — `--only nabla`. Все 12 упорядоченных пар четырёх активов роутера:
успешных обменов нет.
- 10 пар с WETH или USDC — откат `ASSET_NOT_REGISTERED`: Portal.getRouterAssets эти активы отдаёт, а пулов у роутера нет
  (Router.poolByAsset = 0). Зарегистрированы только ARB (0xe702…6efeb) и cbBTC (0x4d04…d3c4).
- ARB ↔ cbBTC — откат `SP:quoteSwapInto:EXCEEDS_MAX_COVERAGE_RATIO`.
- `quote` модуля и квотер Portal (подпись развёрнутого кода, 0x20995e88, с ценами) откатываются с той же причиной, что и обмен.
- Цены адаптера роутера читаются (getAssetPrice всех четырёх активов) — дело не в свежести.
Вход кошелька цел, на модуле ничего. Успешный обмен модуля — запись сети Base (папка `…_base`).

Прежняя запись 19.12.2026 удалена: в ней вход для quote лежал на кошельке, а не на модуле — quote был 0 при любой цене, и
вывод «quote = 0, потому что цена устарела» был неверен (критика, Б1).
