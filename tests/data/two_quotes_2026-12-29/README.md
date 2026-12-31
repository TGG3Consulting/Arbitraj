# Пары одной монеты к USDT и к USDC, 13 бирж (решение 770)

- Начато 2026-12-29 07:10:00 UTC, GitHub Actions; адреса и подписки — tools/public_record/two_quotes.py. Ключей нет.
- Справочник урезан до двух монет и пары USDC/USDT; JSON справочника записан заново, прочее — как ответила биржа.
- mexc: 07:10:00 UTC.
- kucoin: 07:10:26 UTC.
- bingx: 07:10:56 UTC.
- gate: 07:11:23 UTC.
- bybit: 07:11:50 UTC — ОТКАЗ серверу GitHub: Refused: https://api.bybit.com/v5/market/instruments-info?category=spot&limit=1000: HTTP 403: b'{\n    error:The Amazon CloudFront distribution is configured to block ac; файлов этой биржи нет или они неполные.
- binance: 07:11:50 UTC — ОТКАЗ: Refused: https://api.binance.com/api/v3/exchangeInfo?permissions=SPOT: HTTP 451: b'{\n  "code": 0,\n  "msg": "Service unavailable from a restricted location according to; файлов этой биржи нет или они неполные.
- bitget: 07:11:51 UTC.
- okx: 07:12:18 UTC.
- htx: 07:18:26 UTC, вторым прогоном: у LINK в первом пара к USDC снята с торгов, взяты только пары в state online (ETH, BTC).
- kraken: 07:13:10 UTC.
- phemex: 07:13:36 UTC.
- poloniex: 07:14:18 UTC.
- xt: 07:14:45 UTC.
- Записано: 2026-12-29 07:15:13 UTC, HTX — 07:18:52 UTC (GitHub Actions, прогоны 52470346513 и 52471566135). Только чтение, без ключей и транзакций.

| Файл | SHA-256 |
| --- | --- |
| mexc_pairs.json | c162e5c17a936dce784c81a0d3cfd3d96370ca757ee48066e6563e90bd946f9c |
| mexc_book_usdt.json | fb3f9cfc2019cd702778dd2dbeb02e380abf5a469ecf61bb5a52163107d70866 |
| mexc_book_usdc.json | cfe32726ca3c78d44e64cee204a7758d173027140d3451ffd9f2abd77ad0f1d2 |
| mexc_ws.hex | cd0ad37dd22efe5b90d2cdfe82a1fe9bf07e89b7a407357e47ea3d2e4d37945d |
| kucoin_pairs.json | 3afcd464f394dd74ab3e8c4308c939c52441970c9a72dd15ee907697e4ee6aa6 |
| kucoin_book_usdt.json | 00127c1be2b4495381d1158d9a12a2fc81abc5c8d80520cc6d545a5bd561ba9b |
| kucoin_book_usdc.json | 413e47f1f3015cc9ea0bd3ae6403d8551efdbf3694387016e5734e8c740e3251 |
| kucoin_ws.jsonl | 3860fbd28eedb0229a3e8d6b9f82e1a93f70950da6eaadd19af2ad3684750b12 |
| bingx_pairs.json | cbb44e78e913e3dce82fce758290c7c3f3d9a68d3fff948df6df89af94585cf1 |
| bingx_book_usdt.json | 894b32e78f105c0df19d70e4d909c31596bf903f56100564853476cfff39321b |
| bingx_book_usdc.json | 1cd1767871d69523fe4eed7943c0ebcb27eb410c7f0c561795f7c17d5e78903c |
| bingx_ws.jsonl | 4249ba67ecf770f9e83b88e9a517e4082328dda11f6a575cb6d3cec29ab49b79 |
| gate_pairs.json | 67590093c9633e3c07b889b5dde2460d8849a6b214d07ba6558066ef44db0d83 |
| gate_book_usdt.json | 7e80cf2bc93c9b5427f9e4bbfe9ee98e13eb30c8416a6d3db049b66059a20db8 |
| gate_book_usdc.json | 2676fe92b904089cdcbcdd6c036cd6b3cc0aa35da238889dc060ea458d07632c |
| gate_ws.jsonl | ba0976af7b1c125f6b95cf46bcbb0298938ea9c0a8b53b9a6c278532fea7f3c5 |
| bitget_pairs.json | 6db98b5fb0d4cc410aa276cabc351b72e855de6ba9508238c201924cc5de1567 |
| bitget_instruments.json | 4e25135668729c8150bb4593149b8c28268254f6988ddb82ff89f16a24e38744 |
| bitget_book_usdt.json | 4f09e477407c5019248be36f4f2623919dbb6cb59d9b35cc119f9da007367b1a |
| bitget_book_usdc.json | a1a95f6df9e922ffa598c633a8b77e1bc44fdf7a9aef7fc6bb3c6cafa0a76e76 |
| bitget_ws.jsonl | 6517cc5d81d2f59a973fe7a62f22ab6c6aefda1e130fbd210222340f2589492d |
| okx_pairs.json | 66483a0284727ca6049cd8624bc6bbb47045d66007ea942321c7f8b8f4217a96 |
| okx_book_usdt.json | 6112e3b72de5d4bcbf6f1ea15a744d3b5fbc39d1b098dee85fdbf465a36a0b40 |
| okx_book_usdc.json | 040eefa2213d1b82cd9bc0272d706428ce5289aa29059c85e9c7347f37b12862 |
| okx_ws.jsonl | f7e8b16096082131639ae6689c91085bc2e73854b79d31b4232ea17aa7fde092 |
| okx_books_ws.jsonl | 80d46789a8ba8217990f87e99e1b958530c2daa13bdd05c852769d8292f29515 |
| htx_pairs.json | eb2be75005d96c1c6027ec5ec78057984844c07b87bd4e02a953d0adbab5e673 |
| htx_book_usdt.json | af4d409e99e5562d3faebc123b040ff247b4ef03e3e46e1667ea9f3c80eeae0b |
| htx_book_usdc.json | 71d048f2865e093e107b2248cff5975044782ac2dceaad230ee9d9ada6323cd1 |
| htx_ws.jsonl | b91fc72aecba82f27ad0aaa7dc350cc2e3b00d9619fe2cd0ddf5f2891aba5ff5 |
| kraken_pairs.json | 8bab524ebdaabeac3312ee9b680c6b674908ec727ece563adfe561482f76d530 |
| kraken_book_usdt.json | 841d1f22b450c9e7291efa7d021c65aa62c5200f73ea0d1152b42f730e47d941 |
| kraken_book_usdc.json | 29845af006000b599ca16071e522203c013a69ec72f42087d87c1635a4ce3e37 |
| kraken_ws.jsonl | 3bd1bd59b532015006ce303cb2b822d9f5b0374986068adba7301cabe1d62e7e |
| phemex_pairs.json | eb07a9aa685d00428995a02873fee7d3098e509b34eeda4d47d28902301955ca |
| phemex_book_usdt.json | 335b044c10c192f1d863f8ad49ca2c9626e20c2f839398fd5c698ab67d809fbc |
| phemex_book_usdc.json | 4244d7899d4de8a7d2b1c454166ee0f5cc253e7058a4eb4a71c8e0a9f284cf90 |
| phemex_ws.jsonl | f83f70782e449d8885bddb0eb69c0d49ce31d765c23429cc1488e4a7dd4e0e2b |
| poloniex_pairs.json | aa1e830423f0b108a6ef6afd4cf249aa932e8110dabb9d085786c4016c1b83f4 |
| poloniex_book_usdt.json | f6ea3646660cc0f5350cca810065c1fa79337d47025b4d40ee59232a0bb2a243 |
| poloniex_book_usdc.json | 54b270e65829ae08122ff3fd4e6acffb1e32298903676f85be52a228f7f8c83b |
| poloniex_ws.jsonl | 6cfd4138269c8fb578494c73819592e1b7f85c2e9410d829730da9776c828d9d |
| xt_pairs.json | d1d0df36b624bb78589231a62a5a1035dbcdb8d67873f6d495543a0f11bbae00 |
| xt_book_usdt.json | ba1ce04aa19de523622e14c01ff4aece7866aa386b97d4d42ccffd8edbf62406 |
| xt_book_usdc.json | 869b65943ea2bb2c34558ba6033f122380341cb4b414fa267fee9104d23da558 |
| xt_ws.jsonl | 28c218243c8bdfd1519cf0537fdee99d934061ac70a9b193de77a93053d479f1 |
