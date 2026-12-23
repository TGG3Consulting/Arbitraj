# arbitrum_tristero_2026-12-23 — роутер Tristero V3 и пять чужих исполнений (решение 585 ч. 4)

Снято tools/arbitrum_record/tristero_fills.py, только чтение: ничего не подписывалось и не публиковалось.

| Файл | Что |
|---|---|
| router.json | код роутера 0x3341f2d4…b3a1 в Arbitrum (arb1), keccak, исходник Sourcify (Base, exact_match), immutable |
| fills.json | input и квитанция пяти send(), слово nonceBitmap Permit2 за 4 блока до и после |
| blocks.json | хеш и stateRoot 45 блоков этих чтений |
| raw_rpc.json, meta.json | журнал запросов, сводка |

Источники: код и транзакции — arb1.arbitrum.io. Старое состояние (nonceBitmap) и квитанции — публичный архивный узел
arbitrum-one-public.nodies.app: arb1 старого состояния не хранит и одну из квитанций не отдал. Хеши и stateRoot всех 45 блоков у
обоих узлов совпали (blocks.json), blockHash каждой квитанции равен хешу блока на arb1.

| Исполнение | Время UTC | Тип | Выплата в той же транзакции |
|---|---|---|---|
| 0xf078fe89… | 24.11.2026 17:50 | TAKER, 5 USDT | 4,984693 USDC |
| 0x3be8f938… | 24.11.2026 18:26 | TAKER, 5,1 USDT | 5,084875 USDC |
| 0xb20fb78d… | 03.11.2026 15:32 | TAKER, 1 USDC | нативный ETH — перевода ERC20 нет |
| 0x250fb779… | 03.11.2026 15:32 | CROSS, 1 USDC | нет: монеты ушли в мост |
| 0x7d0f5c28… | 15.11.2026 18:25 | TAKER, 0,507 LINK | 4,651743 USDC |

Читают тесты src/venues/bsc_dex/tristero/{fills, settle, accepted, prior, broken}_tests.rs.
