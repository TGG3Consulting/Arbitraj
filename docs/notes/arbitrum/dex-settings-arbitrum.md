# Настройки области «DEX» площадки arb_dex — DEX Arbitrum One с видом пула в коде (решение 448, 20.11.2026)

**Решение 450 (20.11.2026, ветка t226/arb-dex-code-a):** код T448-01…05 сделан — статусы ниже обновлены (пометка
«решение 450»; ревью 450: везде, где код есть, — «код есть, сверка — T450-01 (запись)», не «готово»: записи узла ещё нет): PancakeSwap V2 / V3 —
код есть, сверка — T450-01 (запись) (`pancakeswap_v3`), iZiSwap — код есть, сверка — T450-01 (запись) (поиск по фабрике), KyberSwap Classic Static Fee и
Legacy — код есть, сверка — T450-01 (запись) (дочерние ключи dex.sub_dex), Balancer V2 — + 2Tokens, weighted v2/v3/v4, stable v2
(dex.balancer_math), Curve — механизм есть, 2pool / старые plain — T450-02, crypto — T433-F3.

Задача: для каждого DEX Arbitrum One со статусом «вид есть в коде» (docs/notes/arbitrum/dex-coverage-arbitrum.md,
задачи T433-*) — полный набор настроек области «DEX», как у DEX BSC: вид, адреса, правило комиссии, включение. Код не
менялся. Задачи кода и проверки — docs/TASKS.md, блок «Решение 448».

## 0. Правила и источники

**Ключ области «DEX».** `src/venues/bsc_dex/ctx_place.rs:65-73, 100-106` (433-з): у площадки не сети по умолчанию ключ
= «id индексатора» + «@» + dex.chain площадки. У arb_dex dex.chain по плану — `arbitrum` (catalog/dex.rs:94), ключ —
`<id GeckoTerminal>@arbitrum`, например `uniswap_v3_arbitrum@arbitrum` (тест ctx_place.rs:124-130). Свои ключи
площадка берёт по суффиксу (own_dex, ctx_place.rs:110-115). У DEX, которых нет в GeckoTerminal (DODO, Saddle, WOOFi,
iZiSwap), id вводит Тигран («Добавить DEX», решение 128, pools/dex_ids.rs) — тоже с `@arbitrum`; ниже id — предложение,
имя выбирает Тигран.

**Какие настройки нужны виду** — `pools/families.rs:490-634` (required) и classify (`families.rs:455-484`): dex.kind,
dex.pool_enabled = да и все адреса вида; у видов tradable и не форк (pancakeswap_v2/v3, uniswap_v2/v3/v4) — ещё
dex.universal_router, dex.universal_router_version, dex.permit2 (`families.rs:494-500`). dex.quoter_virtual = да убирает
dex.quoter (`families.rs:630-632`). dex.v3_fee_tiers / dex.cl_tick_spacings / dex.pair_lookup_max — только для поиска
по фабрике (index.factory_scan, catalog/dex.rs:171-172, 184). Поиск по фабрике умеет только виды из
`pools/factory_calls.rs:72-103` (V2, SmarDex, Nomi, DMM, Solidly, Algebra/Integral, DODO, Pancake/Lista Stable, WooFi,
V3 по уровням, Slipstream, Maverick); Curve 2020 / Saddle — списком dex.stable_pools (решение 292).

**dex.pool_enabled** — флаг включения (catalog/dex.rs:100). Ниже «да» — значение для включения; включает Тигран.

**Настройки площадки (не область «DEX»)** — dex.integral_tick_steps, dex.bin_depth_usd, dex.quoter_max_diff_pct,
index.factory_scan и т.п. (область V) — у arb_dex задаются отдельно, в этот документ не входят. Попутно: обёртка
нативной монеты Arbitrum — WETH `0x82aF49447D8a07e3bd95BD0d56f35241523fBab1` (Uniswap docs, v3-arbitrum-deployments,
таблица «Wrapped Native Token»; тот же weth9 в параметрах UR 2.0.0, см. ниже) — это dex.native_wrapped площадки.

**Источники (только официальные, прочитаны 20.11.2026).** arbiscan.io и публичные узлы Arbitrum из песочницы закрыты
(прокси: 403) — верифицированный исходник взят с **Sourcify** (sourcify.dev/server/v2/contract/42161/<адрес>,
через WebFetch), развёртывания и адреса — из официальных репозиториев GitHub (клон, коммит указан) и страниц
документации. Значения on-chain (eth_call) в этой проверке не читались — где нужны, это отдельная проверка своим узлом
(TASKS 448).

Репозитории (коммит):
- Uniswap/docs `d49ac3efc2ed8c8291aaf0e0194fd9c5b3c5d55a` — content/protocols/v2/deployments.mdx,
  content/protocols/v3/deployments/v3-arbitrum-deployments.mdx, content/protocols/v4/deployments.mdx;
- Uniswap/universal-router `3be05ae0` (deploy-addresses/arbitrum.json), тег `2.0.0` = `3663f6db`
  (script/deployParameters/DeployArbitrum.s.sol L10-L15);
- Uniswap/v3-core тег v1.0.0 (contracts/UniswapV3Factory.sol L26-L30), Uniswap/v2-core master
  (contracts/UniswapV2Pair.sol L180-L182);
- pancakeswap/pancake-developer `d620e1d0` (docs/pages/contracts/v2|v3|universal-router|permit2|stableswap/*.md),
  pancakeswap/pancake-v3-contracts `98684794` (projects/v3-core/contracts/PancakeV3Factory.sol L41-L53);
- sushi-labs/sushi `76d9cd5c` (src/evm/config/features/sushiswap-v2.ts, sushiswap-v3.ts, pancakeswap-v2.ts,
  uniswap-v2.ts), sushiswap/v2-core `a349882c` (contracts/UniswapV2Pair.sol L193-L194);
- KyberNetwork/ks-elastic-sc `4ab08c0a` (README.md L6-L17);
- balancer/balancer-deployments `b55dc2b8` (v2/tasks|deprecated/*/output/arbitrum.json);
- lfj-gg/joe-sdk-v2 `a6f5a8c3` (src/constants/v2Addrs.ts);
- SmarDex-Dev/smart-contracts `7ab2beb2` (deployments/arbitrum, deployments/bsc);
- curvefi/stableswap-ng `3332cd44` (scripts/deployments.py L24-L32, scripts/set_up_base_pools.py L74-L79,
  contracts/main/CurveStableSwapNG.vy L216);
- saddle-finance/saddle-contract `2cfdd055` (deployments/arbitrum_mainnet);
- woonetwork/docs `9bcc162d` (references/readme/arbitrum-one.md L5, bnb-smart-chain.md), woonetwork/WooPoolV2 `f73a0f64`;
- izumiFinance/izumi-docs `652b2692` (docs/source/iZiSwap/deployed_contracts/mainnet.rst L53-L110).

Страницы документации (WebFetch 20.11.2026): docs.kyberswap.com/liquidity-solutions/kyberswap-classic/contracts/classic-contract-addresses;
docs.mav.xyz/technical-reference/contract-addresses/v2-contract-addresses; docs.camelot.exchange/contracts/arbitrum/one-mainnet;
docs.dodoex.io/en/developer/contracts/dodo-v1-v2/contracts-address/arbitrum.

Статусы: **готово** — все обязательные настройки вида имеют значение из официального источника и исходник развёртывания
сверен с видом (в «оговорке» — что ещё проверить своим узлом при включении); **нужен код** — без изменения кода DEX не
подключить; **не подтверждено** — нет официального значения или исходник не сверен (почему — в строке).

## 1. Сводка

| № задачи | Ключ области «DEX» | dex.kind | Статус |
| --- | --- | --- | --- |
| T433-061 | `uniswap-v2-arbitrum@arbitrum` | uniswap_v2 | **готово** |
| T433-002 | `uniswap_v3_arbitrum@arbitrum` | uniswap_v3 | **готово** |
| T433-073 | `uniswap-v4-arbitrum@arbitrum` | uniswap_v4 | **готово** |
| T433-001 | `sushiswap_arbitrum@arbitrum` | v2_fork | **готово** |
| T433-044 (новое) | `sushiswap-v3-arbitrum@arbitrum` | v3_fork | **готово** (семейство установлено этой проверкой) |
| T433-007 | `kyberswap_classic_arbitrum@arbitrum` | kyber_dmm | **готово** (DMM; решение 450: Static Fee и Legacy — код есть, сверка — T450-01 (запись), дочерние ключи, §2.6) |
| T433-051 | `smardex-arbitrum@arbitrum` | smardex | **готово** |
| T433-074 | `maverick-v2-arbitrum@arbitrum` | maverick_v2 | **готово** |
| T433-084 | `camelot-v4@arbitrum` | algebra_integral | **готово** |
| T433-034 | `traderjoe-v2-1-arbitrum@arbitrum` | lb_v21 | **готово** (оговорка — реализация пары, T448-11) |
| T433-014 | `balancer_arbitrum@arbitrum` | balancer_v2 | **готово частично** (решение 450: 20210418 / 20210624 — готово; 2Tokens / weighted v2–v4 / stable v2 — код есть, сверка — T450-01 (запись), дочерние ключи, §2.11; composable stable, meta-stable, LBP, linear, managed — решение 473: код есть, сверка — запись balancer_v2_more.py) |
| T433-005 | `curve_arbitrum@arbitrum` | curve_stableswap_ng | **готово частично** (пулы фабрики NG; решение 450: механизм дочерних ключей есть; 2pool / старые plain — нужен код, T450-02; crypto — T433-F3) |
| T433-086 | `dodo-amm-dvm@arbitrum`, `dodo-amm-dpp@arbitrum`, `dodo-amm-dsp@arbitrum` (id — предложение) | dodo_dvm / dodo_dpp / dodo_dsp | **готово** (пулы — только поиском по фабрике) |
| T433-098 | `iziswap@arbitrum` (id — предложение) | iziswap | **код есть, сверка — T450-01 (запись)** (решение 450: поиск по фабрике pool(x, y, fee), §3.1) |
| T433-049 | `pancakeswap-v2-arbitrum@arbitrum` | pancakeswap_v2 | **код есть, сверка — T450-01 (запись)** (решение 450: dex.universal_router_version = `pancakeswap_v3`, §4.1) |
| T433-050 | `pancakeswap-v3-arbitrum@arbitrum` | pancakeswap_v3 | **код есть, сверка — T450-01 (запись)** (решение 450, §4.1) |
| T433-064 | `pancakeswap-stableswap-arbitrum@arbitrum` | pancake_stableswap | **готово** (решение 471: фабрика 0x5D5f…a77a — infinity-universal-router DeployArbitrum.s.sol; вид без изменений, шаг STABLE_U256; оговорка — запись tools/arbitrum_record/pancake_stable.py, §4.2) |
| T433-006 | `kyberswap_elastic_arbitrum@arbitrum` | kyber_elastic (решение 462; было kyber_elastic_v1) | **готово** (решение 462: пулы GeckoTerminal — фабрика v2 0xC7a5…8C4A, адреса v2 docs.kyberswap.com; оговорка — повтор записи kyber_elastic_v1.py, pools_v2.json; пулы v1 Legacy — T462-01; включать ли — Тигран, §4.3) |
| T433-083 | `aero-slipstream-arbitrum@arbitrum` | slipstream_aero | **решение 470: код есть, запись aero.py** (было: нужен код) — развёртывание Arbitrum найдено (Dromos-Labs/metadex-slipstream-public, «Slipstream V3»), комиссия — от крючка обмена, вид slipstream не подходит (T448-09, решение 451, §4.4) |
| T433-087 | `saddle-finance@arbitrum` (id — предложение) | saddle_stableswap | **готово** (решение 451: математика = Nerve; swapStorage 7 полей и FlashLoan — исправлено в виде; оговорка — запись tools/arbitrum_record/saddle.py, §4.5) |
| T433-095 | `woofi-swap@arbitrum` (id — предложение) | woofi_v2 | **готово** (решение 451; решение 462: dex.oracle = wooracle() пула с цепи 0xf9b0…8081, не адрес документации; state() этого оракула — повтор записи woofi.py; реализация 0x7b5f…4281 своим узлом совпала, §4.6) |
| T433-104 | `zyberswap-v3@arbitrum` (id — предложение; у GeckoTerminal нет) | thena_fusion | **готово** (адрес из адаптера DefiLlama, код подтверждён Sourcify; принято координатором по правилу Тиграна 20.11 (взрослые продовые решения без вопросов); включает DEX Тигран после записи T487-01; код — Sourcify 42161 = THENA Fusion, §4.7) |
| T433-090 (решение 482) | `joe-dex@arbitrum` (id — предложение) | v2_fork | **готово настройками, ждёт записи T482-01** (§7.1) |
| T433-097 (решение 482) | `swapsicle-v1@arbitrum` (id — предложение) | v2_fork_executor | **готово настройками, ждёт записи T482-01** (адрес фабрики — DefiLlama, §7.2) |
| T433-101 (решение 482) | `zyberswap-stableswap@arbitrum` (id — предложение) | saddle_stableswap | **готово настройками, ждёт записи T482-01** (§7.3) |
| T433-106 = T433-026 (решение 482) | `arbidex@arbitrum` | v2_fork_executor | **готово настройками, ждёт записи T482-01** (§7.4) |
| T433-111 = T433-041 (решение 482) | `arbidex-v3@arbitrum` | v3_fork | **готово настройками, ждёт записи T482-01** (TickLens Uniswap, §7.5) |
| T433-092 / T433-082 (решение 482) | `rubicon-clmm-arbitrum@arbitrum` | v3_fork | **готово настройками, ждёт записи T482-01** (§7.6) |
| T433-092 (решение 482) | `rubicon-aquila@arbitrum` (id — предложение) | v2_fork | **готово настройками, ждёт записи T482-01** (§7.7) |
| T433-107 (решение 482, доделка) | `swapline-v1@arbitrum` (id — предложение) | lb_v21 | **код источника пулов есть (getAllLBPairs, LBPairCreated), ждёт записи T482-01** (§7.9) |
| T433-144 (решение 482, доделка) | `metric-v1@arbitrum` (id — предложение) | metric_omm | **код источника пулов есть (перечисление фабрики, PoolCreated), ждёт записи T482-01** (§7.10) |
| T433-133 (решение 482) | `omni-exchange-flux` | pancakeswap_infinity_cl | **нужен код** — T482-04 (§7.8) |

Решение 451 (20.11.2026): Kyber Elastic, Saddle, WOOFi → **готово** (с оговорками записи узла), Aero Slipstream →
**нужен код** (новое семейство), PancakeSwap StableSwap — **не подтверждено**. Итог после 451: **готово 15**, **нужен код
2**, **не подтверждено 4** (PancakeSwap V2, V3, StableSwap; плюс Sushi V3 — готово, 16-й).

Итог решения 448: из 20 DEX с видом в коде (15 GeckoTerminal + Curve частично + 4 DefiLlama) — **готово 12**, **нужен код 1**,
**не подтверждено 7**; плюс Sushi V3 (T433-044) — семейство установлено, **готово** (13-й). Готовы частично (пулы
других семейств под тем же id) — Curve, Balancer V2, KyberSwap Classic: задачи кода T448-02…04.
Решение 450: PancakeSwap V2, PancakeSwap V3, iZiSwap, KyberSwap Static Fee / Legacy — код есть, сверка — T450-01 (запись);
Balancer V2 и Curve — частично (нужен код: T450-02…07).

## 2. Готово к включению настройками

### 2.1 Uniswap V2 — `uniswap-v2-arbitrum@arbitrum` (T433-061)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `uniswap_v2` | вид пула = UniswapV2Pair: pairInitCodeHash Arbitrum `0x96e8ac4277198ff8b6f785478aa9a39f403cb768dd02cbee326c3e7da348845f` (universal-router 2.0.0, DeployArbitrum.s.sol L14) = UNISWAP_V2_INIT_CODE_HASH (sushi uniswap-v2.ts L23-L24, один на все сети) — тот же код пары v2-core |
| dex.factory | `0xf1D7CC64Fb4452F05c498126312eBE29f30Fbcf9` | Uniswap/docs v2/deployments.mdx L18; тот же v2Factory в UR 2.0.0 L12 |
| dex.router | `0x4752ba5dbc23f44d87826276bf6fd6b1c372ad24` | Uniswap/docs v2/deployments.mdx L18 |
| dex.v2_fee_source | `fixed` | комиссия пары — константа кода |
| dex.v2_fee_pct | `0.3` | v2-core UniswapV2Pair.sol L180-L182: `balance0.mul(1000).sub(amount0In.mul(3))` |
| dex.universal_router | `0xa51afafe0263b40edaef0df8781ea9aa03e381a3` | Uniswap/docs v3-arbitrum-deployments.mdx L28, v4/deployments.mdx L82; universal-router deploy-addresses/arbitrum.json: «UniversalRouterV2» |
| dex.universal_router_version | `2.0` | deploy-addresses/arbitrum.json: этот адрес = UniversalRouterV2 (2.0); 2.1.1 — `0x8B844f88…`, 2.1.2 — `0x2d014117…` (там же). У BSC uniswap — тоже UR V2 0x1906c1d6 (docs/notes/reflection-facts-2026-11-10.md:14). UR 2.0.0 знает v2Factory и v3Factory этой DEX (DeployArbitrum.s.sol L12-L15) |
| dex.permit2 | `0x000000000022D473030F116dDEE9F6B43aC78BA3` | v3-arbitrum-deployments.mdx L27; UR 2.0.0 L10 |
| dex.pool_enabled | да | включение — Тигран |

### 2.2 Uniswap V3 — `uniswap_v3_arbitrum@arbitrum` (T433-002)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `uniswap_v3` | docs ссылаются на uniswap-v3-core v1.0.0 (v3-arbitrum-deployments.mdx L14); poolInitCodeHash Arbitrum `0xe34f199b…8b54` (UR 2.0.0 L15) — тот же, что у Ethereum: один код пула |
| dex.factory | `0x1F98431c8aD98523631AE4a59f267346ea31F984` | v3-arbitrum-deployments.mdx L14 |
| dex.tick_lens | `0xbfd8137f7d1516D3ea5cA83523914859ec47F573` | там же L17 |
| dex.quoter | `0x61fFE014bA17989E743c5F6cB21bF9697530B21e` (QuoterV2) | там же L25 |
| dex.universal_router / _version / dex.permit2 | как у 2.1 (`0xa51afafe…`, `2.0`, `0x0000…22D473`) | там же L27-L28 |
| dex.v3_fee_tiers (необяз., только поиск по фабрике) | `100, 500, 3000, 10000` | v3-core v1.0.0 UniswapV3Factory.sol L26-L30 (конструктор); уровень 100 включён позже: feeAmountTickSpacing(100) = 1 (tests/data/arbitrum_facts_2026-12-23, блок 536008692) |
| dex.pool_enabled | да | — |

### 2.3 Uniswap V4 — `uniswap-v4-arbitrum@arbitrum` (T433-073)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `uniswap_v4` | Uniswap/docs v4/deployments.mdx L73-L85 (ссылки на v4-core / v4-periphery) |
| dex.pool_manager | `0x360e68faccca8ca495c1b759fd9eee466db9fb32` | v4/deployments.mdx L76 |
| dex.position_manager | `0xd88f38f930b7952f2db2432cb002e7abbf3dd869` | там же L78 |
| dex.state_view | `0x76fd297e2d437cd7f76d50f01afe6160f86e9990` | там же L80 |
| dex.quoter | `0x8928074CA1b241D8Ec02815881c1Af11E8bC5219` (V4Quoter) | там же L79 |
| dex.universal_router / _version / dex.permit2 | `0xa51afafe…`, `2.0`, `0x0000…22D473` | там же L82, L85; UR 2.0.0 знает v4PoolManager `0x360E68fa…` (DeployArbitrum.s.sol тега 2.0.0, L16) |
| dex.pool_enabled | да | — |

### 2.4 SushiSwap V2 — `sushiswap_arbitrum@arbitrum` (T433-001)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `v2_fork` | init code hash пары Arbitrum `0xe18a34eb0e04b04f7a0ac29a6e80748dca96319b42c54d679cb821dca90c6303` — тот же, что у всех сетей Sushi V2 (sushi sushiswap-v2.ts L67-L82); пара — UniswapV2Pair sushiswap/v2-core |
| dex.factory | `0xc35dadb65012ec5796536bd9864ed8773abc74c4` | sushi sushiswap-v2.ts L149 |
| dex.router | `0x1b02da8cb0d097eb8d57a175b88c7d8b47997506` | sushi sushiswap-v2.ts L189 |
| dex.v2_fee_source | `fixed` | — |
| dex.v2_fee_pct | `0.3` | sushiswap/v2-core UniswapV2Pair.sol L193-L194 (`mul(1000).sub(amount0In.mul(3))`); SDK sushiswap-v2-pool.ts L154 (`_997`) |
| dex.pool_enabled | да | — |

### 2.5 SushiSwap V3 — `sushiswap-v3-arbitrum@arbitrum` (T433-044, семейство установлено)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `v3_fork` | POOL_INIT_CODE_HASH Sushi V3 Arbitrum = `0xe34f199b19b2b4f47f68442619d555527d244f78a3297ea89325f843f87b8b54` (sushi sushiswap-v3.ts L4-L5, L81) = poolInitCodeHash Uniswap V3 (UR 2.0.0 L15) → код пула = Uniswap V3 (ABI Uniswap, вид v3_fork, families.rs:308) |
| dex.factory | `0x1af415a1eba07a4986a52b6f2e7de7003d82231e` | sushi sushiswap-v3.ts L43 |
| dex.tick_lens | `0x8516944e89f296eb6473d79aed1ba12088016c9e` | sushiswap-v3.ts L158 (SUSHISWAP_V3_TICK_LENS) |
| dex.quoter | `0x0524e833ccd057e4d7a296e3aaab9f7675964ce1` | sushiswap-v3.ts L196 (SUSHISWAP_V3_QUOTER) |
| dex.v3_fee_tiers (необяз.) | не задавать до проверки | уровни фабрики Sushi V3 на Arbitrum в прочитанных источниках не перечислены (T448-12) |
| dex.pool_enabled | да | исполнение — шаг V3 исполнителя (v3_fork tradable=false) |

### 2.6 KyberSwap Classic (DMM) — `kyberswap_classic_arbitrum@arbitrum` (T433-007)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `kyber_dmm` | Sourcify 42161 `0xD9bf…6974`: full match, DMMFactory, solc 0.6.12, один файл DMMFactory.sol с DMMPool, VolumeTrendRecorder, FeeFomula, MathExt — тот же набор, что у фабрики BSC (abi_dmm.rs:12-19); getTradeInfo → (_reserve0, _reserve1, _vReserve0, _vReserve1, feeInPrecision), getPools(IERC20, IERC20), PoolCreated(token0, token1, pool, ampBps, totalPool) |
| dex.factory | `0xD9bfE9979e9CA4b2fe84bA5d4Cf963bBcB376974` (DMMFactory, Dynamic Fee) | docs.kyberswap.com Classic Contract Addresses, Arbitrum |
| dex.quoter | `0xEaE47c5D99f7B31165a7f0c5f7E0D6afA25CFd55` (DMMRouter) | там же; на Sourcify исходника нет (оговорка: сверка роутера с DMMRouter02 — при включении) |
| dex.pool_enabled | да | — |

Оговорка: на той же странице — Static Fee (KSFactory `0x1c758aF0688502e49140230F6b0EBd376d429be5`, KSRouter
`0x5649B4DD00780e99Bab7Abb4A3d581Ea1aEB23D0`) и Legacy Static Fee (KSFactory `0x51E8D106C646cA58Caf32A47812e95887C071a62`).
Их пулы под тем же id GeckoTerminal не пройдут проверку фабрики DMM — нужен код (T448-02, T448-04).

**Решение 450:** KSPool = DMMPool с постоянной комиссией (dmm-smart-contracts@e557b57; Sourcify 42161 обеих KSFactory —
match), тот же вид. У `kyberswap_classic_arbitrum@arbitrum` — dex.sub_dex = `kyberswap_classic_arbitrum-ks@arbitrum,
kyberswap_classic_arbitrum-ksl@arbitrum` (имена — предложение, решает Тигран); дочерние ключи:

| Ключ | dex.kind | dex.factory | dex.quoter | dex.pool_enabled |
| --- | --- | --- | --- | --- |
| `kyberswap_classic_arbitrum-ks@arbitrum` | `kyber_dmm` | `0x1c758aF0688502e49140230F6b0EBd376d429be5` (KSFactory Static Fee) | `0x5649B4DD00780e99Bab7Abb4A3d581Ea1aEB23D0` (KSRouter) | да |
| `kyberswap_classic_arbitrum-ksl@arbitrum` | `kyber_dmm` | `0x51E8D106C646cA58Caf32A47812e95887C071a62` (KSFactory Legacy) | `0xC3E2aED41ECdFB1ad41ED20D45377Da98D5489dD` (KSRouter Legacy) | да |

Источник адресов — docs.kyberswap.com Classic Contract Addresses (Arbitrum). Оговорка: у Legacy KSRouter ссылка
обозревателя на странице ведёт на адрес DMMRouter — проверка ответом getAmountsOut в записи (T450-08).

### 2.7 SmarDex — `smardex-arbitrum@arbitrum` (T433-051)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `smardex` | SmarDex-Dev/smart-contracts 7ab2beb2: deployments/arbitrum/SmardexFactory.json и deployments/bsc/SmardexFactory.json — одинаковые deployedBytecode (SHA-256 строки 08b3cf62…) и solcInputHash `1a3e5ed825e3a0bcaf935206aae1ecd3`; фабрика BSC `0xA8EF6FEa…Af33` — та, по которой сделан вид (catalog/dex.rs:99). Пара создаётся фабрикой — код пары тот же |
| dex.factory | `0x41A00e3FbE7F479A99bA6822704d9c5dEB611F22` | deployments/arbitrum/SmardexFactory.json, поле address |
| dex.quoter_virtual | да | обязателен у smardex (catalog/dex.rs:197; families.rs:591) |
| dex.pool_enabled | да | — |

### 2.8 Maverick V2 — `maverick-v2-arbitrum@arbitrum` (T433-074)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `maverick_v2` | docs.mav.xyz v2-contract-addresses: Factory, Quoter, PoolLens — одни и те же адреса на Arbitrum, Base, BNB Smart Chain, Ethereum, Scroll (то же развёртывание, что на BSC: Quoter BSC `0xb40AfdB8…` — catalog/dex.rs:186) |
| dex.factory | `0x0A7e848Aca42d879EF06507Fca0E7b33A0a63c1e` | docs.mav.xyz |
| dex.quoter | `0xb40AfdB85a07f37aE217E7D6462e609900dD8D7A` | docs.mav.xyz |
| dex.pool_lens | `0x6A9EB38DE5D349Fe751E0aDb4c0D9D391f94cc8D` | docs.mav.xyz |
| dex.tick_radius | значение Тиграна (как у BSC) | параметр бота, не DEX (catalog/dex.rs:183) |
| dex.pair_lookup_max (необяз.) | значение Тиграна | параметр бота (catalog/dex.rs:184) |
| dex.pool_enabled | да | — |

### 2.9 Camelot V4 (Algebra Integral) — `camelot-v4@arbitrum` (T433-084)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `algebra_integral` | Sourcify 42161 `0xBefC…2f37`: AlgebraFactory, solc 0.8.20, комментарий «@dev Version: Algebra Integral 1.2.1» (AlgebraFactory.sol). Вид поддерживает 1.2.0/1.2.1 (Swap 9 полей, Burn с pluginFee — abi_algebra_integral.rs:27) |
| dex.factory | `0xBefC4b405041c5833f53412fF997ed2f697a2f37` | docs.camelot.exchange/contracts/arbitrum/one-mainnet, AMMv4 AlgebraFactory |
| dex.quoter_virtual | да | у Integral квотер только виртуальный (families.rs:543-545). Официальный Quoter V4 `0xFe24b2cDfF01B644995bc248bA8497467d688F7B` — в код не подключён |
| dex.custom_deployers (необяз.) | не задавать | официального списка деплоеров кастомных пулов Camelot в прочитанных источниках нет |
| dex.pool_enabled | да | — |

Оговорка: ABI самого пула (globalState, ticks, события) Sourcify у фабрики в первых 100 000 знаках не показал; версия 1.2.1
— из комментария фабрики. Сверка с квотером (dex.quoter_max_diff_pct) при включении.

### 2.10 LFJ Liquidity Book V2.1 — `traderjoe-v2-1-arbitrum@arbitrum` (T433-034)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `lb_v21` | Sourcify 42161 `0x8e42…fd4e`: exact match, LBFactory (src/LBFactory.sol), solc 0.8.10 — тот же адрес и компилятор, что у фабрики BSC (abi_lb.rs:9-10) |
| dex.factory | `0x8e42f2F4101563bF679975178e880FD87d3eFd4e` | lfj-gg/joe-sdk-v2 a6f5a8c3 src/constants/v2Addrs.ts L61-L64 (LB_FACTORY_V21_ADDRESS, ARBITRUM_ONE) |
| dex.pool_enabled | да | — |

Оговорка: реализация пары (клон) на Arbitrum не прочитана — getLBPairImplementation() фабрики на своём узле и Sourcify
реализации (T448-11). Попутно для T433-015: LBFactory v2.0 Arbitrum — `0x1886D09C9Ade0c5DB822D85D21678Db67B6c2982`
(v2Addrs.ts L52-L55, LB_FACTORY_ADDRESS).

### 2.11 Balancer V2 — `balancer_arbitrum@arbitrum` (T433-014)

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `balancer_v2` | вид сделан по Balancer 20210418-vault / 20210624-stable-pool (catalog/dex.rs:191-192); на Arbitrum развёрнуты те же задачи |
| dex.vault | `0xBA12222222228d8Ba445958a75a0704d566BF2C8` | balancer-deployments v2/tasks/20210418-vault/output/arbitrum.json |
| dex.factory | `0x7dFdEF5f355096603419239CE743BfaF1120312B` (WeightedPoolFactory 20210418) | v2/deprecated/20210418-weighted-pool/output/arbitrum.json |
| dex.balancer_stable_factory (необяз.) | `0x2433477A10FC5d31B9513C638F19eE85CaED53Fd` (StablePoolFactory 20210624) | v2/deprecated/20210624-stable-pool/output/arbitrum.json |
| dex.pool_enabled | да | — |

Оговорка (нужен код): одна фабрика весовых и одна стейблсвап. Пулы других фабрик Arbitrum не пройдут isPoolFromFactory:
WeightedPool2TokensFactory `0xCF0a32Bbef8F064969F21f7e02328FB577382018` (та же задача 20210418), weighted-pool-v2
`0x8df6EfEc5547e31B0eb7d1291B511FF8a2bf987c`, v3 `0xf1665E19bc105BE4EDD3739F88315cC699cc5b65`, v4
`0xc7E5ED1054A24Ef31D827E6F86caA58B3Bc168d7`, stable-pool-v2 `0xEF44D6786b2b4d544b7850Fe67CE6381626Bf2D6`, composable
stable v1–v6 (v2/deprecated/*composable-stable-pool*/output/arbitrum.json) — T448-03.

**Решение 450:** сверка build-info (balancer-deployments@b55dc2b8): WeightedPool2Tokens (задача 20210418) — тот же расчёт
обмена, что WeightedPool v1 (onSwap L255-L310, FixedPoint и WeightedMath задачи); weighted-pool v2 / v3 / v4 —
WeightedMath._calcOutGivenIn / _calcInGivenOut тот же текст, FixedPoint.powUp с точными степенями 1/2/4 (L134-L150),
множители — только decimals (курсы rate providers в обмен не входят — только в протокольную комиссию); stable-pool-v2
— StableMath._calculateInvariant по формуле Curve с округлением вниз (L57-L120). Настройка dex.balancer_math задаёт версию
у ключа. У `balancer_arbitrum@arbitrum` — dex.sub_dex = `balancer_arbitrum-w2t@arbitrum, balancer_arbitrum-wv2@arbitrum,
balancer_arbitrum-wv3@arbitrum, balancer_arbitrum-wv4@arbitrum` (имена — предложение); у каждого dex.kind = `balancer_v2`,
dex.vault = `0xBA12222222228d8Ba445958a75a0704d566BF2C8`, dex.pool_enabled = да и:

| Ключ | dex.factory | dex.balancer_stable_factory | dex.balancer_math |
| --- | --- | --- | --- |
| `balancer_arbitrum@arbitrum` (как выше) | `0x7dFdEF5f…312B` (20210418) | `0x2433477A…53Fd` (20210624) | не задавать (v1) |
| `balancer_arbitrum-w2t@arbitrum` | `0xCF0a32Bbef8F064969F21f7e02328FB577382018` (WeightedPool2TokensFactory, 20210418) | — | не задавать (v1) |
| `balancer_arbitrum-wv2@arbitrum` | `0x8df6EfEc5547e31B0eb7d1291B511FF8a2bf987c` (20220908-weighted-pool-v2) | `0xEF44D6786b2b4d544b7850Fe67CE6381626Bf2D6` (20220609-stable-pool-v2) | `v2` |
| `balancer_arbitrum-wv3@arbitrum` | `0xf1665E19bc105BE4EDD3739F88315cC699cc5b65` (20230206-weighted-pool-v3) | — | `v2` |
| `balancer_arbitrum-wv4@arbitrum` | `0xc7E5ED1054A24Ef31D827E6F86caA58B3Bc168d7` (20230320-weighted-pool-v4) | — | `v2` |

Источник адресов — balancer-deployments b55dc2b8 addresses/arbitrum.json. Не сделано (нужен код): composable stable
v1–v6, meta-stable 20210727, LBP 20210721, investment 20210907, managed, linear (aave / erc4626 / yearn / unbutton),
stable phantom — T450-03…07.

**Решение 473 (T450-03…07):** пулы остальных фабрик Balancer V2 Arbitrum — код есть (вид задаёт настройка
`dex.balancer_pool` ключа; сверка — запись `tools/arbitrum_record/balancer_v2_more.py`, тест
tests/arbitrum_balancer_v2_more_live.rs). По ключу на фабрику — добавить в dex.sub_dex у `balancer_arbitrum@arbitrum`;
у каждого: dex.kind = `balancer_v2`, dex.vault = `0xBA12222222228d8Ba445958a75a0704d566BF2C8`, dex.pool_enabled — решает
Тигран, dex.balancer_stable_factory и dex.balancer_math не задавать (при заданном виде не используются); у площадки
arb_dex должна быть задана dex.multicall3 (время блока — кеш курсов composable stable / meta-stable). Адреса —
balancer-deployments@b55dc2b8 addresses/arbitrum.json (имена ключей — предложение):

| Ключ | dex.factory | dex.balancer_pool | Задача build-info |
| --- | --- | --- | --- |
| `balancer_arbitrum-cs1@arbitrum` | `0xaEb406b0E430BF5Ea2Dc0B9Fe62E4E53f74B3a33` | `composable_stable` | 20220906-composable-stable-pool |
| `balancer_arbitrum-cs2@arbitrum` | `0x85a80afee867aDf27B50BdB7b76DA70f1E853062` | `composable_stable` | 20221122-composable-stable-pool-v2 |
| `balancer_arbitrum-cs4@arbitrum` | `0x2498A2B0d6462d2260EAC50aE1C3e03F4829BA95` | `composable_stable` | 20230320-composable-stable-pool-v4 |
| `balancer_arbitrum-cs5@arbitrum` | `0xA8920455934Da4D853faac1f94Fe7bEf72943eF1` | `composable_stable` | 20230711-composable-stable-pool-v5 |
| `balancer_arbitrum-cs6@arbitrum` | `0x4bdCc2fb18AEb9e2d281b0278D946445070EAda7` | `composable_stable` | 20240223-composable-stable-pool-v6 |
| `balancer_arbitrum-sph@arbitrum` | `0xdAE7e32ADc5d490a43cCba1f0c736033F2b4eFca` | `stable_phantom` | 20211208-stable-phantom-pool |
| `balancer_arbitrum-ms@arbitrum` | `0xEBFD5681977E38Af65A7487DC70B8221D089cCAD` | `meta_stable` | 20210727-meta-stable-pool |
| `balancer_arbitrum-lbp@arbitrum` | `0x142B9666a0a3A30477b052962ddA81547E7029ab` | `lbp` | 20210721-liquidity-bootstrapping-pool |
| `balancer_arbitrum-lbpn@arbitrum` | `0x1802953277FD955f9a254B80Aa0582f193cF1d77` | `lbp` | 20211202-no-protocol-fee-lbp |
| `balancer_arbitrum-inv@arbitrum` | `0xaCd615B3705B9c880E4E7293f1030B34e57B4c1c` | `investment` | 20210907-investment-pool |
| `balancer_arbitrum-mg1@arbitrum` | `0x956CCab09898C0AF2aCa5e6C229c3aD4E93d9288` | `managed` | 20221021-managed-pool |
| `balancer_arbitrum-mg2@arbitrum` | `0x8eA89804145c007e7D226001A96955ad53836087` | `managed` | 20230411-managed-pool-v2 |
| `balancer_arbitrum-la1@arbitrum` | `0xdcdbf71A870cc60C6F9B621E28a7D3Ffd6Dd4965` | `linear_v1` | 20211208-aave-linear-pool |
| `balancer_arbitrum-le2@arbitrum` | `0x2794953110874981a0d301286c986992022A62a1` | `linear_v1` | 20220404-erc4626-linear-pool-v2 |
| `balancer_arbitrum-lu@arbitrum` | `0x8878f1273466157a79570DdE1A42130e551B6EAd` | `linear_v1` | 20220425-unbutton-aave-linear-pool |
| `balancer_arbitrum-la2@arbitrum` | `0xe2E901AB09f37884BA31622dF3Ca7FC19AA443Be` | `linear` | 20220817-aave-rebalanced-linear-pool |
| `balancer_arbitrum-la4@arbitrum` | `0xf23b4DB826DbA14c0e857029dfF076b1c0264843` | `linear` | 20230206-aave-rebalanced-linear-pool-v4 |
| `balancer_arbitrum-la5@arbitrum` | `0x7396f99B48e7436b152427bfA3DD6Aa8C7C6d05B` | `linear` | 20230410-aave-linear-pool-v5 |
| `balancer_arbitrum-ly1@arbitrum` | `0xD8B6b96c88ad626EB6209c4876e3B14f45f8803A` | `linear` | 20230213-yearn-linear-pool |
| `balancer_arbitrum-ly2@arbitrum` | `0x19DFEF0a828EEC0c85FbB335aa65437417390b85` | `linear` | 20230409-yearn-linear-pool-v2 |
| `balancer_arbitrum-le4@arbitrum` | `0x7ADbdabaA80F654568421887c12F09E0C7BD9629` | `linear` | 20230409-erc4626-linear-pool-v4 |

Не сделано (решение 473): обмен с BPT самого пула у composable stable / stable phantom / managed (вход / выход
ликвидности одним токеном — _swapWithBpt / join / exit swap: протокольные комиссии, фактический выпуск) — такие пары не
берутся (TASKS T473-02). Composable stable v3 (20230206) в сети Arbitrum не развёрнут (addresses/arbitrum.json).

### 2.12 Curve — `curve_arbitrum@arbitrum` (T433-005), часть StableSwap-NG

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `curve_stableswap_ng` | curvefi/stableswap-ng 3332cd44 — тот же репозиторий, по которому сделан вид (решение 275) |
| dex.factory | `0x9AF14D26075f142eb3F292D5065EB3faa646167b` | scripts/deployments.py L24-L32 («arbitrum:mainnet» factory); scripts/deploy_pool.py L21 |
| dex.curve_ng_versions | `v7.0.0` | версия, с которой сверена математика (catalog/dex.rs:206; CurveStableSwapNG.vy L216). Реализация plain_amm Arbitrum `0xf6841C27fe35ED7069189aFD5b81513578AFD7FF` (deployments.py L29; добавлена коммитом 0b308e0 22.06.2024) — на Sourcify нет; её version() бот сверит сам, иной версии пул не возьмёт (T448-14) |
| dex.multi_pair (необяз.) | решение Тиграна | как у BSC (catalog/dex.rs:175) |
| dex.pool_enabled | да | — |

Оговорка (нужен код): под одним id GeckoTerminal у Curve — несколько семейств (одна dex.kind на ключ, families.rs:455):
2pool `0x7f90122BF0700F9E7e1F688fe926940E8839F353` (set_up_base_pools.py L76; шаблон не сверен с curve_stableswap),
Twocrypto/Tricrypto (T433-F3) — T448-02.

**Решение 450:** механизм дочерних ключей есть (dex.sub_dex у `curve_arbitrum@arbitrum`). 2pool — Vyper 0.2.12 (Sourcify
42161 match): A_PRECISION = 100, A_precise(), RATE_MULTIPLIER, двухмонетная формула D — не совпадает с шаблоном вида
curve_stableswap (Curve 2020 без A_PRECISION) и NG — нужен новый шаблон (T450-02). Crypto-пулы — дочерними ключами вида
T433-F3, когда он будет в коде.

**Решение 472:** вид `curve_stableswap_plain` есть. Дочерний ключ dex.sub_dex у `curve_arbitrum@arbitrum` (имя —
решение Тиграна, например `curve_arbitrum-plain@arbitrum`):

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `curve_stableswap_plain` | решение 472 |
| dex.stable_pools | `["0x7f90122BF0700F9E7e1F688fe926940E8839F353", "0x3E01dD8a5E1fb3481F0F589056b428Fc308AF0Fb"]` | curvefi/curve-js ab3f1c2 src/constants/pools/arbitrum.ts L15-L20 (2pool), L98 (ren — решение 481: исходник Sourcify, математика та же, что у 2pool) |
| dex.factory | `0xb17b674D9c5CB2e441F8e196a2f048A81355d031` | curve-js network_constants.ts L157 (ALIASES_ARBITRUM.factory); Sourcify 42161 match (FactorySidechains.vy, Vyper 0.2.16) |
| dex.curve_plain_implementations | `["0x54e8A25d0Ac0E4945b697C80b8372445FEA17A62", "0x73Ec37618683C274D0bBf5f5726aA856B2BDAB81", "0xD68970e266cE1A015953897C7055a5E0bC657Af8", "0x7DA64233Fefb352f8F501B357c018158ED8aA455", "0x6F9fb833501f46CBE6f6A4b6Cf32C834E5A5e8C5", "0x0100fBf414071977B19fC38e6fc7c32FE444F5C9", "0xe381C25de995d62b453aF8B931aAc84fcCaa7A62", "0xc379bA7b8e1c6C48D64e1cf9dD602C97c9fD0F40", "0xAAe75FAebCae43b9d541Fd875622BE48D9B4f5D0", "0x8866414733F22295b7563f9C5299715D2D76CAf4", "0x8d53E5De033078367Ad91527c53abfd1Eb6bfa86", "0x2ac56cEBc2D27c9bB51a11773355E44371Eb88D3", "0x89287c32c2CAC1C76227F6d300B2DBbab6b75C08", "0x06e3C4da96fd076b97b7ca3Ae23527314b6140dF"]` | curve-js factory/stable.ts L168-L183 (Plain2/3/4 Basic, Balances, ETH, Optimized; Plain2BasicEMA, Plain2ETHEMA) |
| dex.pool_enabled | после записи T472-01 — Тигран | — |

Решение 472 (доделка): реализации Balances / ETH / Optimized / EMA — тем же ключом (список выше); fraxbp 0xC9B8…40d5 —
пул фабрики на Plain2Basic (Curve API getPools/arbitrum/factory: implementationAddress 0x54e8…7A62) — берётся фабрикой.
Пулы с нативным ETH (Plain*ETH) — граф и котировка; исполнения нет (шагу CURVE исполнителя нужен вход/выход ETH —
новый шаг, TASKS T472-08).

Метапулы фабрики — второй дочерний ключ (имя — решение Тиграна, например `curve_arbitrum-meta@arbitrum`):

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `curve_stableswap_meta` | решение 472 |
| dex.factory | `0xb17b674D9c5CB2e441F8e196a2f048A81355d031` | curve-js network_constants.ts L157 |
| dex.curve_plain_implementations | `["0x09672362833d8f703D5395ef3252D4Bfa51c15ca", "0xBE175115BF33E12348ff77CcfEE4726866A0Fbd5", "0x8DEb66a4A40E370355bEe35f12E55Fe9c755d686", "0x3edE9b145F82e9e46C03f8A8F67B77aEE847b632"]` | curve-js factory/stable.ts L159-L166 (MetaUSD, MetaUSDBalances, MetaFraxUSD, MetaFraxUSDBalances) |
| dex.pool_enabled | после записи T472-01 — Тигран | — |

**Решение 472 (T472-10):** crypto-пул основного реестра EURS/2CRV `0xA827a652Ead76c6B0b3D19dba05452E06e25c27e` — вид
`curve_crypto2_v1` (вариант CryptoPair протокола tricrypto 2021: пул из списка, две монеты, математика CurveCryptoSwap2).
Третий дочерний ключ (имя — решение Тиграна, например `curve_arbitrum-eurs@arbitrum`):

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `curve_crypto2_v1` | решение 472 |
| dex.stable_pools | `["0xA827a652Ead76c6B0b3D19dba05452E06e25c27e"]` | curvefi/curve-crypto-contract 41e6289 «deployment-logs/2021-10-30. EURS/deployment.log» |
| dex.pool_enabled | после записи (tricrypto_v1.py/curve_crypto.py — T472-10) — Тигран | — |

**Решение 481 (T472-10):** исходники обоих найдены в Sourcify (docs/sources/curve_arbitrum/). WBTC/renBTC
`0x3E01dD8a5E1fb3481F0F589056b428Fc308AF0Fb` — вторым адресом в dex.stable_pools ключа `curve_stableswap_plain` (таблица
выше): get_D / get_y / get_dy / exchange — тот же текст, что у Plain2Basic, курс — константа RATE_MULTIPLIER = 10^28 =
10^(36 − 8) (обе монеты по 8 знаков — curve-js arbitrum.ts wrapped_decimals [8, 8]). ETH/wstETH
`0x6eB2dc694eB516B16Dc9FBc678C60052BbdD7d80` — вид `curve_stableswap_oracle`, четвёртый дочерний ключ (имя — решение
Тиграна, например `curve_arbitrum-wsteth@arbitrum`):

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `curve_stableswap_oracle` | решение 481 |
| dex.stable_pools | `["0x6eB2dc694eB516B16Dc9FBc678C60052BbdD7d80"]` | curvefi/curve-js ab3f1c2 src/constants/pools/arbitrum.ts L152 (wsteth) |
| dex.native_wrapped (площадка arb_dex) | WETH `0x82aF49447D8a07e3bd95BD0d56f35241523fBab1` — уже задана (§0) | без неё пул с меткой ETH не читается |
| dex.pool_enabled | после записи `curve_ren_wsteth.py` (T481-01) — Тигран | — |

Исполнение wstETH — шаг CURVE_ETH = 28, только исполнитель v5 (сборки v5 ещё нет — T472-08); до него пул в графе и
котировке, шаг не строится (причина «нужен исполнитель v5»).

### 2.13 DODO V2 — три ключа (T433-086)

Пулы DODO индексатор GeckoTerminal в сети arbitrum не отдаёт (dex-coverage-arbitrum.md, строка 86): источник — поиск по
фабрике (index.factory_scan = да у arb_dex; factory_calls.rs:90 — Q::Dodo).

| Ключ (предложение) | dex.kind | dex.factory | Источник адреса | Исходник |
| --- | --- | --- | --- | --- |
| `dodo-amm-dvm@arbitrum` | `dodo_dvm` | `0xDa4c4411c55B0785e501332354A036c04833B72b` | docs.dodoex.io contracts-address/arbitrum, DVMFactory | Sourcify 42161: exact match DVMFactory, solc 0.6.9 |
| `dodo-amm-dpp@arbitrum` | `dodo_dpp` | `0xa6Cf3d163358aF376ec5e8B7Cc5e102a05FdE63D` | там же, DPPFactory | Sourcify: exact match DPPFactory, solc 0.6.9 |
| `dodo-amm-dsp@arbitrum` | `dodo_dsp` | `0xC8fE2440744dcd733246a4dB14093664DEFD5A53` | там же, DSPFactory | Sourcify: exact match DSPFactory, solc 0.6.9 |

dex.pool_enabled = да у каждого. Оговорка: шаблоны пулов (клоны) фабрик на Arbitrum не прочитаны — T448-13.

## 3. Нужен код (решение 450: сделан)

### 3.1 iZiSwap — `iziswap@arbitrum` (T433-098) — код есть, сверка — T450-01 (запись) (решение 450)

Значения есть: dex.kind `iziswap`, dex.factory `0xCFD8A067e1fa03474e79Be646c5f6b6A27847399` (izumi-docs
deployed_contracts/mainnet.rst L53-L64, «Arbitrum (chainId: 42161) (updated on 2023.07.17)», Core factory), dex.quoter_virtual
= да (обязателен, catalog/dex.rs:197), dex.pmm_ladder_usd — значение Тиграна. **Почему нужен код:** iZiSwap нет в
GeckoTerminal arbitrum, а поиск по фабрике вид iziswap не умеет (factory_calls.rs:72-103 — `_ => continue`): пулы не
появятся в справочнике. Задача T448-05. Модули ядра Arbitrum (swapX2YModule `0xAC9788cf…`, swapY2XModule `0x93C22Fbe…`)
отличаются адресами от BSC — код пула сверить тогда же.

**Решение 450:** поиск по фабрике — pool(монета, встречный, fee) по уровням dex.v3_fee_tiers (factory_ask.rs Q::Izi).
Фабрика Arbitrum — Sourcify 42161 (iZiSwapFactory, solc 0.8.4): fee2pointDelta конструктора 100 / 400 / 2000 / 10000,
реестр pool пишется в обе стороны — как iZiSwap-core@3fe21eba. Настройки: dex.kind `iziswap`, dex.factory (выше),
dex.quoter_virtual = да, dex.pmm_ladder_usd — Тигран, dex.v3_fee_tiers = `100, 400, 2000, 10000` (проверка
fee2pointDelta своим узлом — запись T450-01), dex.pool_enabled = да; у arb_dex — index.factory_scan = да.

## 4. Не подтверждено

### 4.1 PancakeSwap V2 / V3 — `pancakeswap-v2-arbitrum@arbitrum`, `pancakeswap-v3-arbitrum@arbitrum` (T433-049, T433-050)

Адреса (pancake-developer d620e1d0):

| Настройка | V2 | V3 | Источник |
| --- | --- | --- | --- |
| dex.kind | `pancakeswap_v2` | `pancakeswap_v3` | — |
| dex.factory | `0x02a84c1b3BBD7401a5f7fa98a384EBC70bB5749E` | `0x0BFbCF9fa4f9C56B0F40a671Ad40E0805A091865` | v2/addresses.md L17; v3/addresses.md (Core, столбец «BSC, ETH, ARB…») |
| dex.router (V2) | `0x8cFe327CEc66d1C090Dd72bd0FF11d690C33a2Eb` | — | v2/addresses.md L39 |
| dex.quoter / dex.tick_lens (V3) | — | QuoterV2 `0xB048Bbc1Ee6b733FFfCFb9e9CeF7375518e25997`, TickLens `0x9a489505a00cE272eAa5e07Dba6491314CaE3796` | v3/addresses.md (Periphery, «BSC, ETH, Arbitrum…») |
| dex.v2_fee_source / pct | `fixed` / `0.25` | — | Sourcify 42161 `0x8cFe…a2Eb`: exact match PancakeRouter, getAmountOut `amountIn.mul(9975)` / `reserveIn.mul(10000)`; init code hash пары `0x57224589…4d2d` (= sushi pancakeswap-v2.ts L52, отличается от BSC `0x00fb7f63…`) |
| dex.v3_fee_tiers (необяз.) | — | `100, 500, 2500, 10000` | pancake-v3-contracts 98684794 PancakeV3Factory.sol L41-L53 (конструктор) |
| dex.universal_router | `0xFE6508f0015C778Bdcc1fB5465bA5ebE224C9912` | то же | universal-router/addresses.md L37 — раздел «PancakeSwap v3 Universal Router»; Infinity UR на Arbitrum нет (там же L10-L20: только BSC, Base, Robinhood) |
| dex.permit2 | `0x31c2F6fcFf4F8759b3Bd5Bf0e1084A055615c768` | то же | permit2/addresses.md L9 |
| dex.universal_router_version | `pancakeswap_v3` (решение 450) | то же | см. ниже |

Почему не подтверждено: у BSC эти DEX исполняет Infinity UR (`pancakeswap_infinity`). На Arbitrum — v3 UR. Sourcify
42161 `0xFE65…9912`: exact match UniversalRouter, solc 0.8.17; Commands.sol: V3_SWAP_EXACT_IN 0x00, V2_SWAP_EXACT_IN
0x08, WRAP_ETH 0x0b, UNWRAP_WETH 0x0c, BALANCE_CHECK_ERC20 0x0e; Dispatcher.sol: входы V2/V3 — (recipient, amountIn,
amountOutMin, path, payerIsUser) — те же байты, что пишет код для `pancakeswap_infinity` и `2.0`
(exec/swap_v2v3.rs:40 — отличие только у 2.1.1+). Не прочитаны: вход BALANCE_CHECK_ERC20 и параметры конструктора
(permit2, v2Factory, v3Deployer, v2InitCodeHash, v3InitCodeHash — RouterParameters). Вариант `pancakeswap_infinity`
включает умный роутер Infinity (dex_rules.rs:16-27), `2.0` — имя Uniswap. Нужен вариант формата для v3 UR PancakeSwap
или решение Тиграна (T448-01).

**Решение 450 — код есть, сверка — T450-01 (запись):** вариант `pancakeswap_v3` (exec/ur.rs Format::PancakeV3). Прочитано (Sourcify 42161 exact_match):
BALANCE_CHECK_ERC20 — abi.decode(address owner, address token, uint256 minBalance), успех — balanceOf(owner) ≥ minBalance;
WRAP_ETH / UNWRAP_WETH — (address, uint256); Constants: CONTRACT_BALANCE = 1 << 255, ADDRESS_THIS = address(2);
Payments.pay — CONTRACT_BALANCE = весь баланс роутера; 0x10 = OWNER_CHECK_721 (Infinity нет). Параметры конструктора
(RouterParameters): permit2 `0x31c2F6fc…c768`, weth9 `0x82aF4944…Bab1`, v2Factory `0x02a84c1b…749E`, v3Factory
`0x0BFbCF9f…1865`, v3Deployer `0x41ff9AA7…71c9` (= PancakeV3PoolDeployer, pancake-developer v3/addresses.md L12),
v2InitCodeHash `0x57224589…4d2d`, v3InitCodeHash `0x6ce8eb47…f7e2`. Пулы Infinity этим форматом не исполняются.

### 4.2 PancakeSwap StableSwap — `pancakeswap-stableswap-arbitrum@arbitrum` (T433-064)

dex.kind `pancake_stableswap`, нужна dex.factory. Официальная страница pancake-developer
docs/pages/contracts/stableswap/overview.md L9-L12 даёт фабрику только для BNB Smart Chain; адреса Arbitrum в
официальных источниках этой проверки нет. Исходник развёртывания не сверен (T448-10).

**Решение 451 (проверка 20.11.2026).** Что найдено:
- StableSwap на Arbitrum есть: @pancakeswap/stable-swap-sdk 2.0.16 (npm, sha256 tgz 6f210b2e…5faa; src/constants/pools/
  pools.ts — STABLE_SUPPORTED_CHAIN_IDS включает ARBITRUM_ONE), pancakeswap/pancakeswap-ai f8d2f9d
  packages/plugins/pancakeswap-driver/skills/liquidity-planner/SKILL.md L71, L540 («StableSwap (BSC, Ethereum and
  Arbitrum)»).
- Список пулов SDK берёт с API `https://configs.pancakeswap.com/api/data/cached/stableswaps?chainId=42161`
  (src/config/endpoint.ts, src/constants/pools/index.ts) — из песочницы закрыт (прокси 403, WebFetch не разрешён).
- Адреса фабрики нет: @pancakeswap/smart-router 7.8.1 (sha256 tgz 24ad6ab1…c71a) — STABLE_SWAP_INFO_ADDRESS
  [ARBITRUM_ONE] = "" (dist/chunk-3T32IMO3.mjs); SmartRouter Arbitrum `0x32226588378236Fd0c7c4053999F88aC0e5cAc77`
  (Sourcify 42161 match, contracts/SmartRouter.sol, solc 0.7.6) — constructorArguments: _factoryV2 0x02a8…749e,
  _deployer 0x41ff…71c9, _factoryV3 0x0bfb…1865, _positionManager 0x46a1…4364, **_stableFactory = 0, _stableInfo = 0**,
  WETH9 0x82af…bab1 (порядок — swapRouter02Abi конструктора в smart-router dist/evm.mjs L950-L958); v3 Universal Router
  `0xFE65…9912` (Sourcify) — RouterParameters (contracts/base/RouterImmutables.sol) stableFactory = 0, stableInfo = 0
  (слова конструктора по выдаче Sourcify; сверить своим узлом: SmartRouter.stableSwapFactory()).
Итог: официального адреса фабрики StableSwap Arbitrum в прочитанных источниках нет; API конфигов не прочитан.
Вопрос Тиграну (T448-10): получить ответ API конфигов со своей машины (stableSwapAddress, lpAddress, infoStableSwapAddress
пулов chainId=42161); без адреса фабрики вид pancake_stableswap не подключается (families.rs: нужна dex.factory).

**Решение 471 (20.11.2026) — подтверждено.** Официальный адрес фабрики есть: pancakeswap/infinity-universal-router
`1b6d479` script/deployParameters/mainnet/DeployArbitrum.s.sol L30-L31 (stableFactory, stableInfo; добавлены коммитом
8b18bad «feat: update stable swap impl (#46)», 07.09.2026 — после SmartRouter / v3 UR с нулями выше) и тест
test/stableSwap/StableSwapArb.t.sol L27-L28 (форк Arbitrum, блок 348588274; getPairInfo(PENDLE, mPENDLE), пул
0x73ed…6CE0 — L56). Пулы — ответ API конфигов `configs.pancakeswap.com/api/data/cached/stableswaps?chainId=42161`
(прочитан 20.11, тот же, что в отчёте координатора): mBTC-WBTC `0xE80bD6fE6CB209E5546153AF19F151a3e651FA57` (fee 0,02 %),
DLP-mDLP `0xd0f0be815a76eFE677c92b07b39a5e972BAf22bD` (0,25 %), PENDLE-mPENDLE `0x73ed25e04Aa673ddf7411441098fC5ae19976CE0`
(0,25 %); info `0x58B2F00f74a1877510Ec37b22f116Bf5D63Ab1b0`.

Sourcify 42161 (через WebFetch): фабрика — exact_match contracts/PancakeStableSwapFactory.sol (solc 0.8.10, блок
169319653): getPairInfo / getThreePoolPairInfo (те же структуры, что IPancakeStableFactory бота), pairLength,
swapPairContract(uint256), событие NewStableSwapPair(address indexed, address, address, address, address); info —
exact_match PancakeStableSwapTwoPoolInfo; три пула — exact_match contracts/PancakeStableSwapTwoPool.sol (solc 0.8.10, runs
100, keccak исходника 0x31235deb…3e76), CBOR метаданных в коде `…12201e3d34d8dc76b32f3f336a45636f73765a13007ed41ad27fa869d83470c6b595…0033`.
То же CBOR — в коде пулов фабрики BSC (Sourcify 56 onchainBytecode: mDLP-DLP 0x25d0eD3b…67e2, USDT-USD1 0x7c762fa6…ae1e;
их Sourcify-исходник — переименованный форк Arbswap, совпадение partial) и во вложенном коде пула в официальном
pancakeswap/infinity-periphery 56a7a4f test/bin/pancakeStableSwapTwoPoolDeployer.bytecode. Хеш метаданных покрывает
keccak исходников и настройки компиляции — пулы Arbitrum собраны из того же исходника, что пулы фабрики BSC, с которыми
работает вид `pancake_stableswap`: математика (get_D, get_y, exchange без A_PRECISION), геттеры, события, вызов
exchange(uint256,uint256,uint256,uint256) — те же. Исполнение — шаг STABLE_U256 (9) ArbExecutor (есть во всех версиях,
новый шаг не нужен).

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `pancake_stableswap` | вид BSC, решение 122 F, 3 |
| dex.factory | `0x5D5fBB19572c4A89846198c3DBEdB2B6eF58a77a` | infinity-universal-router DeployArbitrum.s.sol L30; Sourcify exact_match |
| dex.multi_pair (необяз.) | решение Тиграна | три пула API — двухмонетные (PancakeStableSwapTwoPool, Sourcify); остальные пулы реестра покажет запись (swapPairContract) |
| dex.pool_enabled | да — после записи tools/arbitrum_record/pancake_stable.py и снятия #[ignore] с tests/arbitrum_pancake_stable_live.rs | решение 471 (T471-01) |

dex.stable_pools не нужна (пулы первого поколения — только BSC). Оговорка: формулы get_dy / exchange сверены с
исходником Sourcify пересказом WebFetch (официальный GitHub pancake-smart-contracts из песочницы недоступен) —
окончательная проверка — запись своего узла (T471-01, T471-03).

### 4.3 KyberSwap Elastic — `kyberswap_elastic_arbitrum@arbitrum` (T433-006)

Официальный репозиторий KyberNetwork/ks-elastic-sc 4ab08c0a README.md L6-L17 — «Deployed contracts for KyberSwap
Elastic v1» (в т.ч. Arbitrum): Factory `0x5F1dddbf348aC2fbe22a163e30F99F9ECE3DD50a`, Router
`0xC1e7dFE73E1598E3910EF4C7845B68A9Ab6F4c83`, QuoterV2 `0x0D125c15D54cA1F8a813C74A81aEe34ebB508C1f`, TicksFeesReader
`0x165c68077ac06c83800d19200e6E2B08D02dE75D`. Sourcify 42161: все четыре — full match, solc 0.8.9; у фабрики
getPool(address, address, uint24), PoolCreated(token0, token1, swapFeeUnits, tickDistance, pool), getPoolState → (sqrtP,
currentTick, nearestCurrentTick, locked), getLiquidityState → (baseL, reinvestL, reinvestLLast) — как в abi_elastic.rs.
Почему не подтверждено: вид сделан по коду HEAD 4ab08c0 («KyberSwap Elastic v2», README L1), развёрнуто — v1; математика
обмена v1 и v2 не сравнивалась. Страница адресов Elastic на docs.kyberswap.com больше не открывается (страница «не
найдена», в sitemap.md нет Elastic). Задача T448-06.

**Решение 451 — сравнение v1 (Sourcify 42161, исходник фабрики 0x5F1d…D50a: Pool.sol, PoolStorage.sol, PoolTicksState.sol,
libraries/*) с видом (ks-elastic-sc 4ab08c0, первый коммит v2 0e7713a).** Отличие в математике обмена одно —
SwapMath.computeSwapStep: v1 `(isExactInput && usedAmount >= specifiedAmount)`, v2 `>` (4ab08c0 SwapMath.sol L60; в
0e7713a ещё `>=`). Совпадают: calcReachAmount, estimateIncrementalLiquidity, calcIncrementalLiquidity, calcFinalPrice,
calcReturnedAmount, QuadMath (getSmallerRootOfQuadEqn, sqrt), FullMath.mulDivCeiling, MAX_TICK_DISTANCE = 480, цикл
Pool.swap (tempNextTick, targetSqrtP, liquidity = baseL + reinvestL, пересечение тика), _getInitialSwapData,
_updateLiquidityAndCrossTick, раскладка PoolStorage (ticks 0, initializedTicks 1, positions 2, poolData 3…), события
Swap/Mint/Burn/BurnRTokens, getPoolState/getLiquidityState/ticks/initializedTicks, ISwapCallback.swapCallback, QuoterV2
`0x0D12…8C1f` (QuoteExactInputSingleParams / QuoteOutput — как IElasticQuoterV2). Прочие отличия v1 на расчёт обмена не
влияют: нет startSqrtP (тик после неполного шага пересчитывается всегда — наш цикл тик после останова не выдаёт),
нет PoolOracle, MIN_LIQUIDITY 100000. TicksFeesReader v1 `0x165c…E75D`: getTicksInRange(length = 0) считает длину массива
иначе — `(MAX_TICK − startTick) / tickDistance` (+1 при startTick 0 / MAX_TICK), у v2 — по MIN_TICK отдельной формулой.
Сделано: вариант вида **`kyber_elastic_v1`** (pools/family_variant.rs, math/swap_elastic_step.rs compute_swap_step_rule).

**Решение 462 (запись своего узла 20.11.2026, блок 525984988) — таблица исправлена.** У всех 20 пулов GeckoTerminal
`kyberswap_elastic_arbitrum` factory() = `0xC7a590291e07B9fe9E64b86c58fD8fC764308C4A` — фабрика **Elastic v2**
(docs.kyberswap.com reference/legacy/kyberswap-elastic/contracts/elastic-contract-addresses: Factory 0xC7a5…8C4A, Router
0xF9c2…eAb4, QuoterV2 0x4d47…7856, TicksFeesReader 0x8Fd8…DbB3 — «13 сетей, в т.ч. Arbitrum»; та же фабрика на BSC —
SwapMath v2, решение 451). Фабрика v1 0x5F1d…D50a — «Elastic Legacy» (docs.kyberswap.com reference/legacy/elastic-legacy/
elastic-contract-addresses, Arbitrum). С прежними настройками (v1) бот пулы индексатора не взял бы: проверка пула —
getPool фабрики dex.factory = адрес пула (pools/verify_calls.rs), а getPool v1 для этих пар — 0 у 14 и другой адрес у 6.
Для id индексатора `kyberswap_elastic_arbitrum` — вид `kyber_elastic` (v2) и адреса v2:

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `kyber_elastic` | решение 462 (factory() пулов GeckoTerminal = 0xC7a5…8C4A) |
| dex.factory | `0xC7a590291e07B9fe9E64b86c58fD8fC764308C4A` | docs.kyberswap.com Elastic Contract Addresses (Arbitrum) |
| dex.router | `0xF9c2b5746c946EF883ab2660BbbB1f10A5bdeAb4` | то же |
| dex.quoter | `0x4d47fd5a29904Dae0Ef51b1c450C9750F15D7856` | то же |
| dex.tick_reader | `0x8Fd8Cb948965d9305999D767A02bf79833EADbB3` | то же |
| dex.pool_enabled | да — решает Тигран | — |

Оговорки решения 462: (а) код фабрики v2 на Arbitrum с BSC (где SwapMath v2 сверен по Sourcify 56) не сравнивался —
сверка расчёта вида kyber_elastic с QuoterV2 v2 — по повторной записи (pools_v2.json, kyber_elastic_v1.py); (б) пулы
**v1 (Legacy) на Arbitrum есть**: getPool фабрики v1 для 6 пар пулов GeckoTerminal вернул ненулевой адрес; квотер v1
по ним отвечал, у 2 — откат «ERC20: transfer amount exceeds balance» на крупных суммах (в пуле нет столько монеты).
В GeckoTerminal их нет; подключение v1 отдельным DEX (вид `kyber_elastic_v1`, настройки v1 ниже, поиск по фабрике) —
задача T462-01. Прежние значения v1 (для неё): dex.factory `0x5F1dddbf348aC2fbe22a163e30F99F9ECE3DD50a`, dex.router
`0xC1e7dFE73E1598E3910EF4C7845B68A9Ab6F4c83`, dex.quoter `0x0D125c15D54cA1F8a813C74A81aEe34ebB508C1f`, dex.tick_reader
`0x165c68077ac06c83800d19200e6E2B08D02dE75D` (ks-elastic-sc README.md L6-L17, Sourcify full match). (в) getTicksInRange
(pool, MIN_TICK, 0) у пулов с tickDistance 8 и 10 — «out of gas» на узле Тиграна (4 пула из 20) — T451-03.

Оговорки: (1) запись своего узла (tools/arbitrum_record/kyber_elastic_v1.py) и тест tests/arbitrum_kyber_elastic_v1_live.rs —
наш расчёт = QuoterV2; (2) getTicksInRange(pool, MIN_TICK, 0) выделяет массив на все возможные тики: у пула с
tickDistance 1 это ≈1,77 млн слов (расчёт по TicksFeesReader.sol); уложится ли такой вызов в предел газа eth_call узла —
покажет запись (скрипт пишет ответ или ошибку; относится и к BSC, вид не менялся); (3) вид исполнения не имеет (tradable = false, как у
kyber_elastic) — только сигнал; (4) включать ли Elastic — решает Тигран (вопрос T448-06; страницы Elastic в документации
docs.kyberswap.com нет — решение 448).

### 4.4 Aero Slipstream — `aero-slipstream-arbitrum@arbitrum` (T433-083)

dex.kind `slipstream` требует dex.factory, dex.quoter (+ dex.cl_tick_spacings для поиска). В официальных репозиториях
aerodrome-finance/slipstream (f8717faa) и velodrome-finance/slipstream (193a6b85) развёртываний Arbitrum нет
(script/constants/output: только Optimism и Base). Адресов из официального источника нет, ABI не сверен (T448-09).

**Решение 451.** Aero (слияние Aerodrome и Velodrome, запуск 21.10.2026, в т.ч. Arbitrum — aero.xyz/aero-upgrade;
организация GitHub со страницы — Dromos-Labs). Официальный исходник и адреса: **Dromos-Labs/metadex-slipstream-public**
`f99f209` — VERSIONS: версия 1.1.0, коммит `cf1ae46f` («export deployed Slipstream V3 source»), развёртывание arbitrum —
deployment-addresses/cl-arbitrum.json: clFactory `0x88a60ee77392577c355C0acb2A8d476D5a4EC03a`, clPoolImplementation
`0x1642634C8CB1C9f1B84c9a1a08534F8c3F4E89f8`, swapRouter `0x9Ee35Bf1bd69a03c6F0393582030fCe8Bb93D418`,
nftPositionManager `0x4857DB576eE0e45F10525eC59527BfD10beeC60b`, dynamicSwapFeeHook `0xC0ed888AfE87ed1AcF01D9f19bB850159e3ce434`,
clMevTaxModule `0xce015007D03f3E3964938f11c29F24bDB0b945aB`, metaquoter `0x1dDfeC5058180C207F55BB77D95AcDd0d8227868`
(QuoterV2 в файле нет); крючок — Dromos-Labs/metadex-public `2ce1816` V3/src/hooks/dynamic/DynamicSwapFeeHook.sol,
ArbDynamicSwapFeeHook.sol (VERSIONS 1.1.0, коммит 79c8d5b6). Лицензия исходников — Dromos Restricted Use License 1.0.
Сверка с видом slipstream: совпадают slot0 (6 полей, CLPool.sol L55-L71), ticks() (Tick.Info 10 полей, Tick.sol
L17-L44), getPool(a, b, int24) и PoolCreated (ICLFactory.sol L103, L215), Swap (ICLPoolEvents.sol L72-L80), цикл обмена V3
(CLPool.sol L567-L670). **Не совпадает комиссия:** state.fee = крючок beforeSwap (CLPool.sol L543-L556; SwapHookLib.sol
beforeSwap — крючок или tickSpacingToFee), у DynamicSwapFeeHook она зависит от блока (первый обмен в блоке задаёт
комиссию блока по TWAP-тику, blockFee[pool][номер блока Arbitrum]), от вызывающего (скидка DiscountRegistry), плюс MEV-налог
mevTaxModule.mevTax(); после цикла afterSwap может добавить комиссию к amountCalculated (SwapHookLib.sol afterSwap).
fee() пула — «legacy»-представление с пустыми параметрами (CLPool.sol L189-L195), не комиссия конкретного обмена.
Итог: **нужен код — новое семейство «Slipstream V3 (Aero)»** (комиссия крючка, состояние крючка и модуля MEV, квотер
Metaquoter), вид slipstream с dex.factory = clFactory котировал бы неверно. Задача T448-09.

**Решение 470.** Сделан вариант `slipstream_aero` вида slipstream (pools/aero_cl.rs): CLPool и шаг V3 те же, комиссия —
fee() пула каждым блоком, крючок пула = dex.cl_swap_hook `0xC0ed888AfE87ed1AcF01D9f19bB850159e3ce434`, MEV-налог модуля
крючка 0xce01…45aB (множитель 0 по конструктору) — pools/aero_mev.rs. Настройки: dex.kind `slipstream_aero`, dex.factory
`0x88a60ee77392577c355C0acb2A8d476D5a4EC03a`, dex.cl_swap_hook, dex.quoter_virtual = да (docs/FIRST_RUN.md). Aero Basic —
вид `aero_basic` (два ключа по фабрикам volatile/stable, pools-arbitrum.json). Вопросы — TASKS T470-01…05.

### 4.5 Saddle — `saddle-finance@arbitrum` (T433-087)

dex.kind `saddle_stableswap`, dex.stable_pools — плоские пулы saddle-contract 2cfdd055 deployments/arbitrum_mainnet:
SaddleArbUSDPool `0xBea9F78090bDB9e662d8CB301A00ad09A5b756e9`, SaddleArbUSDPoolV2 `0xfeEa4D1BacB0519E8f952460A70719944fe56Ee0`,
SaddleFRAXBPPool `0x401AFbc31ad2A3Bc0eD8960d63eFcDEA749b4849`, CommunityfUSDCPool `0x773f9144969FA19CdB4cAE1ef19D7A381f5F6922`
(мета-пулы MetaSwap — другой контракт, не брать). В ABI всех четырёх есть getToken, getTokenBalance, getAPrecise,
swapStorage, calculateSwap, swap, paused (как в виде). Почему не подтверждено: вид сделан по Nerve (nerve-finance/contracts
bda7578, families.rs Proto::SaddleStable); у Saddle V2-пулов библиотеки SwapUtils + AmplificationUtils другой версии —
математика не сравнивалась (T448-07). Пулы — только списком (решение 292), индексатор их не отдаёт.

**Решение 451.** Пулы deployments/arbitrum_mainnet связаны с библиотеками SwapUtils `0xcF70E2F3567ba396F3dd04822F78Ecd70Ba46894`
и AmplificationUtils `0x4f6A43Ad7cba042606dECaCA730d4CE0A57ac62e` (solcInputs/83663b3e…; тексты SwapUtils.sol,
AmplificationUtils.sol, MathUtils.sol = contracts/*.sol коммита 2cfdd055). Математика совпадает с Nerve: getD L307-L357,
getY L428-L480, _calculateSwap L519-L540 (dy − dyFee)/multiplier, MAX_LOOP_LIMIT 256 (L124), A_PRECISION 100
(AmplificationUtils.sol L25), _getAPrecise (рампа, L60-L88), within1. Отличия ABI (исправлены в виде saddle_stableswap,
поведение на BSC/Nerve то же): swapStorage() — 7 полей, а не 10 (ABI deployments/arbitrum_mainnet/*.json; разбор по длине
ответа — abi_saddle::swap_fee), событие FlashLoan у SwapFlashLoan (меняет balances, SwapFlashLoan.sol L98-L141) —
перечитать пул. Swap.sol: только `payable` (c686…/e454… против 83663b…), PermissionlessSwap — свой withdrawAdminFees.
Настройки: dex.kind `saddle_stableswap`, dex.stable_pools — четыре пула выше. Оговорка — запись tools/arbitrum_record/saddle.py
(тест tests/arbitrum_saddle_live.rs: 7 слов swapStorage, наш выход = calculateSwap). Шаг исполнителя — ExecKind::Saddle
(swap(uint8,uint8,uint256,uint256,uint256) — тот же; у Saddle swap дополнительно `dx <= balanceOf(msg.sender)` и вход по
разнице баланса, SwapUtils.sol L672-L691).

### 4.6 WOOFi — `woofi-swap@arbitrum` (T433-095)

dex.kind `woofi_v2`; dex.pmm_pool `0x5520385bFcf07Ec87C4c53A7d8d65595Dff69FA4` (WooPPV2.2) и dex.oracle
`0xCf4EA1688bc23DD93D933edA535F8B72FC8934Ec` (WooracleV2_2_1) — woonetwork/docs 9bcc162d references/readme/arbitrum-one.md
L5. Тот же адрес WooPPV2.2, что на BSC (bnb-smart-chain.md). Почему не подтверждено: (1) оракул Arbitrum — WooracleV2_2_1,
вид читает state() по IWooracleV2_2 (abi_woo.rs:11-14), в WooPoolV2 f73a0f64 файла WooracleV2_2_1 нет — интерфейс не
сверен; (2) dex.pool_implementation — адрес реализации из слота EIP-1967 прокси читается только своим узлом (arbiscan и RPC
из песочницы закрыты). Задача T448-08. Пулы — поиском по фабрике (Q::Woo) и dex.multi_pair.

**Решение 451.** (1) Оракул `0xCf4E…34Ec`: Sourcify 42161 exact match — контракт **WooracleV2_2**
(contracts/wooracle/WooracleV2_2.sol, solc 0.8.14; та же раскладка, что woonetwork/WooPoolV2 f73a0f64
contracts/wooracle/WooracleV2_2.sol: TokenInfo, CLOracle, PriceRange, state(address) L325, price(address) L272);
State {uint128 price; uint64 spread; uint64 coeff; bool woFeasible} — IWooracleV2_2.sol L40-L45 = abi_woo::IWooracle;
документация woonetwork/docs resources/on-chain-price-feeds.md («Wooracle v2.2.1», Arbitrum — этот адрес, state()) —
чтение вида подходит, код не менялся. (2) Прокси `0x5520…9FA4`: Sourcify 42161 exact match TransparentUpgradeableProxy
(блок 317548902), proxyResolution → реализация `0x7b5fDb8C89A616d319202704B0eA18b168654281` — тот же адрес, что
dex.pool_implementation на BSC (docs/OWN_NODE_SWITCH.md); исходник реализации на Sourcify не найден (как на BSC —
решение 122 F, 3: своей математики нет, котировка — квотером контракта). Настройки: dex.kind `woofi_v2`, dex.pmm_pool
`0x5520385bFcf07Ec87C4c53A7d8d65595Dff69FA4`, dex.oracle — **см. решение 462 ниже** (было 0xCf4E…34Ec),
dex.pool_implementation `0x7b5fDb8C89A616d319202704B0eA18b168654281`; у площадки index.factory_scan = да. Оговорка —
слот EIP-1967 и селекторы в коде реализации своим узлом (tools/arbitrum_record/woofi.py, tests/arbitrum_woofi_live.rs);
вид при другом адресе в слоте пары не берёт (verify_woo.rs).

**Решение 462 (запись своего узла 20.11.2026, блок 525984999).** WooPP.wooracle() =
`0xf9b0c8ee13ae2fc0665764ecbdb417685dea8081`, а не адрес документации 0xCf4E…34Ec (woonetwork/docs arbitrum-one.md L5 и
resources/on-chain-price-feeds.md — по-прежнему 0xCf4E…34Ec). Бот сверяет wooracle() пула с dex.oracle и при
расхождении пары не берёт (verify_woo.rs L38-L42, «оракул WooPPV2 … ≠ dex.oracle»), и state(монета) спрашивает у
dex.oracle (load_woo.rs, factory_ask.rs) — значит **dex.oracle = `0xf9b0c8ee13ae2fc0665764ecbdb417685dea8081`** (оракул,
которым пользуется пул). Оговорка: на Sourcify 42161 этот адрес не нашёлся (запрос v2/contract — ошибка клиента; для
0xCf4E…34Ec тот же запрос — exact match), в документации его нет; разбирается ли его state() ABI вида — покажет повтор
записи woofi.py (state по базам у оракула с цепи и у оракула документации, наличие селектора state в коде). Не разберётся —
пары не берутся (verify_woo.rs), торговли вслепую нет. Котируемая монета пула quoteToken() = USDC
`0xaf88d065e77c8cc2239327c5edb3a432268e5831`; реализация в слоте EIP-1967 = 0x7b5f…4281 — совпала.

### 4.7 Zyberswap V3 — `zyberswap-v3@arbitrum` (T433-104, решение 487)

Id — предложение, решает Тигран («Добавить DEX», решение 128): у GeckoTerminal пулов Zyberswap V3 нет (`zyberswap` —
пулы фабрики V2, src-ext dex49/1.md строка 104) — пулы только поиском по фабрике (у площадки arb_dex index.factory_scan =
да; вид Algebra — Q::Algebra, poolByPair, pools/factory_calls.rs).

**Сверка кода с THENA Fusion (Sourcify v2, 20.11.2026, файлы по имени, построчно).** THENA: фабрика 56
`0x306F06C147f064A010530292A1EB6737c3e378e4` + деплоер 56 `0xc89F69Baa3ff17a842AB2DE89E5Fc8a8e2cc7358`; Zyberswap: фабрика
42161 `0x9c2abd632771b433e5e7507bcaa41ca3b25d8544` + деплоер 42161 `0x24e85f5f94c6017d2d87b434394e87df4e4d56e3`. Все четыре —
match, solc 0.7.6+commit.7338295f, optimizer runs 0. Наборы файлов одни (35 имён). **Совпадают дословно 28:**
AlgebraPoolDeployer, TickTable, TickManager, PriceMovementMath, TokenDeltaMath, TickMath, LiquidityMath, FullMath,
LowGasSafeMath, SafeCast, Sqrt, TransferHelper, PoolImmutables, **DataStorageOperator, DataStorage, AdaptiveFee**,
IDataStorageOperator, IAlgebraPool, IAlgebraPoolActions, IAlgebraPoolDerivedState, IAlgebraPoolImmutables, IAlgebraFactory,
IAlgebraPoolDeployer, IAlgebraVirtualPool, IAlgebraSwapCallback, IAlgebraMintCallback, IAlgebraFlashCallback,
IERC20Minimal. **Отличаются 7, только комиссией сообщества и хешем кода:** Constants.sol MAX_COMMUNITY_FEE (THENA uint16
1000, Zyberswap uint8 250); PoolState.sol / IAlgebraPoolState.sol — communityFeeToken0/1 uint16 против uint8 (globalState —
те же 7 полей; uint8 в слове ABI разбирается и как uint16); IAlgebraPoolPermissionedActions.sol и AlgebraPool.sol
setCommunityFee(uint16|uint8), IAlgebraPoolEvents.sol CommunityFee(uint16|uint8) (бот это событие не слушает);
AlgebraPool.sol у THENA ещё строки 68-69 — initialize ставит комиссию сообщества = MAX (у Zyberswap — нет);
AlgebraFactory.sol — только POOL_INIT_CODE_HASH (THENA 0xd613…2736, Zyberswap 0x6ec6…94a4). Цикл обмена
(_calculateSwapAndLock), сжатый битмап (TickTable, Constants.TICK_SPACING = 60), запись точки оракула и комиссия
следующего блока (DataStorageOperator.getFee → AdaptiveFee, DataStorage) — один код. Значит, вид `thena_fusion` (решение
463: сжатый битмап, fusion_fee.rs / fee_algebra_v1.rs) подходит без изменения кода; исполнение — шаг ALGEBRA исполнителя
(swap и algebraSwapCallback — IAlgebraPoolActions / IAlgebraSwapCallback совпадают).

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `thena_fusion` | сверка выше (решение 487) |
| dex.factory | `0x9c2abd632771b433e5e7507bcaa41ca3b25d8544` | **адрес из адаптера DefiLlama, код подтверждён Sourcify; принято координатором по правилу Тиграна 20.11 (взрослые продовые решения без вопросов); включает DEX Тигран после записи** (официального источника проекта нет): адаптер DefiLlama (registries/uniswapV3.js, isAlgebra; src-ext dex49/1.md стр. 104) + Sourcify 42161 match AlgebraFactory; сайт и документация Zyberswap — deadUrl (DefiLlama) |
| dex.quoter_virtual | да | официального квотера не найдено (dex49/1.md); сверка — обмен самого пула (VirtualQuoter) |
| dex.pool_enabled | решает Тигран — после записи (T487-01) | — |

У площадки arb_dex для вида нужны dex.fusion_fee_horizon_s и dex.fusion_oracle_chunk (решение 463; совет — docs/FIRST_RUN.md,
«Zyberswap V3»). **Статус (решение 487):** адрес из адаптера DefiLlama, код подтверждён Sourcify; принято координатором по правилу
Тиграна 20.11 (взрослые продовые решения без вопросов); включает DEX Тигран после записи — источник помечен в таблице. Состояние пулов, feeConfig() оператора и комиссия следующего блока на
Arbitrum своим узлом — запись tools/arbitrum_record/zyberswap_v3.py (T487-01); dex.pool_enabled — Тигран после неё.

## 5. Что не делалось

- Значения on-chain (eth_call, слоты) — не читались: узла Arbitrum из песочницы нет. Всё, что ими проверяется, — в
  задачах T448-*.
- Настройки площадки arb_dex (область V) — вне этой задачи.
- dex.pool_enabled ни у одной DEX не ставился — настройки задаёт Тигран в интерфейсе (CLAUDE.md, «Стек»).

## 6. KyberSwap Elastic Legacy (v1) — `kyberswap_elastic_legacy_arbitrum@arbitrum` (T462-01, решение 475)

Id — предложение, решает Тигран (T475-03). Пулы фабрики Elastic v1 есть на Arbitrum (решение 462: getPool фабрики v1
для 6 пар пулов GeckoTerminal — ненулевой адрес), у GeckoTerminal их нет (там — v2 `kyberswap_elastic_arbitrum`,
factory() = 0xC7a5…8C4A). Поэтому отдельный DEX с поиском по фабрике. Перечисления пулов у фабрики нет (Factory.sol: только
mapping getPool, ks-elastic-sc 4ab08c0a L44; фабрика v1 — Sourcify 42161, тот же реестр, в обе стороны) — поиск
getPool(монета, встречный, swapFeeUnits) по уровням dex.v3_fee_tiers (pools/factory_calls.rs, решение 475; селектор тот
же, что у V3). Пул проверяется как у kyber_elastic (getPool фабрики dex.factory = пул, pools/verify_calls.rs).

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `kyber_elastic_v1` | решение 451 (правило шага SwapMath v1) |
| dex.factory | `0x5F1dddbf348aC2fbe22a163e30F99F9ECE3DD50a` | ks-elastic-sc 4ab08c0a README.md L6-L17; docs.kyberswap.com reference/legacy/elastic-legacy/elastic-contract-addresses (Arbitrum); Sourcify 42161 full match |
| dex.router | `0xC1e7dFE73E1598E3910EF4C7845B68A9Ab6F4c83` | то же |
| dex.quoter | `0x0D125c15D54cA1F8a813C74A81aEe34ebB508C1f` | то же |
| dex.tick_reader | `0x165c68077ac06c83800d19200e6E2B08D02dE75D` | то же |
| dex.v3_fee_tiers | `8, 10, 40, 300, 1000` | конструктор фабрики v1 (Sourcify 42161 0x5F1d…D50a: feeAmountTickDistance[8] = 1, [10] = 1, [40] = 8, [300] = 60, [1000] = 200); с цепи — fees.json записи |
| dex.elastic_ticks_chunk | `1000` | решение 475, docs/FIRST_RUN.md (газ части) |
| dex.pool_enabled | да — решает Тигран | — |

У площадки arb_dex — index.factory_scan = да. Оговорки: (1) уровни, включённые позже enableSwapFee, видны только
событием SwapFeeEnabled — kyber_elastic_legacy.py пишет события фабрики окном 2 000 000 блоков (всей истории нет —
решение 460); (2) сверка расчёта v1 с QuoterV2 v1 и тиков частями — tests/arbitrum_kyber_elastic_legacy_live.rs после
записи (T475-01); (3) исполнения у вида нет (tradable = false) — только сигнал, исполнитель не менялся. У
`kyberswap_elastic_arbitrum@arbitrum` (v2, §4.3) тоже нужна dex.elastic_ticks_chunk (решение 475).

## 7. Форки поддержанных видов — решение 482 (20.11.2026, ветка t251/arb-dex-forks-config)

Код не менялся: каждый DEX ниже — существующий вид, сверенный по исходнику Sourcify (sourcify.dev/server/v2/contract/
42161/<адрес>?fields=sources,compilation, браузер, 20.11.2026) и по коду бота (pools/families.rs spec / required,
exec/fork_swap.rs, contracts/ArbExecutor.sol). Факты сверки — docs/DECISIONS.md, решение 482. Запись своего узла —
tools/arbitrum_record/forks_482.py (шаг `forks_482`) и saddle.py (шаг `zyber_stable`), тест
tests/arbitrum_forks_482_live.rs (#[ignore] до записи, T482-01). dex.pool_enabled ставит Тигран — после записи и теста.
Id без строки GeckoTerminal — предложение (решает Тигран); пулы таких DEX — поиск по фабрике (index.factory_scan площадки
arb_dex = да: V2 — getPair, V3 — getPool по dex.v3_fee_tiers; pools/factory_calls.rs) или dex.stable_pools.
Адрес «(DefiLlama)» — из адаптера DefiLlama-Adapters (не официальный источник DEX: сайт DEX мёртв, docs нет).
**Основание (решение координатора по 482, Тигран: «взрослые продовые решения»):** адрес из адаптера DefiLlama при коде,
подтверждённом Sourcify (exact_match / match) и сверенном с видом бота, — принимается как источник адреса
(«адаптер DefiLlama + код Sourcify»): Swapsicle V1, Arbitrum Exchange V2 / V3, ZyberSwap Stableswap, Swapline V1.

### 7.1 Joe DEX / LFJ V1 — `joe-dex@arbitrum` (T433-090), вид `v2_fork`

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `v2_fork` | JoeFactory (Sourcify exact_match, solc 0.6.12): JoePair.swap — `balance0.mul(1000).sub(amount0In.mul(3))` (0,3 %, как UniswapV2Pair); Swap / Sync(uint112, uint112) / PairCreated(token0, token1, pair, uint256), swap(uint256, uint256, address, bytes) — ABI Uniswap V2 |
| dex.factory | `0xaE4EC9901c3076D0DdBe76A520F9E90a6227aCB7` | developers.lfj.gg/deployment-addresses/arbitrum (Factory V1) |
| dex.router | `0xbeE5c10Cf6E4F68f831E11C1D9E59B43560B3642` | там же (Router V1); Sourcify exact_match JoeRouter02 |
| dex.v2_fee_source / dex.v2_fee_pct | `fixed` / `0.3` | JoePair (выше) |
| dex.pool_enabled | да — решает Тигран (после T482-01) | — |

Роутер: бот зовёт у роутера V2 только getAmountsOut, swapExactTokensForTokensSupportingFeeOnTransferTokens (exec/fork_swap.rs,
node/abi_dex.rs IV2Router) и WETH() (pools/mids.rs router_weths). Первые два у JoeRouter02 есть (Sourcify: function
getAmountsOut, function swapExactTokensForTokensSupportingFeeOnTransferTokens); WETH() нет — есть WAVAX(). Отказ WETH()
бот терпит (решение 205, pools/mids.rs L146-L180: «WETH() роутера не прочитан … обёртка берётся из dex.native_wrapped»,
уровень Info при заданной dex.native_wrapped) — dex.native_wrapped площадки arb_dex должна быть задана (WETH Arbitrum,
§0). Функций …AVAX… бот не вызывает.

### 7.2 Swapsicle V1 — `swapsicle-v1@arbitrum` (T433-097), вид `v2_fork_executor`

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `v2_fork_executor` | SicleFactory (Sourcify exact_match, solc 0.6.12): SiclePair.swap `mul(1000).sub(amount0In.mul(3))` = 0,3 %; события и swap — ABI Uniswap V2; _mintFee с feeToStake — только протокольная доля (на обмен не влияет). Роутер Arbitrum не найден — исполнение шагом V2 исполнителя прямо в паре (data пусто — обратного вызова нет, ArbExecutor.sol L385) |
| dex.factory | `0x2f0c7c98462651bb2102f6cd05acdad333e031b0` | (DefiLlama) projects/swapsicle; официального источника нет |
| dex.v2_fee_source / dex.v2_fee_pct | `fixed` / `0.3` | SiclePair (выше) |
| dex.pool_enabled | да — решает Тигран (после T482-01) | — |

### 7.3 ZyberSwap Stableswap — `zyberswap-stableswap@arbitrum` (T433-101), вид `saddle_stableswap`

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `saddle_stableswap` | пул — EIP-1167 клон цели 0x0c3c31363ba33e7dcbf1e49fa52d8a49c7f3dbd8 = Sourcify match «SwapFlashLoan» (29 файлов); сверка с saddle-contract 2cfdd055 (исследование 20.11, dex49/0.md): AmplificationUtils, MathUtils — те же; SwapUtils — отличия только WithdrawAdminFee и ветка первого вкладчика calculateTokenAmount (getD / getY / _calculateSwap / struct Swap — те же) |
| dex.stable_pools | `0x969f7699fbb9c79d8b61315630cdeed95977cfb8` | единственный пул SwapDeployer 0xc25e230afb1b67162350cd405add199a002c6abd (DefiLlama; Sourcify exact_match «SwapDeployer»): событие NewSwapPool, блок 59 965 888 |
| dex.pool_enabled | да — решает Тигран (после T482-01) | — |

### 7.4 Arbitrum Exchange V2 — `arbidex@arbitrum` (строка 26 таблицы 1 = T433-106), вид `v2_fork_executor`

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `v2_fork_executor` | ArbDexPair (Sourcify match, пара 0xc4e56bfe61a5259cbd5ad1b9c98c75a97c337b7b пула GeckoTerminal `arbidex`): `swapFee = 25`, проверка K `balance0.mul(10000).sub(amount0In.mul(_swapFee))`, сеттера swapFee нет; Swap / Sync(uint112, uint112) / swap(uint256, uint256, address, bytes) — ABI V2; обратный вызов arbdexCall — только при непустом data (шаг V2 исполнителя шлёт пустое). Роутер официально не найден |
| dex.factory | `0x1C6E968f2E6c9DEC61DB874E28589fd5CE3E1f2c` | (DefiLlama) projects/ArbitrumExchange; Sourcify match ArbDexFactory |
| dex.v2_fee_source / dex.v2_fee_pct | `fixed` / `0.25` | swapFee = 25 из 10000 (× 10000 — целое 25, как требует вид) |
| dex.pool_enabled | да — решает Тигран (после T482-01) | — |

### 7.5 Arbitrum Exchange V3 — `arbidex-v3@arbitrum` (строка 41 таблицы 1 = T433-111), вид `v3_fork`

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `v3_fork` | пулы GeckoTerminal `arbidex-v3` (20.11.2026: 0x837823ed246a7e34a59aa96701c6f2de9e96d592, 0x06537920bde4960713e220bd9cb4844a1461101c, 0x48d7e1a9d652ba5f5d80a8dc396df37993659f35 — пишет forks_482.py); 0x8378…d592 и 0x48d7…9f35 — Sourcify match «UniswapV3Pool» (solc 0.7.6): uniswapV3SwapCallback, SwapMath.computeSwapStep, slot0 с uint8 feeProtocol, Tick.Info — liquidityGross, liquidityNet первыми (TickLens Uniswap читает их); отличие от v3-core — только протокольная доля (defaultProtocolFees фабрики), на выход трейдера не влияет; фабрика swapFee не имеет (проба решения 274 пулы не отсечёт) |
| dex.factory | `0x855f2c70cf5cb1d56c15ed309a4dfefb88ed909e` | (DefiLlama) registries/uniswapV3.js «arbitrumexchange-v3»; Sourcify match UniswapV3Factory |
| dex.tick_lens | `0xbfd8137f7d1516D3ea5cA83523914859ec47F573` (TickLens Uniswap V3) | своего у DEX нет; TickLens читает только tickBitmap / ticks переданного пула (v3-periphery TickLens.sol) — совпадение с ticks(t) пула проверяет запись (T482-01) |
| dex.quoter_virtual | `да` | своего квотера нет (решение 186: обмен самого пула в eth_call) |
| dex.v3_fee_tiers | `80, 450, 2500, 10000` | конструктор фабрики (Sourcify): feeAmountTickSpacing[80] = 1, [450] = 10, [2500] = 60, [10000] = 200 |
| dex.pool_enabled | да — решает Тигран (после T482-01) | — |

### 7.6 Rubicon CLMM — `rubicon-clmm-arbitrum@arbitrum` (строка 82 таблицы 1 = T433-092), вид `v3_fork`

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `v3_fork` | RubiconV3Factory — Sourcify match «UniswapV3Factory» (114 файлов); пулы getPool фабрики 20.11 (пишет forks_482.py): WETH/USDC 0,05 % 0xee57310555a957cec1debb65b1e165d7c9ed700f — Sourcify match «UniswapV3Pool», WETH/USDC 0,3 % 0x31168cfc7ffe206ba651224b017170953c2ee1b8: uniswapV3SwapCallback, slot0 uint8 feeProtocol. POOL_INIT_CODE_HASH Rubicon ≠ Uniswap — бот адрес пула хешем не считает (проверка — getPool фабрики, pools/verify_calls.rs) |
| dex.factory | `0x045B7012CbD158C1b48874310F985Adb48aA62ba` | docs.rubicon.finance/developers/deployments (CLMM) |
| dex.tick_lens | `0xdf7e8987421F541C50f821f8Cf22A6bDA5e1E05b` | там же (TickLens); исходника в Sourcify нет (404), код есть (1385 байт) — совпадение с TickLens Uniswap и ticks(t) проверяет запись (T482-01). **Правило координатора:** не сошлось — dex.tick_lens = `0xbfd8137f7d1516D3ea5cA83523914859ec47F573` (TickLens Uniswap, верифицирован; читает переданный пул) |
| dex.quoter | `0x22066f5A85076630CF9DEEB0A12186b73CD3284C` (QuoterV2) | там же; Sourcify match QuoterV2 (POOL_INIT_CODE_HASH Rubicon) |
| dex.v3_fee_tiers | `100, 500, 3000, 10000` | конструктор фабрики (Sourcify): [500] = 10, [3000] = 60, [10000] = 200; уровень 100 включён позже: feeAmountTickSpacing(100) = 1 (tests/data/arbitrum_facts_2026-12-23, блок 536008692) |
| dex.pool_enabled | да — решает Тигран (после T482-01) | — |

GeckoTerminal `rubicon-clmm-arbitrum` 20.11.2026 пулов не отдал (пустой список) — пулы только поиском по фабрике.

### 7.7 Rubicon Aquila — `rubicon-aquila@arbitrum` (T433-092), вид `v2_fork`

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `v2_fork` | фабрика в Sourcify — нет (404); единственная пара фабрики (allPairs(0), allPairsLength = 1, 20.11) 0xf776a4bbf6482d610f28dec02c960309f5ee72a2 — Sourcify exact_match «AquilaPair»: `mul(1000).sub(amount0In.mul(3))` (0,3 %), Sync(uint112, uint112), swap(uint, uint, address, bytes), PairCreated(token0, token1, pair, uint); обратный вызов aquilaCall — только при непустом data |
| dex.factory | `0xEca3EA559b7566e610d113bbA8D1B15B085C9c68` | docs.rubicon.finance/developers/deployments (AquilaFactory) |
| dex.router | `0x9C42Fae9e3C63150BCBe4Aaba292681d5b0b0720` | там же (AquilaRouter); Sourcify exact_match: getAmountsOut, swapExactTokensForTokensSupportingFeeOnTransferTokens, WETH() есть |
| dex.v2_fee_source / dex.v2_fee_pct | `fixed` / `0.3` | AquilaPair (выше) |
| dex.pool_enabled | да — решает Тигран (после T482-01) | — |

### 7.8 Не подключены настройками (вид подходит, не хватает кода или адресов)

- **Swapline V1** и **Metric V1** — были здесь до доделки 482: источник пулов сделан кодом (§7.9, §7.10).
- **Omni Exchange Flux** (`omni-exchange-flux`, T433-133) — код Vault / CLPoolManager = PancakeSwap Infinity (dex49/3.md,
  Sourcify match, побайтно с BSC). Не подключено: вид `pancakeswap_infinity_cl` tradable и не форк — required() требует
  dex.universal_router, dex.universal_router_version, dex.permit2 и dex.quoter (families.rs L645-L651, L670-L672).
  Проверка по поручению координатора: шаг исполнителя INF_CL есть (exec_kind.rs: pancakeswap_infinity_cl → InfCl,
  Vault.lock → lockAcquired → CLPoolManager.swap, только исполнитель v3) — исполнить без Universal Router можно было бы,
  но (1) нет вида «Infinity CL только через исполнитель» (tradable = нет) — нужен вариант вида; (2) квотера нет:
  виртуальный квотер умеет только обмен самого пула с обратным вызовом (contracts/VirtualQuoter.sol: quoteExactIn,
  quoteMetric, quoteSmardex, quoteIzi; quote/virtual_quoter.rs supports — без InfinityCl), для пула внутри менеджера
  нужна новая функция VirtualQuoter (Vault.lock / lockAcquired) — правка контракта и пересборка (solc). CLQuoter
  PancakeSwap привязан к своему Vault — к Vault Omni не подходит. Задача T482-04 остаётся.
- **AutoRange** (`autorange`, T433-143) — не DEX: хранилища позиций Uniswap V3 (фабрика хранилищ — uniswapV3Factory
  0x1F98431c…F984, dex49/4.md); ликвидность — в пулах `uniswap_v3_arbitrum@arbitrum` (§2.2). Настроек не нужно.

### 7.9 Swapline V1 — `swapline-v1@arbitrum` (T433-107), вид `lb_v21` (решение 482, доделка — код)

Источник пулов без индексатора (у GeckoTerminal этой DEX нет): поиск по фабрике — getAllLBPairs(монета, встречный)
(pools/factory_ask.rs Q::Lb; LBFactory.sol L265, токены сортируются — порядок любой; пары с ignoredForRouting = да не
берутся) и подписка на LBPairCreated фабрики (pools/created_log.rs). Ревью t251: оба — только у DEX, которых нет в
списке DEX индексатора (pools/indexer_gap.rs: ответ GeckoTerminal /networks/{net}/dexes против id ключа DEX); у DEX из
списка (LFJ BSC и др.) — как раньше. Нужно index.factory_scan = да площадки arb_dex.

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `lb_v21` | фабрика 0xEE06…9cEa и реализация пары 0x5a5c…1496 — Sourcify exact_match, файлы = lfj-gg/joe-v2 v2.1.0 (исследование 20.11, dex49/1.md); getAllLBPairs и LBPairCreated — тот же исходник (проверено 20.11.2026) |
| dex.factory | `0xEE0616a2DEAa5331e2047Bc61E0b588195A49cEa` | адаптер DefiLlama registries/traderJoeV2.js «swapline.arbitrum» + код Sourcify (основание — решение 482) |
| dex.pool_enabled | да — решает Тигран (после записи T482-01: reg.json, тест tests/arbitrum_forks_482_reg_live.rs) | — |

### 7.10 Metric V1 — `metric-v1@arbitrum` (T433-144), вид `metric_omm` (решение 482, доделка — код)

Источник пулов без индексатора: перечисление фабрики (реестра «пул по паре» у неё нет) — nextPoolIdx(), idxToPool(1..n − 1),
getImmutables() пулов (pools/metric_list.rs, проход поиска по фабрикам; три пачки, прочитанные номера не повторяются)
и подписка на PoolCreated фабрики (created_log.rs). Ревью t251: только у DEX без справочника индексатора (indexer_gap.rs;
metric-bsc — в списке GeckoTerminal, у него как раньше); подписка PoolCreated — только в сети с dex.evm_chain_id = 42161
(подпись подтверждена исходником только там). Нужно index.factory_scan = да и dex.evm_chain_id площадки arb_dex.

| Настройка | Значение | Источник |
| --- | --- | --- |
| dex.kind | `metric_omm` | MetricOmmPoolFactory — тот же адрес, что у metric-bsc (abi_metric.rs); Sourcify 42161 match: swap(address,bool,int128,uint128,bytes,bytes), metricOmmSwapCallback, getImmutables (одно поле переименовано — тип тот же; проверка разбором — тест записи) |
| dex.factory | `0x2a53833cc95548cf52c7b159110e22D3a9018f32` | docs.metric.xyz/reference/supported-chains-and-deployments.md |
| dex.quoter_virtual | `да` | как у metric-bsc (решение 285: сверка — quoteMetric виртуального квотера) |
| dex.pool_enabled | да — решает Тигран (после записи T482-01 и теста tests/arbitrum_forks_482_reg_live.rs: проверка пулов, topic0 событий пула в коде пула Arbitrum) | — |

## 8. Перенос в справочник «Первый запуск» (решение 585, 19.12.2026)

Строки chainId 42161 внесены в config/first_run_dex.json (экран «Первый запуск» и проверка сети вида pools/kind_chain.rs):
§2.1–2.13, §3.1, §4.1–4.3 (Elastic v2 и Legacy v1), §4.5, §4.6, §7.1, §7.6, §7.7, §7.10 — 58 строк, адреса строчными,
источник — официальная ссылка в поле source. Не внесено:
- **нет адреса в официальном источнике:** WOOFi dex.oracle (документация 0xCf4E…34Ec ≠ wooracle() пула, решение 462) и
  dex.pool_implementation (только слот EIP-1967 с узла); Swapsicle V1, ZyberSwap Stableswap, ZyberSwap V3, Arbitrum
  Exchange V2/V3, Swapline V1 — адрес только у DefiLlama;
- **параметры бота, не DEX:** dex.tick_radius / dex.pair_lookup_max (Maverick), dex.elastic_ticks_chunk, dex.multi_pair,
  dex.pool_enabled — задаёт Тигран;
- **нужен код или решение:** Aero Slipstream (§4.4), Omni Flux (§7.8), прочие §7.8.
Код адресов на блоке своего узла — tools/arbitrum_record/first_run_codes.py → tests/data/first_run_dex_arbitrum/arbitrum.json
(тест src/api/first_run_dex_arb_tests.rs `arbitrum_addresses_have_recorded_code`, до записи — #[ignore] «нет записи»).

## 9. 54 DEX GeckoTerminal «семейство не установлено» — строки справочника (решение 585, 19.12.2026)

Исследование 19.12.2026 (семейство — по ответам пар через официальный RPC arb1.arbitrum.io, фабрика — factory() пулов
GeckoTerminal, Sourcify 42161) внесено в config/first_run_dex.json — 42 строки, у всех пометка «требует проверки узлом»
(кроме Ramses Legacy и Ramses V3 — официальная страница ramses.xyz): только вид и фабрика (+ метод комиссии пары, где
проба его показала). Комиссии (dex.v2_fee_pct / делители / правило Solidly), хеши кода пар и роутеров, роутеры, квотеры,
уровни комиссий — не внесены: запись своим узлом (список — dexdex-notes/dev-arb.md).
- Совпадения с видами Base/Ethereum: Swapr, Fraxswap, Elk, OasisSwap, ApeSwap, Antfarm, DackieSwap V2, KewlSwap,
  DeltaSwap, Omni V2, Solidly V3 (11).
- Виды Arbitrum: Aegis → camelot_v2; Ramses Legacy / V3 / CL (решение 483; CL — фабрика DefiLlama, помечено).
- v2_fork_executor: 15 с постоянной комиссией (значение — по исходнику/записи; SpartaDEX — код пары изменён, вид —
  гипотеза) + 5 с комиссией пары (SwapFish, Zyberswap V2, MM Finance, DegenBrains — swapFee(); dexSWAP — fee()) + ZipSwap
  (фабрика только DefiLlama).
- solidly_v1: 3xcalibur (fee()), SolidLizard, Solunea (swapFee()), Sterling (комиссия фабрики). Auragi и Chronos — нет
  адреса фабрики (у пар нет factory()) — не внесены.
- V3: MM Finance V3 → v3_fork_pancake, CrescentSwap → v3_fork.
- Не внесены: Arbswap StableSwap (нет фабрики, вид — гипотеза), Alphix (крючок V4 — решение владельца), 12 без пулов в
  GeckoTerminal (Archly, Whitehole, DarwinSwap, PixelSwap, Dex on Crypto, Woken, GasX, DackieSwap V3, EtherVista,
  SquadSwap V2/V3, Omni V3 — фабрик нет).
Проверка сети вида: строки с пометкой «требует проверки узлом» сеть вида не сверяют (решение 585 ч. 6, М3) —
и сама DEX не подключается даже при dex.pool_enabled = да (часть 7, П1: families::classify → kind_chain::allowed), пока
узел не подтвердит адрес и пометку не уберут из справочника. solidly_v1 Arbitrum — строгий вариант SolidlyClassic.

## 11. Новые семейства — решение 585, часть 4 (19.12.2026, ветка arb/newfam)

Проект — dexdex-notes/arbitrum/design-newfam.md (рев. 1.1). Все строки справочника — `dex.pool_enabled = false`
(включает Тигран после записи своим узлом). Ключ области «DEX» — `<id>@arbitrum`.

### 11.1 Alphix — `alphix@arbitrum`, вид `alphix_v4`
| Настройка | Значение | Источник |
|---|---|---|
| dex.kind | alphix_v4 | код (Variant::Alphix семейства launch_*) |
| dex.pool_manager / dex.state_view / dex.quoter | как uniswap-v4-arbitrum | Uniswap docs v4 deployments |
| dex.universal_router / _version / dex.permit2 | как uniswap-v4-arbitrum | Uniswap universal-router deploy-addresses/arbitrum.json |
| dex.launch_roles | `hook@0x5e645c3d580976ca9e3fe77525d954e73a0ce0c0@<keccak кода>` | крючок — адаптер DefiLlama, Sourcify exact_match; keccak — запись R1 (key.json hook_code) |
| dex.launch_pool_keys | 160 байт ABI PoolKey из getPoolKey() крючка | запись R1 (key.json launch_pool_key) |
| dex.pmm_ladder_usd | суммы лесенки (как у прочих launch_*) | настройка площадки |
| dex.pool_enabled | false | решение 585 ч. 4 |
dex.pmm_ladder_usd = ["1","2","5"]: на блоке 536026612 квотер отвечал в обе стороны до 5 USD.

alphix@base — адрес крючка Base в официальных источниках не найден; строки нет.

### 11.2 Оракульные AMM — `nabla@arbitrum`, `brownfi-v2@arbitrum`, `brownfi-v3@arbitrum`
| Настройка | nabla (nabla_module) | brownfi-v2 / brownfi-v3 (brownfi_v2_module / brownfi_v3_module) |
|---|---|---|
| dex.factory | Portal 0xcB94…676B (docs.nabla.fi) | BrownFiV2Factory 0xD053…592E / BrownFiV3Factory 0xe498…F1F0 (DefiLlama, Sourcify exact_match) |
| dex.factory_runtime_hash | 0x26180c39…a15359 (в справочнике) | 0x6ef5e566…76bb92 / 0x2d89d416…e45d32 (в справочнике) |
| dex.pmm_pool | Router 0x7bcF…d18d (docs) | — |
| dex.oracle | адаптер лент Chainlink 0x44972708cdd8390d74f84547d84d3f74bb7b6e3f (ответ Router.oracleAdapter() на цепи, 23.12.2026) | — |
| dex.router / dex.module_runtime_hashes | NablaModule (развёртывает владелец, конструктор — Portal) | BrownFiModule (конструктор — фабрика, v3 = нет / да) |
| dex.pmm_ladder_usd | суммы лесенки | суммы лесенки |
| dex.oracle_fresh_margin_s | запас свежести, с (метод — docs/FIRST_RUN.md) | то же |
| dex.oracle_amm_search_steps | — | 28 (замер 23.12.2026: газ 6,3 млн, потеря до 0,02 б.п. против 40) |
| dex.pool_enabled | false | false |
Площадка arb_dex: presell.balance_slot_scan (подмена баланса входа в котировке BrownFi). Факт 19.12.2026 (публичный RPC):
квотер Nabla откатывает все пробы; publishTime лент BrownFi — старше 4 месяцев (minPriceAge 180 с) — при ответе А обе DEX
сейчас не котируются.

### 11.3 Книги ончейн — `clober-v1@arbitrum`, `clober-v1-0@arbitrum`, `lighter-v1@arbitrum`, `mangrove@arbitrum` (ветка arb/newfam-books)
Состояние — PoolState::Levels (книга целиком на блоке), исполнение — шаг BALANCER модуля (poolId: Clober / Lighter —
рынок, Mangrove — tickSpacing). Новых настроек нет.
| Настройка | clober-v1 (clober_v1_module) | lighter-v1 (lighter_v1_module) | mangrove (mangrove_module) |
|---|---|---|---|
| dex.factory | MarketFactory 0x24aC…111D (clober-dex/core README) | Factory 0x3564…8af4 (DefiLlama, Sourcify) | ядро Mangrove 0x109d…3f61 (mangrove-deployments) |
| dex.factory_runtime_hash | keccak кода фабрики — запись R2 | то же | keccak кода ядра — запись R2 |
| dex.quoter / dex.quoter_runtime_hash | — | Router Lighter 0x033c…1d57 (factory.router()) / keccak — R2 | MgvReader 0x7E10…1875 / keccak — R2 |
| dex.router / dex.module_runtime_hashes | CloberV1Module (конструктор — фабрика) | LighterV1Module (фабрика, Router) | MangroveModule (ядро) |
| dex.pool_enabled | false | false | false |
`clober-v1-0` — фабрика v1.0.0 0x93A4…1B91 (README clober-dex/core, «Deprecated»), хеш кода 0xcda6…389c; остальное — как
clober-v1, но модуль CloberV1Module развёртывается отдельно: он привязан к фабрике. dex.load_batch — настройка площадки arb_dex, а не DEX; у Clober это и глубина
чтения: уровни дальше стольких индексов цены от лучшей в расчёт не входят. Денег в книгах —
onchain-books-liveness-2026-12-23.md.
Все — без живого объёма на Arbitrum (исследование 20.11.2026); Lighter V2 — кода нет (адресов и ABI нет в
официальных источниках, docs/TASKS.md).
Площадка arb_dex: presell.balance_slot_scan (подмена баланса входа в котировке BrownFi). Факты 23.12.2026
(публичный RPC, записи tests/data/arbitrum_modules_sim_2026-12-23*):
- **Nabla — время цены на цепи есть.** Router.oracleAdapter() 0x4497…6e3f — адаптер лент Chainlink: getPriceFeed(актив) →
  лента, предел 90 000 с, знаков; время — latestRoundData().updatedAt (WETH, USDC, ARB, cbBTC — возраст до 6 минут). Старше
  предела getAssetPrice откатывается (0x19abf40e). Pyth Adapter V2 из docs роутер не использует. Свежесть бот берёт отсюда
  (pools/nabla_load.rs).
- **Nabla — торгуемых пар нет, причина не цена.** Router.poolByAsset(WETH) и (USDC) = 0 — обмен откатывается
  ASSET_NOT_REGISTERED (бот такой пул не берёт, причина в отказе проверки); ARB ↔ cbBTC — EXCEEDS_MAX_COVERAGE_RATIO.
  DEX остаётся выключенной; включать, когда у роутера появятся пулы.
- **BrownFi — цена Pyth устаревает между обменами** (предел 180 с, её обновляет сам обменивающий). V3 WETH/USDT 0x06a3…3892 —
  последнее обновление 19.12, V2 — старше 4 месяцев. На блоке живого обмена модуль проходит обе стороны; газ шага при 28
  шагах — 6,33 и 6,32 млн (при 40 — 6,54 и 9,01).
- **Чтение пула — 2 обращения к узлу** (pools/oracle_read.rs): (1) время блока, свежесть и лесенка покупки, (2) лесенка
  продажи — её суммы берутся из выходов покупки. Адреса лент, коды контрактов и слоты баланса — из памяти; первое чтение
  после смены настроек длиннее (фон).
- **Nabla без торгуемых пар** — причина в названии DEX на экране (pools/nabla_idle.rs).
## 10. Адреса только DefiLlama — в справочнике с пометкой (решение 585, суд 19.12.2026 п. 4)

Swapsicle V1 (§7.2), ZyberSwap Stableswap (§7.3), ZyberSwap V3 (§4.7), Arbitrum Exchange V2/V3 (§7.4–7.5), Swapline V1
(§7.9) внесены в config/first_run_dex.json с пометкой «адрес не официальный (DefiLlama), требует проверки узлом; по
умолчанию не включать» (значения — из таблиц этих разделов; код — Sourcify). Пункт «не внесено … адрес только у
DefiLlama» §8 этим закрыт.

## §12. RFQ по API — Swaap Maker V2, Renegade (решение 585 ч. 4, группа 3; ветка arb/newfam-rfq)

Площадка arb_dex. Код — src/venues/bsc_dex/rfq_api/; каталог — src/settings/catalog/dex_rfq_api.rs. Все выключены
до ключа. Источники: docs.swaap.xyz (RFQ API, Deployments), docs.renegade.fi (addresses v2, Solver RFQ, Rate Limits),
rust-sdk renegade-fi b39982db (формат запросов и подписи).

| Настройка | Что ставить | Не задана |
|---|---|---|
| swaap.trading / renegade.trading | «да» после ключа, ролей и approve кошелька | источник выключен |
| swaap.base_url | https://api.swaap.xyz | котировок нет |
| renegade.auth_url | https://arbitrum-one.v2.auth-server.renegade.fi | котировок нет |
| swaap.roles | router 0xd315a9c38ec871068fec378e4ce78af528c76293 <keccak> (Vault, Sourcify exact_match) | котировок нет |
| renegade.roles | router 0xc5d1b8096bbdec83bc6049e42822c7483bba6500 <keccak> (Darkpool v2) | котировок нет |
| *.quote_budget_ms | замер ручной котировки (Renegade < 10 000) | финальной котировки нет |
| *.min_validity_ms | время до включения + запас | котировка не допускается |
| *.gas_budget_native | газ симуляции × цена газа + запас | котировка отбрасывается |
| swaap.tolerance | ≈ 0.001 (уточнить; порог сделки — по guaranteed_price ответа) | котировки Swaap нет |
| секреты swaap.api_key, renegade.api_key, renegade.api_secret | вписывает владелец | источник не готов |

## §13. Tristero (решение 585 ч. 4, группа 4; суд 23.12.2026)

Код — src/venues/bsc_dex/tristero/. Только продажа биржа ↔ DEX, только финальная котировка.
Исход — цепью: транзакция, погасившая nonce ордера, и выплата только в ней. Подпись закрыта (tristero/accepted.json,
accepted = false): нет живой котировки и первого ордера владельца; причина — на экране кошелька. Без ключа API 23.12.2026
ответил «No route available» на 5 пар.

Живость источников (23.12.2026, перепроверка критика): последнее исполнение TAKER роутером Tristero в записи —
24.11.2026, суммы около 5 USD; подпись живёт около 5 минут, филлер может не исполнить — всё это время монета не продаётся
другим путём. Последний обмен Vault Swaap в Arbitrum — 20.08.2026 (блок 496654178): источник, похоже, не торгует.

| Настройка | Что ставить | Не задана |
|---|---|---|
| tristero.trading | «да» после ролей и approve Permit2 | выключен |
| tristero.base_url | https://v3-prod-api.curly-shadow-6797.workers.dev/v3 | котировок нет |
| tristero.contracts | permit2 0x000000000022D473030F116dDEE9F6B43aC78BA3; router 0x3341F2d46441118e3FB819E5b0166E25cFC4b3A1 0x9c653beed7c03633c01d910cb5fa195b4da935820eded1617d575fe973f0b1dd | котировок нет |
| tristero.quote_budget_ms / min_validity_ms / max_lifetime_sec / settle_margin_s | замер / 30 000–60 000 / не меньше 300 / 10–30 (срок + запас ≤ risk.outcome_max_s) | ордер не подписывается |
| секрет tristero.api_key | если API потребует | запросы без ключа |

## 12. Сверка узлом 23.12.2026 (публичный узел https://arb1.arbitrum.io/rpc, решение 585 ч. 8)

Записи: tests/data/arbitrum_forks_585_2026-12-23 (блок 535998161, 38 DEX), arbitrum_forks_585_v3_2026-12-23,
arbitrum_forks_482_2026-12-23, arbitrum_zyber_stable_2026-12-23, arbitrum_zyberswap_v3_2026-12-23, arbitrum_ramses_2026-12-23.
Комиссия — наименьшая, при которой пара принимает swap() по формуле исполнителя; ниже на 0,0001 % — откат.

**Справочник не менялся, пометки на месте** (снимает их только ветка arb/verify46: источник протокола или Sourcify exact_match + код
и связи). Ниже — измеренные значения для неё.

**Измерения сошлись полностью — 26:** Arbswap 0,3; OreoSwap, SharkySwap, AlienFi, Arbiswap, DackieSwap V2, ArbiDex V2 0,25; Magicswap, LFGSwap,
SpartaDEX, Swapsicle 0,3; Swaprum, ShekelSwap 0,1; Elk 0,3 и ApeSwap 0,2 (адреса пар = CREATE2, хеши создания 0x84845e7ccb283dec564acfcd3d9287a491dec6d675705545a2ab8be22ad78f31 и
0xae7373e804a043c4c08107a81def627eeb3792e211fb4711fcfe32f0e4c45fd5); геттер пары / 10000 — SwapFish 17,
ZyberSwap V2 25, MM Finance 17, DegenBrains 30, dexSWAP fee() 30 (у пары 0xc052… — 50); ArbiDex V3, MM Finance V3, CrescentSwap,
ZyberSwap Stableswap, ZyberSwap V3 (один пул), Ramses CL.

**Остальные 23, что есть и чего нет:**
- Нет исходника пары в Sourcify (комиссия измерена, но может ли она меняться — не доказано): Mind Games 0,3, Forge SX
  0,3, SpinaqDEX 0,16, Moonbase Alpha 0,3, ZipSwap 0,3. KaleidoSwap — у обеих пар резервы 0, мерить нечего.
- factory() и комиссия сошлись, не хватает обязательных настроек вида: Swapr — swapFee() 25 / 10000, INIT_CODE_PAIR_HASH
  0xd306…1776 (нужны роутер, хеши, dex.v2_fee_rule_hash); DeltaSwap 0,3, хеш создания 0xa827…7658; Omni V2 0,25 (пара
  0x2ea4…: комиссия 0 на малых резервах), INIT_CODE_PAIR_HASH 0x6ea5…6ebf; KewlSwap 0,3 (исходника нет, CREATE2 не найден).
- Solidly V1 (хеши кода пар у каждой пары свои — immutable; хеш фабрики — в записи): 3xcalibur — fee() 2700 = 0,27 %, делитель
  10^6; SolidLizard — комиссия = 1 / swapFee() (10000 → 0,01 %, 166 → 0,602 %); Solunea — 1 / swapFee() (500 → 0,2 %); Sterling —
  0,15 % и 0,5 % у разных пар, геттера комиссии у пары нет. Правило 1 / swapFee() сверить с dex.solidly_fee_rule.
- Aegis — комиссия сторон 300 / 100000 = 0,3 %, у пары 0x8aca… формула x·y = k не подходит (гипотеза: стабильная пара Camelot).
- Измерить обменом не вышло (swap() откатывает на всех комиссиях): Fraxswap (TWAMM, fee() 9970 / 9900 из 10000), OasisSwap
  (fee() 100; у пары 0x00fd… factory() другая), Antfarm (fee() 10 / 100 из 1000).
- Solidly V3 — пулов с ликвидностью в GeckoTerminal по геттеру fee() не найдено (у вида fee() нет) — нужен свой сборщик; уровни фабрики
  100/1, 500/10, 3000/50, 10000/100.
- Swapline — реестр сошёлся, расчёт пулов не записан. Alphix — ключ, флаги и лесенка квотера записаны; BrownFi V2/V3 — цены Pyth
  в сети устарели на 3,9–156 суток, у трёх лент цены нет (PriceFeedNotFound) — котировок не будет.
- Nabla (пометки нет): пулы есть только у ARB и cbBTC, все 1920 ответов квотера — откат (ASSET_NOT_REGISTERED,
  EXCEEDS_MAX_COVERAGE_RATIO): торговать нечем.

## 13. Проверка 46 помеченных строк §9 и §10 (решение 585 ч. 9, 23.12.2026)

Пометка снята у 27 строк, осталась у 19 — таблица, источники и причины: [verify46.md](verify46.md). Слова «у всех пометка»
§9, «внесены … с пометкой» §10 и «справочник не менялся» §12 — состояние до этой проверки. Внесено в справочник: хеши кода
обязательных видов, комиссии и уровни §12. Уточнения к §12:
- solidly_v1: 3xcalibur — numerator, делитель 10^6 (SwapPair.sol: amountIn * fee / 1e6); SolidLizard и Solunea — divisor
  (amountIn / swapFee); Sterling — divisor, геттер swapFeeChosen() у пары есть (667 и 200 = измеренные 0,15 % и 0,5 %);
  пауза у всех — isPaused() фабрики. Исходники — Sourcify exact_match.
- SpinaqDEX: пара принимает 0,16 % (три пары, обе стороны); документация — 0,20 %, роутер протокола считает 0,30 %.
