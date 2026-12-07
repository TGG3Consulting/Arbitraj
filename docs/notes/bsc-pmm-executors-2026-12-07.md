# ElfomoFi и LunarBase в BSC — PmmExecutor (решение 504, 07.12.2026)

## Цепочка и места привязки к Base
| Звено | Файл | Привязка к Base | Стало |
|---|---|---|---|
| Профиль рынка | pools/pmm_profile.rs | нет (настройки DEX) | профили BSC — config/pmm_bsc.json |
| Сверка кода/immutable рынка | pools/pmm_attest.rs | нет (смещения из настроек) | смещения BSC 317…/510… (тест на записанном коде) |
| Котировка | pools/elfomo/market.rs, pools/lunar/market.rs | нет; LunarBase: база = dex.native_wrapped ↔ адрес 0 | WBNB ↔ 0 |
| Проверка модуля | pools/direct_module.rs, pools/pmm_binding.rs | нет (хеш + PC PUSH из настроек) | привязки PmmExecutor: PUSH32 immutable |
| Сделка | exec/bundle.rs → execute(market,a,b,amount,min,deadline) на dex.router | нет | тот же ABI |
| Исполнитель | contracts/ElfomoExecutor.sol, BasePmmExecutor.sol | chainid 8453, адреса Base в константах | contracts/PmmExecutor.sol, роли из конструктора |
| Размещение | ui/src/lib/walletDeployment.js | нет карточки BSC; текст «Base» | ui/src/lib/pmmDeploy.js, ui/src/assets/pmm-bsc.json, текст «BSC» |

## Факты BSC (узел Тиграна, chaincheck 07.12.2026; tests/data/bsc_pmm_2026-12-07/chaincheck_bsc.json)
- ElfomoFi роутер 0xf0f0…5f73: 4647 байт, keccak 0xb527…0d64; PUSH32 оракула 0xffffffbb… — 317, 406, 1324, 1534, 1989, 2281, 2862, 2947, 3372, 3579; хранилища 0xbb1b… — 510, 2479, 3093. Оракул (прокси) 0x4d9b…, реализация 0xd503…f649 (0x366d…) — те же хеши, что Base. getSupportedPairs — 14 пар, встречная USDT.
- LunarBase прокси 0x0000…1b99 (0x9510…4715), реализация 0x68f8…3cb5 (0x8207…1e06), X()=0, Y()=USDT. Селекторы swapExactIn 25d2e751, swapExactInNative 611b1c30, quoteExactIn 12be4fe0, isFresh, paused — есть в коде реализации.

## Запись исполнения (scripts/record_pmm_executor_bsc.py, блок 138023675)
CREATE модуля из карточки → runtime 0xbba9…0e6c. LunarBase: 0.1 WBNB → 44.66 USDT → WBNB; дельты = котировки модуля, у модуля 0 монет и 0 разрешений; отказы: чужой рынок / срок — InvalidOrder, чужая монета / повтор — UnsupportedToken, минимум выше — InsufficientOutput. ElfomoFi: все 56 котировок = 0 (T504-01).
