# Обычный и самый полный стакан REST девяти бирж (решение 751)

- Начато 2026-12-28 19:27:05 UTC; адреса — tools/public_record/deep_books.py. «Просили: пришло строк»; ↓ / ↑ — порядок цен.
- mexc CAKE: 20: покупателей 20↓, продавцов 20↑; 5000: покупателей 81↓, продавцов 418↑
- mexc WKC: 20: покупателей 20↓, продавцов 20↑; 5000: покупателей 290↓, продавцов 2000↑
- mexc XTER: 20: покупателей 20↓, продавцов 20↑; 5000: покупателей 29↓, продавцов 84↑
- mexc DEOD: 20: покупателей 20↓, продавцов 20↑; 5000: покупателей 112↓, продавцов 62↑
- mexc PORTO: ОТКАЗ Refused: https://api.mexc.com/api/v3/depth?symbol=PORTOUSDT&limit=20: HTTP 400: b'{"code":-1121,"msg":"Invalid symbol."}'
- mexc ATA: ОТКАЗ Refused: https://api.mexc.com/api/v3/depth?symbol=ATAUSDT&limit=20: HTTP 400: b'{"code":-1121,"msg":"Invalid symbol."}'
- binance CAKE: ОТКАЗ Refused: https://api.binance.com/api/v3/depth?symbol=CAKEUSDT&limit=20: HTTP 451: b'{\n  "code": 0,\n  "msg": "Service unavailable from a restricted 
- binance WKC: ОТКАЗ Refused: https://api.binance.com/api/v3/depth?symbol=WKCUSDT&limit=20: HTTP 451: b'{\n  "code": 0,\n  "msg": "Service unavailable from a restricted l
- binance XTER: ОТКАЗ Refused: https://api.binance.com/api/v3/depth?symbol=XTERUSDT&limit=20: HTTP 451: b'{\n  "code": 0,\n  "msg": "Service unavailable from a restricted 
- binance DEOD: ОТКАЗ Refused: https://api.binance.com/api/v3/depth?symbol=DEODUSDT&limit=20: HTTP 451: b'{\n  "code": 0,\n  "msg": "Service unavailable from a restricted 
- binance PORTO: ОТКАЗ Refused: https://api.binance.com/api/v3/depth?symbol=PORTOUSDT&limit=20: HTTP 451: b'{\n  "code": 0,\n  "msg": "Service unavailable from a restricted
- binance ATA: ОТКАЗ Refused: https://api.binance.com/api/v3/depth?symbol=ATAUSDT&limit=20: HTTP 451: b'{\n  "code": 0,\n  "msg": "Service unavailable from a restricted l
- bingx CAKE: 100: покупателей 100↓, продавцов 100↓; 1000: покупателей 317↓, продавцов 1000↓
- bingx WKC: ОТКАЗ KeyError: 'data'
- bingx XTER: ОТКАЗ KeyError: 'data'
- bingx DEOD: 100: покупателей 79↓, продавцов 97↓; 1000: покупателей 79↓, продавцов 97↓
- bingx PORTO: ОТКАЗ KeyError: 'data'
- bingx ATA: ОТКАЗ KeyError: 'data'
- xt CAKE: 50: покупателей 100↓, продавцов 100↑; 500: покупателей 208↓, продавцов 245↑
- xt WKC: 50: покупателей 0—, продавцов 0—; 500: покупателей 0—, продавцов 0—
- xt XTER: ОТКАЗ TypeError: 'NoneType' object is not subscriptable
- xt DEOD: 50: покупателей 100↓, продавцов 24↑; 500: покупателей 145↓, продавцов 24↑
- xt PORTO: 50: покупателей 0—, продавцов 0—; 500: покупателей 0—, продавцов 0—
- xt ATA: 50: покупателей 0—, продавцов 0—; 500: покупателей 0—, продавцов 0—
- bitget CAKE: 15: покупателей 15↓, продавцов 15↑; 150: покупателей 150↓, продавцов 150↑
- bitget WKC: ОТКАЗ Refused: https://api.bitget.com/api/v2/spot/market/orderbook?symbol=WKCUSDT&type=step0&limit=15: HTTP 400: b'{"code":"40034","msg":"Parameter WKCUSDT
- bitget XTER: 15: покупателей 15↓, продавцов 15↑; 150: покупателей 42↓, продавцов 150↑
- bitget DEOD: ОТКАЗ Refused: https://api.bitget.com/api/v2/spot/market/orderbook?symbol=DEODUSDT&type=step0&limit=15: HTTP 400: b'{"code":"40034","msg":"Parameter DEODUS
- bitget PORTO: ОТКАЗ Refused: https://api.bitget.com/api/v2/spot/market/orderbook?symbol=PORTOUSDT&type=step0&limit=15: HTTP 400: b'{"code":"40034","msg":"Parameter PORTO
- bitget ATA: ОТКАЗ Refused: https://api.bitget.com/api/v2/spot/market/orderbook?symbol=ATAUSDT&type=step0&limit=15: HTTP 400: b'{"code":"40034","msg":"Parameter ATAUSDT
- htx CAKE: &depth=20: покупателей 20↓, продавцов 20↑; без depth: покупателей 92↓, продавцов 150↑
- htx WKC: ОТКАЗ KeyError: 'tick'
- htx XTER: &depth=20: покупателей 3↓, продавцов 20↑; без depth: покупателей 3↓, продавцов 44↑
- htx DEOD: ОТКАЗ KeyError: 'tick'
- htx PORTO: ОТКАЗ KeyError: 'tick'
- htx ATA: ОТКАЗ KeyError: 'tick'
- poloniex CAKE: 20: покупателей 20↓, продавцов 20↑; 150: покупателей 23↓, продавцов 96↑
- poloniex WKC: ОТКАЗ Refused: https://api.poloniex.com/markets/WKC_USDT/orderBook?limit=20: HTTP 400: b'{"code": 24101,"message": "Invalid symbol!"}'
- poloniex XTER: ОТКАЗ Refused: https://api.poloniex.com/markets/XTER_USDT/orderBook?limit=20: HTTP 400: b'{"code": 24101,"message": "Invalid symbol!"}'
- poloniex DEOD: 20: покупателей 20↓, продавцов 20↑; 150: покупателей 62↓, продавцов 101↑
- poloniex PORTO: 20: покупателей 9↓, продавцов 20↑; 150: покупателей 9↓, продавцов 23↑
- poloniex ATA: ОТКАЗ Refused: https://api.poloniex.com/markets/ATA_USDT/orderBook?limit=20: HTTP 400: b'{"code": 24101,"message": "Invalid symbol!"}'
- kucoin CAKE: 20: покупателей 20↓, продавцов 20↑; 100: покупателей 100↓, продавцов 100↑
- kucoin WKC: ОТКАЗ TypeError: 'NoneType' object is not subscriptable
- kucoin XTER: 20: покупателей 0—, продавцов 0—; 100: покупателей 0—, продавцов 0—
- kucoin DEOD: ОТКАЗ TypeError: 'NoneType' object is not subscriptable
- kucoin PORTO: ОТКАЗ TypeError: 'NoneType' object is not subscriptable
- kucoin ATA: 20: покупателей 0—, продавцов 0—; 100: покупателей 0—, продавцов 0—
- gate CAKE: 50: покупателей 50↓, продавцов 50↑; 100: покупателей 100↓, продавцов 100↑
- gate WKC: 50: покупателей 50↓, продавцов 50↑; 100: покупателей 100↓, продавцов 100↑
- gate XTER: 50: покупателей 50↓, продавцов 50↑; 100: покупателей 55↓, продавцов 100↑
- gate DEOD: ОТКАЗ Refused: https://api.gateio.ws/api/v4/spot/order_book?currency_pair=DEOD_USDT&limit=50: HTTP 400: b'{"label":"INVALID_CURRENCY","message":"Invalid cu
- gate PORTO: 50: покупателей 17↓, продавцов 50↑; 100: покупателей 17↓, продавцов 100↑
- gate ATA: 50: покупателей 50↓, продавцов 50↑; 100: покупателей 60↓, продавцов 100↑
- Записано: 2026-12-28 19:27:32 UTC. Только чтение, без ключей и транзакций.

| Файл | SHA-256 |
| --- | --- |
| mexc_CAKE_20.json.gz | bb4a0a2661bc047d28f52b9e7772f5706e387ef657beebc02f274d97eefeea32 |
| mexc_CAKE_5000.json.gz | fd20d3010cc64c45bd0d21cd64588b0f5c1390adf567a690100e17a9e132f3c8 |
| mexc_WKC_20.json.gz | 234816a56d965d03ed739d286c794aaedbf8d7cb1b1f66e2e2eae852c7db8642 |
| mexc_WKC_5000.json.gz | fa13a924076f260d839b12ee562625d4de3da7977519fe84f2d83f4df85e0a9a |
| mexc_XTER_20.json.gz | 2d567f1e493c43e392091909f0d2d967a3b0c48f7ed86f077bd689ae790cfe87 |
| mexc_XTER_5000.json.gz | 9d17125b8b493c554580e11f7e81ebf7268dcac8873243e6f84791306e5077bf |
| mexc_DEOD_20.json.gz | 42f2a2c18da00662f49233040bfe6910ee349a823fe203393429f64c35e9ca00 |
| mexc_DEOD_5000.json.gz | 7aba349253614502691f3b53ae8c96ae1df44c475855f5924d2a36860811fab6 |
| bingx_CAKE_100.json.gz | 7afcfa71bb56edd6803c74c6d98741618a88aa108c536091196cfdeb4203f99f |
| bingx_CAKE_1000.json.gz | 2f1e5de09da8fe2a7fd31d223e986f9dbfd393b241972de255633cd00864666e |
| bingx_DEOD_100.json.gz | 87b01bb62d5b68488777476b305a3ac806030de1e666bfd0f2dfe564cbf55ded |
| bingx_DEOD_1000.json.gz | 7d120702c25f8b23be8d96c99ae0c4e32889cb20ba9646cb4cd7a6bba496abcb |
| xt_CAKE_50.json.gz | 7ef3bd0b1c53723066feed2680f432aa2d432687d59e3e8560f807cd119db341 |
| xt_CAKE_500.json.gz | 0ac8e81ca42693959545f7f0e033c76e5612918cbfac187865c5f24d1eaf0759 |
| xt_WKC_50.json.gz | f165995f2650f8800f8d2c70127eb6dd5fbe314a37aa5144aaa42415126f2212 |
| xt_WKC_500.json.gz | f165995f2650f8800f8d2c70127eb6dd5fbe314a37aa5144aaa42415126f2212 |
| xt_DEOD_50.json.gz | 83c7e8382f5ae1b01e94a2eb4038a05cecfbc718317c9821cf496a85968e2f84 |
| xt_DEOD_500.json.gz | 8b73952ed82ebfb2067360bbf5764d479edc89700643d2d60d7ba3b33ffeadd8 |
| xt_PORTO_50.json.gz | fb42d929ea13e9d251e853d59501c5366522912f4b3ea09c875154087e1d8eda |
| xt_PORTO_500.json.gz | fb42d929ea13e9d251e853d59501c5366522912f4b3ea09c875154087e1d8eda |
| xt_ATA_50.json.gz | 994217e253128acf773899e7e329160369ae580d134f397d9d82527685d88ee7 |
| xt_ATA_500.json.gz | 994217e253128acf773899e7e329160369ae580d134f397d9d82527685d88ee7 |
| bitget_CAKE_15.json.gz | 361ec8793d94c8523e568c601be8dd60ba1db83c872df99659b89bd1d0cbf7ef |
| bitget_CAKE_150.json.gz | 11aa1c60070e503e4e8f0996a6b819f938a7176fd936a359b4b396a454d0708c |
| bitget_XTER_15.json.gz | 079fe4c798a0424e18fa1fcd00c010846e665b7664d8395b33f3ce28081a1044 |
| bitget_XTER_150.json.gz | 711eaf3ddf489852f6ce98e4cf5f6b4faeaaf511a742bb64dec38b15f838ab41 |
| htx_CAKE_20.json.gz | df8504fdc102ea3246e88dc27a86be40f43afedcbdac8a550933330a077dc6d0 |
| htx_CAKE_full.json.gz | 3715042ce1bafe6ce86b74fceff639ad7f7e518be436522e5bedfbf3129e2cb3 |
| htx_XTER_20.json.gz | c2461bde0352055f4529649da4a4f1f2662574b69e4eb0cdb1e5a59b578ef2db |
| htx_XTER_full.json.gz | a314ad2b578caa15b972270f711b98f46194172f189a651fc85cba13ba37f901 |
| poloniex_CAKE_20.json.gz | 306ba86e46e4eea44f1d091a6b1e79053ffc48410f42a6370a8ffa9a9dc757e0 |
| poloniex_CAKE_150.json.gz | 2a969772ac4a1c59cbcc9fdf89c2eb7febb4c696d37c04db389ae0a2f02f23dc |
| poloniex_DEOD_20.json.gz | 0b6684ad9da509ae7c24a316a59efde6c5acf04ab1d53edad6e796126916ab8e |
| poloniex_DEOD_150.json.gz | 8d1c98445167aa754a713e30fd2e567794a0c170a49e2dbb2326ca006bc51c53 |
| poloniex_PORTO_20.json.gz | 1e263c21017587223270faf24fbf8a5c1ae5dcc256a54af9182aa96f3f869838 |
| poloniex_PORTO_150.json.gz | 9ae5dc74ef527c80b57ca499b6ca120c793f5801192ed45cb935ad994b2bb064 |
| kucoin_CAKE_20.json.gz | 5ef0dff32621e6c6a6f33fab5af8b731d0254ea6890a38c5cb496a139adf8bf3 |
| kucoin_CAKE_100.json.gz | a15b3b771299b2f8b545aa8c09ca1e8384ca51bac83155d4995f19af17ad23c7 |
| kucoin_XTER_20.json.gz | 950b208c68b6d8bb0ff2bca3fa23387856a69524e779d635bc2bf2d4e30780de |
| kucoin_XTER_100.json.gz | 950b208c68b6d8bb0ff2bca3fa23387856a69524e779d635bc2bf2d4e30780de |
| kucoin_ATA_20.json.gz | 950b208c68b6d8bb0ff2bca3fa23387856a69524e779d635bc2bf2d4e30780de |
| kucoin_ATA_100.json.gz | 950b208c68b6d8bb0ff2bca3fa23387856a69524e779d635bc2bf2d4e30780de |
| gate_CAKE_50.json.gz | 05f7714c9ecd88d223d6112b07ca30a2d625dd882175f6b7feb73e39a5e13f23 |
| gate_CAKE_100.json.gz | f2c39d5741ac16538998821000c75fd694f7a8e08b0088aefe3a3ab1a3f5cbe8 |
| gate_WKC_50.json.gz | 85f7da14be78f757148578777c5993c262ed26ddfc44d97d85f0f06f15739c6f |
| gate_WKC_100.json.gz | 2af0b59e98f90f0658d40b172ee8da01aade1b537ea7df2ed59fa140ac8aab65 |
| gate_XTER_50.json.gz | 03c6d5ece6ee136d4296b88eb63ecfbebe1f36fd5d92d44f068556d209ded4bd |
| gate_XTER_100.json.gz | 7b4929b29abad1397a9d1404edd68f4c3cab02f7e0c2c82b44f914c27ea67927 |
| gate_PORTO_50.json.gz | 7c89f9c924de0b0f9e58a790e058ead7bc37c790f9c4d5e5f05ad25fe5c3bb92 |
| gate_PORTO_100.json.gz | 13eca94a40e46dc6bcded07a4ff7afebf9b94fc0553f64410941c0eb438c68af |
| gate_ATA_50.json.gz | c879453198d689a4871b203e03f27d2d8f36f23d45479d17cc37ade8b0f3349c |
| gate_ATA_100.json.gz | 3d8e1c2c5a013600f84f4bb7ee9bb671d10ccc2f36d13da19b13c318d5fbfaa8 |
