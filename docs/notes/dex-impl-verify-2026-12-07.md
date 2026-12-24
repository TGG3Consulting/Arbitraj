# Сверка реализаций DEX 07.12.2026 (ветка claude/dex-impl-verify)

Данные узлов — ответ серверного ИИ (BSC 138008502, Base 67401426). Исходники — GitHub, Sourcify (через WebFetch). RPC из облака недоступен, байткод не читался.

## LunarBase
- Base: прокси 0x0000eFC4…1b99 → реализация 0x2ef81a04…f7ab, keccak 0x9b95ee10…1116 (24423 байт). Прокси keccak 0x0281e85a…9936 — тот же, что в настройках.
- BSC: прокси 0x00007904…1b99 (keccak 0x9510e68e…4715) → 0x68f84351…3cb5 (keccak 0x8207936e…1e06, 24569 байт). X()=0, Y()=USDT, paused()=false.
- Исходник: обе новые реализации НЕ верифицированы (Basescan: Unverified; BscScan не открылся). Официальный Lunarbase-Lab/LunarBaseIntegrations (последний коммит 2adec12, 11.09.2026, v0.4.1) называет Base 0x4e87177c…, BSC 0xef700199… — ни одна не совпадает с цепочкой. Совместимость ABI/формул по исходнику не подтверждена.
- Исполнение на BSC: BasePmmExecutor.sol зашивает chainid 8453 и прокси Base — режим lunarbase_module на BSC не работает; вид lunarbase в exec_kind — без исполнения (сигнал).
- Сделано: отказ pmm_attest пишет фактическую реализацию/хеш и ожидаемые — уходит в уведомление dex.pool_unread.

## Lista StableSwap, пул 5 0x1a071f39…1225
- Реализация 0x212b836d…a126 (21400 байт, keccak 0xd1150994…38f7) vs основная 0xec090e37…7c57 (21357 байт, 0x55a0456d…0950).
- lista-dao/moolah: StableSwapPool.sol не менялся с 1095974 (08.04.2026, skipPriceDiff) до HEAD d335e69; в broadcast нет ни одного из двух адресов. Верифицированный исходник 0x212b… получить не удалось. Совместимость не подтверждена — список dex.pool_implementation не делался.

## ElfomoFi BSC
- Роутер 0xf0f0F0F0…5f73 на BSC: 4647 байт, keccak 0xb52703fa…0d64 (Base 5977 байт, 0xea303843…eb59). docs.elfomo.fi: один адрес на всех сетях.
- В коде роутера BSC нет адресов pricing 0xffffffbb…d038 и vault 0xbb1b19f1…0c99 ни как PUSH32, ни как 20 байт (на Base — 10 и 3 совпадения). Профиль pmm_profile требует dex.pmm_pricing_offsets / dex.pmm_vault_offsets — на BSC их нет. Исходник роутера закрыт. Нужен байткод для поиска фактических pricing/vault BSC.

## Ring BSC
- Sourcify chain 56 exact_match: UniversalRouter 0x1Fb6ef96…, RingRouter 0x20504f37…. RingRouter — тот же ABI, что Ethereum (WETH, fwWETH, factory, fewFactory, getAmountsOut).
- UniversalRouter BSC: 0x23 читает recipient/amountIn/amountOutMin/payerIsUser, path = toAddressArray(3), платит path[0] (обёртку), выход — обёртка получателю; флага isOriginalOutput (0xa0 на Ethereum) нет. 0x27 (token, recipient, amount) из баланса роутера; 0x28 (wrappedToken, recipient, amountMin) разворачивает весь остаток. Прежнее кодирование на BSC выдало бы обёртку вместо underlying. Исправлено значением ring_few_bsc.

## Дополнение 24.12.2026 (П8) — код с публичных узлов, tests/data/contract_codes_2026-12-24 (tools/public_record/codes.py)
- **LunarBase сменил реализацию в обеих сетях:** Base 0x10fb1fb9…8274 (keccak 0xba3c7a33…0953), BSC 0x2758d494…8b19 (keccak 0x61e4d918…0546);
  в настройках — Base 0x88460bd8…b80f (config/first_run_dex.json), BSC 0x68f84351…3cb5 (config/pmm_bsc.json,
  ui/src/assets/pmm-bsc.json). Исходников новых реализаций в Sourcify нет. Бот такую DEX не торгует (pools/pmm_attest.rs verify), а карточка
  размещения PmmExecutor в BSC откажет: слот реализации сверяет ui/src/lib/pmmDeploy.js:45.
- **Lista, пул 5: исходник теперь проверен** (0x212b836d…a126, Sourcify exact_match). От основной реализации 0xec090e37…7c57 (тоже
  exact_match) отличия только в двух модификаторах: у пула 5 `whenNotPaused` стоит на add_liquidity и
  не стоит на donate_admin_fees, у основной — наоборот;
  обмен, get_dy, комиссия, проверка цены — тот же текст. evmVersion: osaka у основной, prague у пула 5.
- **ElfomoFi BSC: поправка.** В том же коде роутера (keccak 0xb52703fa…0d64) адреса есть: pricing 0xffffffbb…d038 — 10 раз, vault
  0xbb1b19f1…0c99 — 3 раза, оба с кодом на BSC; Sourcify — match (src/ElfomoFi.sol). Прежнее «адресов нет» неверно.
- Infinity Vault BSC 0x238a3588…e6c4 — код есть, Sourcify match; в профилях бота тот же адрес.
- BrownFiV3Factory Arbitrum: keccak = dex.factory_runtime_hash, Sourcify exact_match. Сверка с GitHub BrownFi/v3-core отсюда не
  сделана: репозиторий для сеанса недоступен — пометка строки brownfi-v3 остаётся.

## Дополнение 24.12.2026 (решение 628) — новая реализация LunarBase
- Селекторы: ушёл isWhitelisted(address) (адаптер его не зовёт); пришли setRecipientBlacklist / isRecipientBlacklisted и неподписанные —
  Base ещё 10, BSC ещё 2 (0x2ef66344, 0xd0b30eb1). Всё, что зовёт адаптер и PmmExecutor, на месте.
- Логика цены — в трёх библиотеках, вшитых в код реализации (delegatecall). Две прежние и общие для сетей (0xee19b498…29c0, 0xf4db2d87…290b),
  третья заменена: Base 0xec5fc5b2… → 0x512dc2f6…7557, BSC 0x2009fcad… → 0xbd57c748…1102. Она читает GASPRICE, BASEFEE и ORIGIN — отсюда
  надбавка за чаевые и запрет второго обмена в блоке. Адреса библиотек (и вложенных в них) зашиты в код, прокси среди них нет — подмена без смены хеша реализации невозможна.
- Официальный реестр называет Base 0xcd109ba8…, BSC 0xEb6F8848… — с цепочкой снова не совпал.
