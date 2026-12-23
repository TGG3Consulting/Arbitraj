# Curve crypto-пулы Arbitrum One — запись публичного узла https://arb1.arbitrum.io/rpc, 2026-12-23

Скрипт: tools/arbitrum_record/curve_crypto.py (только eth_call / eth_getCode / eth_getStorageAt / eth_getBalance / eth_getBlockByNumber, без ключей).
Узел: chainId 0xa4b1; блок 536001985 (0xd70b8b442e5b5216bbc44ef2bc94b0f2bf43fb46a2a17537555ab520e2368ee5), время блока 1798036502.

Что записано (на одном блоке): ответы на вызовы бота по calldata (pools/load_crypto.rs, load_crypto_v1.rs),
version(), MATH(), get_coins (и get_decimals у v1) фабрики, код (eth_getCode) пулов, реализаций и математики,
decimals() монет v1, balanceOf(pool) монет и eth_getBalance(pool) (holdings),
у пулов фабрики crypto v1 — tweak_v1 (решение 472, T472-03): token(), factory(), price_oracle(), xcp_profit(),
xcp_profit_a(), virtual_price(), allowed_extra_profit(), adjustment_step(), admin_fee(), totalSupply() LP,
fee_receiver() фабрики, get_eth_index фабрики, слоты 28, 31-34 (33 — not_adjusted) и их сверка с геттерами,
лесенка get_dy(i, j, dx) в обе стороны (dx — доли баланса, ppm: [1, 100, 1000, 10000, 100000, 500000]).
Решение 472: exchange_sim — eth_call exchange на тех же суммах с подменой баланса и разрешения у 0x51ce73b2c95c22fc23caf7e5c606638996016bfc.
Пулы фабрик — с конца pool_list. Откат вызова — поле error.
Читают тесты tests/arb_curve_crypto_live.rs (NG) и tests/arb_curve_crypto_v1_live.rs (v1) — снять #[ignore].

## SHA-256 файлов
21fdcb1dd8d2e9f51d9bad6003c845a9a68e94f2d7966e7c6519b87420e78fa0  code_pools.json
21e239a1867a5e2f02305e70ae30086ca9bd05a41620b6fd405961295964efff  crypto2_v1.json
4f44de7e11e8c622c4a3b9e74fb2415b13cc614d59bebb9dc61985fbee15c0cc  crypto_v1.json
732069262e616513df8b6d858279af16d6abd86f9eb68e9aca16335016aedebb  tricrypto.json
1cf78c54692617d77bfce9ff3f0ce9d071758f2b04995f0127ece81c907fc34b  tricrypto_v1.json
99514bf3d9fa3db611cee38fab5782fe6220c6cbbfd355383195a5fae4d2dd27  twocrypto.json
