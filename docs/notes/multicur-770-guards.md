# Файлы под сторожами 521 и 579, изменённые решением 770

Сторож 521 — `tests/data/sell_band_521/trade_path_sha256.txt` (хеш файла), 579 — `tests/data/nocex_579/live_bsc_fn_sha256.txt` (хеш функции).
Формат: пакет, файл, хеш «было → стало», причина. Разрешение владельца — «да» 29.12.2026 (С10); файлы пакета названы в разделе 12.3 проекта.

## П0.1 — типы и поля записей, разница с прежним — ноль
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/costs.rs | `ceffb6eac656d4ffe811e641bb59404922962f7b25f12dd85e60158763720be4` | `0c1cae7e7e343e50d4451244d93421ab4e73f0a837a8dae195f8dd2ff3470e73` | поле плана денег Calc.cash = None в сборке расчёта; формулы прежние |
| src/core/costs_types.rs | `d60ca7e7a7308ba6eb681194d210d2c2f55a7a19e163f3fdb5ca29ca8f2c7910` | `e8dbd8c12a55b0ea898ae14fd1f4f34e118104050f9c44ff8fb1f98797b10b28` | тип CashPlan, поле Calc.cash и own_buy_worst / own_spend_max / own_spend_fee; прежние поля и формулы не тронуты |
| src/core/precheck_sell.rs | `28b176c18d99586cafed9c24644332f260685cd3e8cba6bb95fdc0bb113e4859` | `26456be1d03eccbbdf5308059f8f9f2044e92f3a94ebd753bcda668d55687cc4` | литерал TradeRequest: валюта пары, свой ID, цена — тип OwnPx; число то же |
| src/core/relay_reserve.rs | `303d8923e17370235d821b31790e6ac63c61711643516d0bcc3b33235b37d0a2` | `ab12ea8b7f9ff45cff69f59efdf1cd9a77b22a48de4bbd313048c056a8412130` | литерал Direction: валюты сторон — основная |
| src/core/sell.rs | `b5bed34b8c586cbd75c49cfc3cc5307d869d765d929804b3c034ab9fbc00abc4` | `70ed55604c237675001b8f58966e988ddbb8d210614bc1facd673657ed88c13f` | Lot.price — тип OwnPx (создание и чтение); число то же |
| src/core/sell_range_run.rs | `e9310fee1f858c7be7905bc853544dd0e5c8df0a777832b5df93465a250d6eac` | `5b0832e51e1f05a251c82708262eb02f7a76a333d8e83721e3ad9b966e92fe91` | Lot.price — тип OwnPx (два чтения); число то же |
| src/core/trade_ops.rs | `4f833fc2dd82a62907f9c890ead1d52b9621dabfd6691e72ef758c52c41d823d` | `902f3aa75d78bed302dc0cd6f9389c6f15e8ac3e27d67b810882dca26555168c` | литерал TradeRequest: валюта пары, свой ID, цена — тип OwnPx; число то же |
| src/core/sell_rest.rs | `8c1b5fb77f374924a3ab28bf4ea6565fd92a758172c6b86c97b265e088005fef` | `866b5f3dc8263edf66bd154590958ead87d1788d6784cdac63800dd4e4aa4151` | литерал Direction: валюты сторон — основная |
| src/core/sell_split.rs | `e19fbe1ebeb72f75b7291d9b3513de9e575ccce22a8c5c0b7e92d31af64b95f3` | `edba7a712b95bbaf043fdde02eb7fb398d20ddfbfcd47452575dd92d47b8c703` | Lot.price — тип OwnPx; число то же |

Файлы под сторожем 579 в П0.1 не менялись.

## Слияние claude/release-1229 (решение 751) в claude/multicur-770
Файлы изменили обе ветки: 751 (разрешение владельца 28.12) и П0.1. «Было» — хеш ветки 1229, «стало» — тот же файл с правкой П0.1 из таблицы выше.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/sell.rs | `74699f50c87313329c81ebf1dae2e4c95a5e20083c0a36361512933c3ae4e1db` | `79d6ba98043a9f9080324350eeb92009c9f5614f8824dc7f967dc716366c8551` | Lot.price — тип OwnPx |
| src/core/trade_ops.rs | `e73acbd66a81ba310a20fe0e4ae7991a7d377dc8923d05e63c5948c79b65a006` | `daac97ace8f5c49d7c288993cd3b20d9baf989281edeae77e219467c3c49fdb1` | литерал TradeRequest: валюта пары, свой ID, цена — тип OwnPx |

relay_here.rs, relay_part.rs, relay_part_target.rs и pools/market.rs — как в 1229.
