# Запись решения 581 — Bancor 2.1 и паузы по квотеру (бот Ethereum 8792, 19.12.2026)

Снял серверный ИИ по qpause/server-prompt.md (рев. 2), только чтение: eth_blockNumber и eth_call к своему узлу, не чаще
5 запросов в секунду, бот не останавливался. sha256 — sha256.txt (совпадают с ответом сервера, judge.md 19.12).

- `bancor_26664694.json.gz` — голова H = 26 664 694, сеть (dex.quoter bancor-v21-ethereum) 0x2f9ec37d…23ccb0; 31 конвертер
  (converterType 3, веса 500 000 / 500 000, conversionFee, connectorTokens, getConnectorBalance на H); rateByPath по
  одиночным путям в обе стороны на x = B·k/10⁶, k ∈ {10, 100, 1000, 10000, 100000}, и x + 7 (620 чисел); rateByPath(path,
  2²⁵⁶ − 1) у одного конвертера в обе стороны — revert. tradingEnabled — revert у всех 31 (бот его не читает).
- `pauses.json` — журнал dex.quoter_pause с 11:00 UTC 19.12: 741 запись (738 «ПАУЗА ПУЛА», 3 «Пауза снята»), поля id, at,
  level, venue, text. Сумм прибыли нет.

Тесты: tests/qpause_581_bancor.rs (T1, T3, T4, T5, T6).
