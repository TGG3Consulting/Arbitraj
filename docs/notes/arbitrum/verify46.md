# Arbitrum One: 46 строк справочника с пометкой «требует проверки узлом» (решение 585 ч. 9, 23.12.2026)

Запись: `tests/data/first_run_dex_arbitrum/verify46_2026-12-23.json` (`tools/arbitrum_record/verify46.py`, публичный узел
arb1.arbitrum.io/rpc, только чтение), блок 536024575, хеш 0x7cafe742…a22e — тот же на втором узле
(arbitrum-one-rpc.publicnode.com). Страницы протоколов — `verify46_sources.json` (адрес сверен программно с текстом
страницы). Тест — `src/api/first_run_dex_verify46_tests.rs`.

**Правило.** Пометка снята, только если адрес стоит в источнике самого протокола (сайт, документация, его репозиторий) и
код и связи сходятся; источник только роутера годится, если его factory() — наша фабрика (3xcalibur). Наличие кода и связей без источника пометку не снимает. Строки не удалялись, `dex.pool_enabled` не
менялся: снятая пометка только разрешает включение.

**Итог: снято 27, осталось 19.** Код есть у всех 46; у пар, перечисленных фабриками, расхождений нет (у OasisSwap 3 пула
GeckoTerminal — чужой фабрики); обмены за 28 дней — у 45
(нет у Swapline V1).

Столбцы: «код» — размер и keccak256 кода фабрики (у ZyberSwap Stableswap — пула); «связи» — factory() пар и ответ
фабрики на эти пары, сошлось / проверено, CREATE2 — адрес пары из хеша создания, «роутер ✓» — factory() роутера со
страницы протокола = фабрика; «живой» — обменов за 28 дней / пулов с обменами / дней от последнего обмена до блока
записи; «arb/records» — расхождение с первой версией ветки записей (сняла 26 по коду и связям; коммит aefd73892 пометки вернул).

| id | код | связи | живой | источник | пометка | arb/records |
| --- | --- | --- | --- | --- | --- | --- |
| swapr_arbitrum | 12070 Б, `0x9f1eb50b…04e9` | пар 115; factory() 115/115; реестр 115/115; CREATE2 115/115; роутер ✓ | да: 9299 / 41 / 0,0 | [репозиторий протокола](https://github.com/SwaprHQ/swapr-core/blob/9689953d0b97ac11bffc90da854f81e2aff3c20e/deploy/deployment.config.ts) | снята | я снял, он нет |
| fraxswap_arbitrum | 24500 Б, `0x7d0301aa…08ea` | пар 11; factory() 11/11; реестр 11/11; CREATE2 11/11; роутер ✓ | да: 155 / 3 / 0,0 | [документация протокола](https://github.com/FraxFinance/docs/blob/f8368e6d7b5c02d1c3af2e85ca505ba923320510/pages/protocol/subprotocols/fraxswap/addresses.mdx) | снята | я снял, он нет |
| elk_finance_arbitrum | 11061 Б, `0x633982d4…bb7f` | пар 37; factory() 37/37; реестр 37/37; CREATE2 37/37; роутер ✓ | да: 1595 / 14 / 0,0 | [документация протокола](https://docs.elk.finance/further-information/addresses/arbitrum) | снята | — |
| oasisswap | 15618 Б, `0xf78d4b73…1ec4` | пар 20; factory() 20/23; реестр 20/23; CREATE2 20/20 | да: 12 / 3 / 3,5 | нет | **осталась**: источника нет (oasisswap.gitbook.io — другой протокол, сеть Oasis); 3 пула из GeckoTerminal — чужой фабрики | — |
| apeswap-arbitrum | 14040 Б, `0xffe8ef5b…b0f2` | пар 94; factory() 94/94; реестр 94/94; CREATE2 94/94 | да: 1315 / 32 / 0,1 | [репозиторий протокола](https://github.com/ApeSwapFinance/apeswap-swap-periphery/blob/1bde4de06ff38c24599b0bd8b7d1bd72927511ae/contracts/utils/ApeOnlyPriceGetterArbitrum.sol) (INITCODEHASH оттуда же сходится) | снята | — |
| antfarm-arbitrum | 23879 Б, `0xa0060446…071e` | пар 53; factory() 53/53; реестр 53/53; CREATE2 53/53; роутер ✓ | да: 102 / 5 / 0,8 | [документация протокола](https://docs.antfarm.finance/contracts/antfarm-contracts/arbitrum) | снята | я снял, он нет |
| dackieswap-v2-arbitrum | 14070 Б, `0x12a3096f…c028` | пар 4; factory() 4/4; реестр 4/4; CREATE2 4/4; роутер ✓ | да: 1 / 1 / 18,5 | [документация протокола](https://docs.dackieswap.xyz/dackieswap/dackieswap-contracts/arbitrum-mainnet-contracts) | снята | — |
| kewlswap-arbitrum | 7114 Б, `0x6295784e…0427` | пар 25; factory() 25/25; реестр 25/25; роутер ✓ | да: 20 / 6 / 4,3 | [сайт протокола (приложение KEWL EXCHANGE)](https://www.kewlswap.com/assets/index-BvL-95J_.js) | снята | я снял, он нет |
| deltaswap | 15207 Б, `0x91adb100…2172` | пар 52; factory() 52/52; реестр 52/52; CREATE2 52/52 | да: 9323 / 30 / 0,0 | [репозиторий протокола](https://github.com/gammaswap/v1-subgraph/blob/cc40cd0a82ad38a965875619f7e666da43947646/networks/arbitrum.json) | снята | я снял, он нет |
| omni-exchange-v2-arbitrum | 14041 Б, `0xb76eca00…15f2` | пар 3; factory() 3/3; реестр 3/3; CREATE2 3/3 | да: 13 / 2 / 2,8 | нет | **осталась**: omni.exchange и docs.omni.exchange отвечают 402; в omni-exchange.gitbook.io адресов нет | — |
| solidly-v3-arbitrum | 24510 Б, `0x8461510a…848c` | пар 71; factory() 71/71; реестр 71/71 | да: 12308 / 12 / 0,0 | [документация протокола](https://docs.solidly.com/resources/contract-addresses.html) | снята | я снял, он нет |
| aegis | 19050 Б, `0x8122f84e…6c32` | пар 12; factory() 12/12; реестр 12/12; CREATE2 12/12 | да: 1518 / 8 / 0,0 | нет | **осталась**: источника протокола нет | — |
| ramses-v2 | 2449 Б, `0xbcf464ae…339c` | пар 409; factory() 400/400; реестр 400/400; роутер ✓ | да: 17942 / 69 / 0,0 | [репозиторий протокола](https://github.com/RamsesExchange/smart-order-router/blob/6c9a9273dba9e0d392fb3a0d7beb7164e3561a6e/src/util/addresses.ts) | снята | — |
| arbswap_arbitrum_one | 14538 Б, `0xd0975f48…d185` | пар 76; factory() 76/76; реестр 76/76; CREATE2 76/76; роутер ✓ | да: 9289 / 27 / 0,0 | [документация протокола](https://docs.arbswap.io/arbswap/contracts/smart-contracts) | снята | — |
| oreoswap | 11265 Б, `0x34108519…948b` | пар 261; factory() 261/261; реестр 261/261; CREATE2 261/261; роутер ✓ | да: 2674 / 39 / 0,0 | [сайт протокола (приложение OreoSwap)](https://oreoswap.finance/static/js/main.fad6a5dc.chunk.js) | снята | — |
| magicswap | 14559 Б, `0x24e88b7e…b19d` | пар 6; factory() 6/6; реестр 6/6; CREATE2 6/6; роутер ✓ | да: 1494 / 4 / 0,1 | [репозиторий протокола](https://github.com/TreasureProject/magicswap-contracts/blob/44d8ffbe46763066d02e3a5513705c645dfae36b/deployments/arbitrummainnet/UniswapV2Factory.json) | снята | — |
| sharkyswap | 14070 Б, `0x2b7995ca…5883` | пар 30; factory() 30/30; реестр 30/30; CREATE2 30/30 | да: 1147 / 9 / 0,0 | нет | **осталась**: живой страницы протокола с адресом не найдено (сайт, репозитории); архив сайта из оболочки не открылся | он снимал, я нет |
| alienfi | 10907 Б, `0x9f9996ff…8553` | пар 78; factory() 78/78; реестр 78/78; CREATE2 78/78 | да: 265 / 13 / 0,4 | нет | **осталась**: живой страницы протокола с адресом не найдено (сайт, репозитории); архив сайта из оболочки не открылся | он снимал, я нет |
| arbiswap | 10980 Б, `0xadfbc811…971a` | пар 23; factory() 23/23; реестр 23/23; CREATE2 23/23 | да: 63 / 8 / 0,1 | нет | **осталась**: живой страницы протокола с адресом не найдено (сайт, репозитории); архив сайта из оболочки не открылся | он снимал, я нет |
| mindgames-arbitrum | 10642 Б, `0x42b0198c…6b9a` | пар 16; factory() 16/16; реестр 16/16; CREATE2 16/16; роутер ✓ | да: 534 / 7 / 0,1 | [репозиторий документации протокола](https://github.com/mindgames-io/docs.mindgames.io/blob/26b22b4d7e018d90885687122cdd0e62d9957410/about/contracts.md) | снята | я снял, он нет |
| lfgswap-arbitrum | 11568 Б, `0x156e473a…3cad` | пар 45; factory() 45/45; реестр 45/45; CREATE2 45/45; роутер ✓ | да: 540 / 9 / 0,0 | [сайт протокола (приложение)](https://lfgswap.finance/_next/static/chunks/B_qZ0KeR.js) | снята | — |
| swaprum | 18911 Б, `0x3c5d2a7d…b5d5` | пар 38; factory() 38/38; реестр 38/38; CREATE2 38/38 | да: 1486 / 15 / 0,0 | нет | **осталась**: живой страницы протокола с адресом не найдено (сайт, репозитории); архив сайта из оболочки не открылся | он снимал, я нет |
| forge-sx | 10992 Б, `0x688b516b…3662` | пар 9; factory() 9/9; реестр 9/9; CREATE2 9/9 | да: 25 / 5 / 0,2 | нет | **осталась**: в репозитории протокола адрес только в закомментированной строке сценария (scripts/deployCollector.js) — не источник (суд 23.12) | — |
| shekelswap | 10805 Б, `0x31b35cc3…5b60` | пар 10; factory() 10/10; реестр 10/10; CREATE2 10/10 | да: 4 / 4 / 12,4 | нет | **осталась**: живой страницы протокола с адресом не найдено (сайт, репозитории); архив сайта из оболочки не открылся | он снимал, я нет |
| spinaqdex | 10806 Б, `0x2b040f3d…f457` | пар 3; factory() 3/3; реестр 3/3; роутер ✓ | да: 9 / 3 / 1,5 | [документация протокола](https://spinaqdex.gitbook.io/spinaqdex/introduction/spinaq-dex) | снята | я снял, он нет |
| kaleidoswap-arbitrum | 15305 Б, `0x31bf8589…9989` | пар 2; factory() 1/1; реестр 1/1 | да: 20 / 1 / 4,3 | нет | **осталась**: источника нет; allPairs() фабрики не отвечает, сверен 1 пул | — |
| moonbase-alpha | 19035 Б, `0xfddc2bba…fc48` | пар 12; factory() 12/12; реестр 12/12 | да: 1640 / 2 / 0,0 | нет | **осталась**: в gitbook протокола адресов нет; приложение не отвечает | — |
| spartadex | 21360 Б, `0x2b39f9fd…9b2a` | пар 8; factory() 8/8; реестр 8/8; CREATE2 8/8 | да: 6533 / 7 / 0,0 | нет | **осталась**: сайт протокола уводит на чужой домен | он снимал, я нет |
| swapfish | 11276 Б, `0x78599f62…54b7` | пар 112; factory() 112/112; реестр 112/112; CREATE2 112/112 | да: 2515 / 43 / 0,0 | нет | **осталась**: домен документации не работает | он снимал, я нет |
| zyberswap | 14137 Б, `0x0324db18…6892` | пар 238; factory() 238/238; реестр 238/238; CREATE2 238/238; роутер ✓ | да: 5280 / 25 / 0,0 | [сайт протокола (приложение)](https://app.zyberswap.io/_next/static/chunks/pages/_app-75e8dbb9414a6154.js) | снята | — |
| mm-finance-arbitrum | 11517 Б, `0x0b16fe72…f71c` | пар 32; factory() 32/32; реестр 32/32; CREATE2 32/32 | да: 842 / 14 / 0,0 | нет | **осталась**: mmfinance.gitbook.io — только Cronos и Polygon; mm.finance отвечает 401 | он снимал, я нет |
| degenbrains | 11616 Б, `0xd1f34b41…4885` | пар 14; factory() 14/14; реестр 14/14; CREATE2 14/14 | да: 15 / 7 / 0,5 | нет | **осталась**: живой страницы протокола с адресом не найдено (сайт, репозитории); архив сайта из оболочки не открылся | он снимал, я нет |
| dexswap | 20118 Б, `0xf5338109…7c6f` | пар 8; factory() 8/8; реестр 8/8; CREATE2 8/8 | да: 246 / 6 / 6,7 | [сайт протокола (приложение Dex Finance)](https://www.dexfinance.com/static/js/main.2dd27dd3.js) | снята | — |
| 3xcalibur | 21473 Б, `0x33da378f…56a5` | пар 58; factory() 58/58; реестр 58/58; CREATE2 58/58; роутер ✓ | да: 403 / 19 / 0,1 | [документация протокола](https://3six9innovatio.gitbook.io/documentation/contracts/official-3xcalibur-contracts) (роутер 0x8e72…cb5d; его factory() = фабрика, суд 23.12) | снята | я снял, он нет |
| solidlizard | 23021 Б, `0xec760821…5fc2` | пар 205; factory() 205/205; реестр 205/205; CREATE2 205/205; роутер ✓ | да: 4724 / 57 / 0,0 | [сайт протокола (приложение)](https://solidlizard.finance/_next/static/chunks/pages/_app-f1fc3fd3267f5d7af3b4.js) | снята | я снял, он нет |
| solunea-arbitrum | 22522 Б, `0x07c66fb1…a7a0` | пар 33; factory() 33/33; реестр 33/33; CREATE2 33/33; роутер ✓ | да: 462 / 14 / 0,1 | [документация протокола](https://solunea.gitbook.io/solunea-dex/security/contracts) | снята | я снял, он нет |
| sterling | 22509 Б, `0x8e580b68…50f4` | пар 86; factory() 86/86; реестр 86/86; CREATE2 86/86; роутер ✓ | да: 369 / 13 / 0,1 | [документация протокола](https://sterling-finance.gitbook.io/welcome/fundamentals/contracts) | снята | я снял, он нет |
| mm-finance-v3-arbitrum | 3859 Б, `0x1b349df9…8a48` | пар 20; factory() 20/20; реестр 20/20 | да: 3373 / 6 / 0,0 | нет | **осталась**: то же, что MM Finance V2 | он снимал, я нет |
| crescentswap | 24535 Б, `0x79b3456c…bc94` | пар 29; factory() 29/29; реестр 29/29 | да: 277 / 7 / 0,1 | нет | **осталась**: живой страницы протокола с адресом не найдено (сайт, репозитории); архив сайта из оболочки не открылся | он снимал, я нет |
| zipswap | 13432 Б, `0xcda4751b…a50e` | пар 9; factory() 9/9; реестр 9/9; CREATE2 9/9 | да: 276 / 6 / 0,1 | нет | **осталась**: источника нет, в Sourcify кода нет (404) | — |
| swapsicle-v1 | 11675 Б, `0xe1ebb98e…33de` | пар 5; factory() 5/5; реестр 5/5; CREATE2 5/5; роутер ✓ | да: 55 / 5 / 0,8 | [репозиторий протокола](https://github.com/swapsicledex/swapsicle-contract-addresses/blob/cd69c2d6cab6f48df974f2900d1eb80b9368bfac/index.js) | снята | — |
| zyberswap-stableswap | 45 Б, `0xdd6efaa9…cd74` | пул без фабрики (в списке приложения) | да: 52 / 1 / 2,6 | [сайт протокола (приложение)](https://app.zyberswap.io/_next/static/chunks/pages/_app-75e8dbb9414a6154.js) | снята | — |
| zyberswap-v3 | 13227 Б, `0x27385db0…b426` | пар 50; factory() 50/50; реестр 50/50; роутер ✓ | да: 11469 / 14 / 0,0 | [сайт протокола (приложение)](https://app.zyberswap.io/_next/static/chunks/pages/_app-75e8dbb9414a6154.js) | снята | — |
| arbidex | 19147 Б, `0xe4d07a35…ccee` | пар 94; factory() 94/94; реестр 94/94; CREATE2 94/94; роутер ✓ | да: 3615 / 22 / 0,0 | [документация протокола](https://arbidex.gitbook.io/arbitrum-exchange/security/contracts) | снята | — |
| arbidex-v3 | 2587 Б, `0x01a40150…0781` | пар 50; factory() 50/50; реестр 50/50 | да: 312 / 5 / 0,7 | [документация протокола](https://arbidex.gitbook.io/arbitrum-exchange/security/contracts) | снята | — |
| swapline-v1 | 10587 Б, `0x0b033513…78d4` | пар 5; factory() 5/5; реестр 5/5 | нет: 0 | нет | **осталась**: обменов за 28 дней нет; живой страницы протокола с адресом не найдено (сайт, репозитории); архив сайта из оболочки не открылся | — |

## Расхождения с arb/records

- Совпало (сняты у обоих) — 15. Он снимал, здесь осталась — 11: AlienFi, Arbiswap, CrescentSwap, DegenBrains, MM Finance V2 и
  V3, SharkySwap, ShekelSwap, SpartaDEX, SwapFish, Swaprum: код и связи сходятся, источника протокола нет.
- Здесь снята, он не снимал — 12: Swapr, Fraxswap, Antfarm, KewlSwap, DeltaSwap, Solidly V3, Mind Games, 3xcalibur,
  SpinaqDEX, SolidLizard, Solunea, Sterling. Хеши создания пар Elk, ApeSwap, Swapr, DeltaSwap, Omni V2 у обеих записей одни.
- SpinaqDEX: по цепи пара принимает 0,16 %, ниже — откат «UniswapV2: K». Проверено на трёх парах в обе стороны: 0x5d61…b090,
  0xd2a4…8c24 — 0,16 %; 0xe706…80c8 — 0,16 % и 0,1573 % (мелкие резервы, целые числа). Документация — 0,20 %; роутер
  протокола (getAmountsOut, 23.12.2026, блок 536070411) считает 0,30 % на всех трёх. В справочнике — 0,16 и расхождение.

## Слабые места источников

- OreoSwap — сайт рвёт часть соединений. Файл приложения открыт 23.12.2026 в 16:36 и 20:05 UTC обычным curl с повторами
  (3 ответа из 5, одинаковые: 928662 байт, sha256 b1a74184…0375; полностью — verify46_sources.json); фрагмент с адресом фабрики
  и хешем создания 0x1aa99c… — tests/data/first_run_dex_arbitrum/oreoswap_main_2026-12-23.json. Роутер оттуда же — отправитель 53 обменов в парах фабрики.
- Mind Games — WETH() роутера 0x2d9c0e1b…212d — чужая обёртка с именем «Wrapped Ether» и символом WETH: она в 5 парах из 16,
  настоящий WETH — в одной (блок 536074622). Нативной бот считает только dex.native_wrapped: src/venues/bsc_dex/pools/wrapped.rs
  natives / split; dex.router в строке не задан, и WETH() этого роутера бот не спрашивает.
- dexSWAP, ApeSwap,
  DeltaSwap — роутера на странице нет; связь дали отправители обменов (`routers` записи).
- Solidly V3, Arbitrum Exchange V3 — роутер не найден. DackieSwap V2 — один обмен за 28 дней.

## Что внесено в справочник, кроме пометок

- Хеши кода из той же записи у видов, где они обязательны: Swapr, Fraxswap, Elk, ApeSwap, Antfarm, KewlSwap, DeltaSwap,
  Omni V2, OasisSwap, 3xcalibur, SolidLizard, Solunea, Sterling (у Omni V2 и OasisSwap пометка осталась).
- Измеренные комиссии и уровни (dex-settings-arbitrum.md §12, запись arbitrum_forks_585_2026-12-23) — и у строк с пометкой.
  У Mind Games, SpinaqDEX, KewlSwap, Forge SX, Moonbase Alpha, ZipSwap исходника пары нет — меняется ли комиссия, не доказано.
  KewlSwap: 0,3 % подтверждено обменами (у критика из 6 последних обменов сети 5 — ровно 0,3 %, ниже — ни одного).
- Правила solidly_v1: 3xcalibur — fee() / 10^6; SolidLizard, Solunea — 1 / swapFee(); Sterling — 1 / swapFeeChosen(); пауза —
  isPaused() фабрики (исходники Sourcify exact_match, комиссия сошлась с симуляцией).
- Уровень 100 у Uniswap V3 и Rubicon CLMM: feeAmountTickSpacing(100) = 1.

Не хватает: DeltaSwap — роутер и его хеш; Fraxswap, Solidly V3, Antfarm — модули (развёртывает владелец), Antfarm — ещё уровни и
хранилище. Снятая пометка только разрешает включение.

## Страницы, которые оболочка не открыла

- web.archive.org (срок ответа вышел): docs.swapfish.fi, swapfish.fi, docs.spartadex.io, docs.swaprum.finance, docs.kaleidocube.xyz,
  docs.degenbrains.com, docs.zipswap.fi, docs.swapline.com, docs.3xcalibur.com и архивы сайтов SharkySwap, AlienFi,
  Arbiswap, ShekelSwap, CrescentSwap, OasisSwap.
- Отказ сайта: omni.exchange и docs.omni.exchange (402), mm.finance (401), arbimm.finance (404); exchange.themoonbase.app
  не отвечает.
