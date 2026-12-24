# Менеджеры позиций (решение 616, п. 6) — ответы узлов, 24.12.2026

Публичные узлы publicnode (BSC, Base, Arbitrum), только eth_call через Multicall3 aggregate3; ключей и транзакций нет. null — вызов откатился.

- `<сеть>_<DEX>.json` — 60 случайных номеров менеджера (ids): positions (V3, Algebra) или getPositionLiquidity / positionInfo (V4, Infinity CL); вопросы и ответы
  «адрес / ключ пула» без повторов. Ответы одного файла сняты подряд на голове (block — голова начала), не на одном блоке.
- `arbitrum_camelot_v4_full.json.gz` — все 2820 номеров менеджера Camelot V4 на одном блоке: ключ «контракт:данные вызова», значение — ответ.
- `arbitrum_camelot_v4_balances.json.gz` — decimals, symbol токенов и balanceOf(пул) этих 40 пулов на блоке 536252333 (arb1.arbitrum.io), тот же вид ключа.

Менеджеры и источники адресов — docs/FIRST_RUN.md, config/first_run_dex.json.
