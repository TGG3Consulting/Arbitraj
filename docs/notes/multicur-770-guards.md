# Файлы под сторожами 521 и 579, изменённые решением 770

Сторож 521 — `tests/data/sell_band_521/trade_path_sha256.txt` (хеш файла), 579 — `tests/data/nocex_579/live_bsc_fn_sha256.txt` (хеш функции).
Формат: пакет, файл, хеш «было → стало», причина. Файлы пакета названы в разделе 12.3 проекта.

**Разрешение.** Вопрос судьи владельцу, 29.12.2026: «Разрешаете менять защищённые торговые файлы (покупка, продажа, перевод, расчёт затрат) для работы по нескольким валютам?» Ответ владельца: «Да». (Передал координатор.)
Граница: только решение 770 и только файлы из раздела 12.3; нужен файл вне списка — сначала вопрос судье.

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

## П0.2, часть 1 — контракт с парой и дверь core/ask.rs, разница с прежним — ноль
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/costs_quote.rs | `cebd59f4334211b3c5a2895e8d4ae2a9f8282c6383680b8056c4d89a988a23f4` | `82d4c168686a4c758d90aeef5bd8d99b0130659670c959c54121531e012d021f` | вызовы площадки — через дверь ask.rs; worst получает валюту пары; формулы прежние |
| src/core/costs_source.rs | `4617cbaf4172b24e104425681cdcb98d8dcc0fbcdc7bbccb5fd0ffbf11c943a2` | `fdf0ae06f962f8949849027cf0ff19c41ea5d0fbdb826d56ef48521c26b484df` | передаёт валюту стороны направления; формулы прежние |
| src/core/exec_book.rs | `16b98cf6dd664f07469bed9c08e343343a0566b36d792bc30612539c8ff551a6` | `18b36b8f7d5ad5984193bca7c955efe6a31ba30dfb698a946465b46cb11a10fa` | снимок и REST-стакан — через дверь; валюта пары — параметр book/book_on/forget; порядок шагов прежний |
| src/core/exec_book_flight.rs | `5e817971c09d0e35d0cebd3a0f94cb51d8a9840877bf19b84ef8409167bc3742` | `4c3de5227f3aac9e855d4eba0f01caf6eceb0d09d835fbda43a48da075bb3c1f` | rest_attempt принимает вопрос двери вместо площадки и монеты |
| src/core/precheck.rs | `c59bf9f7babaee35074c808a55cf268c7722959295e384f634923276f4c20880` | `8d5722ff2430b73f416c4b4e78c41fac0534dd8e77b9e307c2b992c1a5731596` | прогрев продажи — через дверь (строка вызова) |
| src/core/precheck_sell.rs | `26456be1d03eccbbdf5308059f8f9f2044e92f3a94ebd753bcda668d55687cc4` | `f871bc46997c51cd62b1f8100de686b489dcc6db26019311dc2fc941b4e1fdbc` | валюта пары в вызове худшей цены |
| src/core/price_band.rs | `d54e5fb6f4ced6db8b63db83deba01db6f2a97ebbe2c4c9a88894091620786ea` | `956f9f44ad87a12f363aafc51876cb099974c917f5e27e733aa6f934804ca35e` | коридор — через дверь (строка вызова) |
| src/core/relay_part.rs | `43c54437e651c717d7facfe0ff5e3b01361aac896af82aebe9c9579805fe3891` | `07c15169fb2e287f314e833c868920f86768449bc3fff2ff796dec3092410768` | глубина и стакан — через дверь, с валютой пары |
| src/core/relay_part_target.rs | `48816ee4f3a4da5d40e39634a84f440fe30d308f7b05113168adf2b7cdff86f0` | `fbec798d6a7963aca5c667e722021f28760fbd5895d9da5dc2119daa059302b3` | глубина и стакан — через дверь, с валютой пары |
| src/core/sell_fresh.rs | `41357508415fc78dd5684b028c47121a735d07f628e62bf4d16da40c26c30840` | `7f1c65e292d530bdfec7f31003e750db43f3e3453f897c60231a1e2213c59475` | валюта пары в вызове стакана ордера |
| src/core/sell_split.rs | `edba7a712b95bbaf043fdde02eb7fb398d20ddfbfcd47452575dd92d47b8c703` | `dc621a5af8a333cf8f83efaa3e4ed46699776a6a36ed4ea7602728608ef183cd` | валюта пары в вызове стакана ордера |
| src/core/trade_ops.rs | `daac97ace8f5c49d7c288993cd3b20d9baf989281edeae77e219467c3c49fdb1` | `da216b7abedeeb329f84d8292ce164a516ad1414bfb2504dd2ab8e0760d3f8d6` | вызовы площадки — через дверь; валюта пары — параметр котировки, худшей цены и стакана; порядок шагов прежний |
| src/core/worst.rs | `67e88f0b21fba1eecf6880dad6b0daf5a0c9bd2b1a99fa3325914622081f4315` | `315a6583a5f61de963e28984c0fe692d5e4b64fc546ffbb27afc8bd01eb3c09e` | валюта пары — параметр worst_order и worst_price; число то же |

Сторож 579 (хеш и прежняя история — в самом списке):
| Место | Почему |
|---|---|
| src/core/subscribe.rs, весь файл | подписка отдаёт пары (subscribe_market) — назван в 12.3 |
| src/venues/bsc_dex/venue.rs, trade_logs | строка вызова quote: вместо монеты — пара; в 12.3 функция не названа, меняется только вызов |

Подписи quote, quote_fills, quote_breaks, quote_snapshot у bsc_dex в хеш не входят: сторож 579 берёт тело функции, тела прежние.

## П0.2, часть 2 — стаканы и худшая цена с валютой в типе, разница с прежним — ноль
«Было» — хеш части 1. Доказательство нуля — `tests/multicur_guard_770.rs`: снимки прежней сборки (без решения 770).
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/buy_bound_read.rs | `2ed0323709655c18dcc4e7edb05ae6f308f443689abc50e3305d953bb7932393` | `65cb71ecbc892a429b02494b38c533d39309a257cc9f9993ce995b2f4268b908` | худшая цена покупки — own_buy_worst, тип OwnPx; число то же |
| src/core/costs.rs | `0c1cae7e7e343e50d4451244d93421ab4e73f0a837a8dae195f8dd2ff3470e73` | `a6b608247f7fcaa9ca9e5560616e7c9fc6193f5a776527a6563ac62dbde0149d` | worst отдаёт обе цены (Px): в расчёт — в валюте сети; Calc.buy_worst — тип UnitPx; формулы прежние |
| src/core/costs_exit.rs | `ee7f6c86936d7a5ce062faf9bee2893765e8969a606750096bdfe64d479b7299` | `6092b7d46bd092e635da3491ad36586e9394337e221366da582b8c55a231d2e3` | worst отдаёт обе цены (Px): в пределы пары — в валюте сети; формулы прежние |
| src/core/costs_quote.rs | `82d4c168686a4c758d90aeef5bd8d99b0130659670c959c54121531e012d021f` | `89fc71a090b25c44e2d6581c7e47b00c321b7003df5c6ac23f26bd8c423e43f0` | снимок — View; worst отдаёт обе цены одного уровня (Px); формулы прежние |
| src/core/costs_source.rs | `fdf0ae06f962f8949849027cf0ff19c41ea5d0fbdb826d56ef48521c26b484df` | `5469fc5c092308976a82e74c4864a86166c968fcd00ffeca372d9289e353aaf3` | тип ответа Source::worst — Px; rates передаёт валюту сети (None) |
| src/core/costs_types.rs | `e8dbd8c12a55b0ea898ae14fd1f4f34e118104050f9c44ff8fb1f98797b10b28` | `964b7a2143ccc9694a575c03f0bf594ec3b8d0b5ba7ca2d0453268d280664fb6` | тип Calc.buy_worst — UnitPx; число и JSON те же |
| src/core/exec_book.rs | `18b36b8f7d5ad5984193bca7c955efe6a31ba30dfb698a946465b46cb11a10fa` | `1e510f3ef7f126b6ea53c415c526e2526c7e8cc95cf6ff35d411d14230f46538` | снимок — View двери вместо хэндла площадки; порядок шагов прежний |
| src/core/exec_book_flight.rs | `4c3de5227f3aac9e855d4eba0f01caf6eceb0d09d835fbda43a48da075bb3c1f` | `9de1dfd58113c9e5d006f5a4efbe8c6a240796bd3ad1315bf0efbcbb02f38199` | тип снимка — View |
| src/core/executor.rs | `c090a1e12ef2fa25a8dec26ad798c725a544edb2a49c5a9d269cbdb0d6a8e68b` | `8426a77ef9e44057689db76f071906c2350302872b81e129378321764b8187fb` | худшая цена плана — own_buy_worst (валюта пары) в брони и хронологии; число то же |
| src/core/precheck_hint.rs | `79c81919a9863487893598533f3516ae85e21d31f6d595d88b9f49488dca3541` | `895e2eee924470a6fbde54161ca0e18fac826acefa60c14e33678932d5158fe7` | время кадра и уровни — через ask.rs (own_book, unit_book) |
| src/core/precheck_sell.rs | `f871bc46997c51cd62b1f8100de686b489dcc6db26019311dc2fc941b4e1fdbc` | `5ba8e3e4d3514ee045a39525b6937f3cef2ec2113721711375c662b92594a04b` | в запрос идёт own из Px; число то же |
| src/core/precheck_withdraw.rs | `9c20213458479893784ff0755aed6c7b9bc4780c99190fb2d5d8238217afc3cb` | `668bb3d896e43ed148a54c9bedbad978a1b149d20061980ac127436cb2869382` | price_at получил параметр валюты сети (None) — строка вызова |
| src/core/relay_part.rs | `07c15169fb2e287f314e833c868920f86768449bc3fff2ff796dec3092410768` | `e5cb157e16efa6fd8a0637813631d84f73870d7e2195b4810b7d9086d37a27f0` | правила пары сверяются с ценой в валюте пары (own_price); число то же |
| src/core/relay_value.rs | `b174b2969df8c4cc2fb296486fd77053accf6070ef2c600332077f351ca6527e` | `cadd0086eeff7caf672bbab16cb695ef15407173cb07b9772845192976032257` | rates получил параметр валюты сети (None) — строка вызова |
| src/core/sell.rs | `79d6ba98043a9f9080324350eeb92009c9f5614f8824dc7f967dc716366c8551` | `1dfa656201fe4876a91146fac6ac1605527f731f5262d0bfafaa595a066e8b92` | цена части и худшая цена — тип OwnPx, стакан — View.own; число то же |
| src/core/sell_fresh.rs | `7f1c65e292d530bdfec7f31003e750db43f3e3453f897c60231a1e2213c59475` | `d600211aebdf0b3d140db8355f850e84536ef0eb247f261f4c6db980f662b89a` | худшая цена — тип OwnPx (чтение) |
| src/core/sell_range_run.rs | `5b0832e51e1f05a251c82708262eb02f7a76a333d8e83721e3ad9b966e92fe91` | `af0b886d4fd0b2207100019fe5ec086897e6614f2e321a6af57e78884f4267b4` | худшая цена — тип OwnPx; время стакана — из View.own |
| src/core/sell_split.rs | `dc621a5af8a333cf8f83efaa3e4ed46699776a6a36ed4ea7602728608ef183cd` | `d69c734cc959089f34a4ab318a8279f82f8e9edea5d08a97816ae9b61678f7a1` | стакан — View.unit; проход прежний |
| src/core/trade_ops.rs | `da216b7abedeeb329f84d8292ce164a516ad1414bfb2504dd2ab8e0760d3f8d6` | `cc6e0a9844d4e9c105516d2e8b0970d621c9413c32e7ee3ea6652c9a3be913c9` | цена плана и худшая цена — тип OwnPx; снимок — View; rates получил параметр валюты сети (None); порядок шагов прежний |
| src/core/worst.rs | `315a6583a5f61de963e28984c0fe692d5e4b64fc546ffbb27afc8bd01eb3c09e` | `461b39109aebd8843c97ac4dc3570972a703f3ba66dcfa56594aa759771908ae` | worst_price отдаёт обе цены уровня (Px), Worst.price — OwnPx; число то же |

## П0.3 — валюта пары в ключах карт и надзор потока, разница с прежним — ноль
«Было» — хеш П0.2. Доказательство нуля — те же снимки tests/multicur_guard_770.rs. Меняются только ключ и строки вызова.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/buy_bound_read.rs | `65cb71ecbc892a429b02494b38c533d39309a257cc9f9993ce995b2f4268b908` | `0da9b1a5b1d9f30116206af89edf95f6efdf0f69ae761e95a12e36308ad8f874` | правила пары — по валюте продажи направления: строка вызова pair_rules |
| src/core/exec_book.rs | `1e510f3ef7f126b6ea53c415c526e2526c7e8cc95cf6ff35d411d14230f46538` | `547856eba1cc74704b5137ab99c8fdb6c4e250dfc87860bdb18af60b04bba91e` | валюта пары в ключе снимка, сбоя и замка; порядок шагов прежний |
| src/core/precheck.rs | `8d5722ff2430b73f416c4b4e78c41fac0534dd8e77b9e307c2b992c1a5731596` | `d71db5a775e8755e449d652cf4a266dfd5da48be830b5fd0f3be425466ebcf89` | правила пары — по валюте стороны направления: строка вызова pairs_fresh::side |
| src/core/price_band.rs | `956f9f44ad87a12f363aafc51876cb099974c917f5e27e733aa6f934804ca35e` | `71839dcf243767f938595142acdd67afb1317164a7a70379f6f849b952d03f4f` | правила пары — по валюте стороны направления: строка вызова pair_rules |
| src/core/relay_part.rs | `e5cb157e16efa6fd8a0637813631d84f73870d7e2195b4810b7d9086d37a27f0` | `cbd09297811fc55e5a018423c4498f95483ee0c4849db82598eb463c13106d8b` | правила пары — с валютой (основная): строка вызова pair |
| src/core/relay_value.rs | `cadd0086eeff7caf672bbab16cb695ef15407173cb07b9772845192976032257` | `849f3b95e03513637d20b892876feb5a217b4be454b3246770fcca7f2b783f9e` | проверка пыли — с валютой пары (основная): строка вызова is_dust |
| src/core/sell_split.rs | `d69c734cc959089f34a4ab318a8279f82f8e9edea5d08a97816ae9b61678f7a1` | `8756ad6c12b9c96a4c7e25b32f7572ebef5987304af6adf8aeac4cc3f752c7bc` | правила пары — с валютой (основная): строка вызова pair |
| src/core/trade_ops.rs | `cc6e0a9844d4e9c105516d2e8b0970d621c9413c32e7ee3ea6652c9a3be913c9` | `855b8e8053804ce4a2a06d7f9a3e87dd886a8e5ce63768ea2d938381cce40e23` | текст о глубине — с валютой пары: строка вызова deep_book_text::text |

Сторож 579: src/core/subscribe.rs, весь файл — в cex_pair вызов spot_pair получил валюту пары (основная).
exec_book_fail.rs и exec_book_flight.rs не изменились: ключ у них — тип exec_book::Key.

## П0.4 — одна точка чтения валюты биржи, разница с прежним — ноль
«Было» — хеш П0.3. Прямое чтение настройки venue.quote_asset заменено вызовом settings/venue_quotes.rs `base`: то же значение, та же ошибка. Доказательство нуля — снимки tests/multicur_guard_770.rs.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/precheck_withdraw.rs | `668bb3d896e43ed148a54c9bedbad978a1b149d20061980ac127436cb2869382` | `4d6d0f5f08cbbe87e7312fe599537608b76e1a338416c14cdc89a26b140bb421` | валюта площадки читается через venue_quotes::base (та же настройка venue.quote_asset) |
| src/core/relay_value.rs | `849f3b95e03513637d20b892876feb5a217b4be454b3246770fcca7f2b783f9e` | `686818590abad056810697f2a4d374b0611bc11a7a543149c8a51c9d005bb109` | валюта площадки читается через venue_quotes::base (та же настройка venue.quote_asset) |
| src/core/trade_ops.rs | `855b8e8053804ce4a2a06d7f9a3e87dd886a8e5ce63768ea2d938381cce40e23` | `241bee54684790540b13cbd85a18b1945020ea14da2ab0a6920431299a133545` | валюта площадки читается через venue_quotes::base (та же настройка venue.quote_asset) |

Сторож 579 — без изменений.

## П3.1 — справочник: направление на пару; без списка валют разница с прежним — ноль
«Было» — хеш П0.4 (executor.rs, relay.rs — их последняя запись выше или исходная), subscribe.rs — П0.3.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/executor.rs | `8426a77ef9e44057689db76f071906c2350302872b81e129378321764b8187fb` | `5ddd7a50cfb654627eda1691c5114faa39664fd5637caa88069187747b5d12d8` | временный замок: направление, где валюта хоть одной стороны не основная, не торгуется; снимет П7.5. Одна валюта — два сравнения в памяти |
| src/core/relay.rs | `b3458ecdc74fa38533a886b6f444a6c4d071fb99cb77f5d0b296d3999d303b07` | `0419a74e303f645e7bf524790658b79adfa62c9a9ed6b7cbfa7f1fccfae873dc` | цель перегона — биржа, где годна пара к основной валюте: монета теперь бывает на бирже и без неё, а продажа на цели до П7.2 идёт в основной валюте. Без списка — прежнее условие; снимок `single_currency_relay` |

Сторож 579: src/core/subscribe.rs, весь файл — cex_pair ищет торгуемую пару к любой валюте биржи; без списка она одна.
relay.rs в разделе 12.3 стоит с пакетами П0.x, П8.1, П7.2; П3.1 добавлен по замечанию критика (critique-3, п. 9), subscribe.rs — по разделу 2.7 проекта.

## П3.2 — подписка парами; без списка валют разница с прежним — ноль
Только сторож 579; снимок `single_currency_subscribe` прежний.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/subscribe.rs, весь файл | `290e7f46ba10b11c52eba49ce741df1b8e727f1cb831aad2ddca8e53a1888ca7` | `d0244fc4088bd3218c0d5194c327255a74348cd394e467468dce8c0429f4b20b` | подписка — пары всех валют и набор валют в каждой подписке; порядок строит subscribe_pairs.rs; прежний отбор монет — fn assets, без изменений |
| src/core/sub_state.rs, весь файл | `38275ee0ded1cdb26ccc7097327e0ad055a361e349e276986e6dce34e6ddd7f7` | `aeb1c582dd8245812469e925a89f641e8ded1cfa2a1a3fa7c58a8f233fe44779` | помнит пары и набор валют; другой порядок тех же пар — не новая подписка: иначе начало сделки во второй валюте гасило бы стаканы |
| src/core/subscribe.rs, весь файл | `d0244fc4088bd3218c0d5194c327255a74348cd394e467468dce8c0429f4b20b` | `a8f99d9821083596815a729a04b442e665d2e36a4abc48a1cb36cb7e9f48a823` | begin получает вид площадки — одна строка вызова (критик П3.2, О1) |
| src/core/sub_state.rs, весь файл | `aeb1c582dd8245812469e925a89f641e8ded1cfa2a1a3fa7c58a8f233fe44779` | `7ef942b248e10e382e61d7be8ef442c19ec964e8cd369950206f56de208fb2bb` | у биржи новый тикер при том же адресе — новая подписка, у DEX сравнение по адресу, как раньше (О1); порядок валют набора не в счёт (М1); чтение набора — для толчка в конце возврата (М3) |
| src/core/subscribe.rs, весь файл | `a8f99d9821083596815a729a04b442e665d2e36a4abc48a1cb36cb7e9f48a823` | `de345c0e3cdca463f99a261ac3b40a2bffd4a184d6195c9ee6e43af55975e616` | sync: смена порядка отдаётся адаптеру, подписка ради места — раз на приход справочника пар; только у биржи со списком (критик П3.2, О4, М5) |
| src/core/sub_state.rs, весь файл | `7ef942b248e10e382e61d7be8ef442c19ec964e8cd369950206f56de208fb2bb` | `31cc125b737e4dc3197602ae301f369cdc1bba4c1d8052d951f75e2ef8963155` | moved и reseat — память о порядке и о справочнике пар, по которому уже подписывали ради места (О4, М5) |

## П1.2, правки критика — без списка валют разница с прежним — ноль
Только сторож 579.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/subscribe.rs, весь файл | `de345c0e3cdca463f99a261ac3b40a2bffd4a184d6195c9ee6e43af55975e616` | `591d9045de9ca1f104ba4f73a0a34089723c3dfba217f30ebceadccbfa183926` | после принятой подписки ядро шлёт себе метку MarketEvent::Listed тем же каналом; только у биржи с набором валют (критик П1.2, гипотеза о «пары нет») |

## П4.1 — перевод внутри двери; без списка валют разница с прежним — ноль
Только сторож 521; снимки `single_currency_*` прежние, добавлены `net_bsc`, `net_base`, `net_ethereum`, `net_signal` (сняты на 9d8945244). Из списка П4.1 не менялись: exec_book*.rs (стакан ордера
общий у сделок, а курсы у каждой свои — приводит его trade_ops.rs), worst.rs, price_band.rs (коридор сверяется в валюте пары).
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/costs.rs | `a6b608247f7fcaa9ca9e5560616e7c9fc6193f5a776527a6563ac62dbde0149d` | `0fbf0b724109dd8f266badf8bf780cfa1b3d972ef964b9aa1e664a3a2b83f630` | ответ источника сразу переводится в валюту сети (ask.rs quote_in, unit_px); пределы ордера и коридор — по цене пары; границы в валюте пары — в Calc::cash |
| src/core/costs_exit.rs | `6092b7d46bd092e635da3491ad36586e9394337e221366da582b8c55a231d2e3` | `c3be512deffe7bfd1bdce3a21a22e78b57c6051deec8690d625ae39e49ac2c08` | то же для продажи; Sale.sell_worst — худшая цена продажи в валюте пары |
| src/core/costs_quote.rs | `89fc71a090b25c44e2d6581c7e47b00c321b7003df5c6ac23f26bd8c423e43f0` | `e986f31ec894c7f233a0551919e6c828249b334ddc34a1ab9ca6dc823c7a2702` | только worst: цена уровня в валюте пары (OwnPx) вместо Px::same (О1 № 21; разрешение координатора 29.12); fetch, fillable, пределы и формулы не тронуты |
| src/core/costs_source.rs | `5469fc5c092308976a82e74c4864a86166c968fcd00ffeca372d9289e353aaf3` | `f52cb6da38c0aa1d3590c2be1fc0baba272147087182e0ff74c8f3dd22381e8f` | Source::worst отдаёт OwnPx; курсы затрат — по DirCtx.unit |
| src/core/costs_types.rs | `964b7a2143ccc9694a575c03f0bf594ec3b8d0b5ba7ca2d0453268d280664fb6` | `6922160809cff96c79d6b1c46e08c623756e51db6e5816fa1767a5fe7bc4e802` | CashPlan.unit — курсы плана (в запись не входят); own_fee_at_worst — комиссия в валюте пары из сырой котировки, счёт прежний (fee_at_worst) |
| src/core/relay_value.rs | `686818590abad056810697f2a4d374b0611bc11a7a543149c8a51c9d005bb109` | `8e8bc73ca093e283c81e2b5e0b3e5aa560ffcd8d253318ad8e9ed3cf958cb2cb` | value_in — то же с курсами сделки (О1 № 25); value_parts_s зовёт его без курсов; пыль цели — по цене пары |
| src/core/trade_ops.rs | `241bee54684790540b13cbd85a18b1945020ea14da2ab0a6920431299a133545` | `c9c26971583e349d95768e89ef069c92b87e7e3ba9b957e529979957475d61cd` | sell_quote_unit — то же с курсами сделки: стакан ордера приводится на выходе, D в курсах затрат (О1 № 25); sell_quote_source зовёт его без курсов |

## Правки по критике О4/О5 — без списка валют разница с прежним — ноль
Только сторож 579.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/subscribe.rs, весь файл | `591d9045de9ca1f104ba4f73a0a34089723c3dfba217f30ebceadccbfa183926` | `eb1f80592354f9a04550381fb2617e9632d5034daf70ca4b0b444523c8abacac` | метка Listed уходит и после подписки с пустым набором — вслед за непустой: список валют убрали и вернули (критик О4/О5, О2); списка не было — метки нет |

## Правки по критике П4.1 — без списка валют разница с прежним — ноль
Только сторож 521; снимки `single_currency_*` и `net_*` прежние.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/costs_quote.rs | `e986f31ec894c7f233a0551919e6c828249b334ddc34a1ab9ca6dc823c7a2702` | `6d791f06cc9db7ffe41454fa224e1c3608c6f3ccd323370980a438a2fd84a968` | fetch берёт у двери цену пары под её именем (price_own): переводит её costs.rs; сама дверь без курсов паре к другой валюте теперь отказывает (О1) |
| src/core/trade_ops.rs | `c9c26971583e349d95768e89ef069c92b87e7e3ba9b957e529979957475d61cd` | `2bb92f354ccf7891b42abd219ebd5ae12f44010c0779ba37b79373a14bc85808` | sell_quote_unit: нет K — на бирже тот же код NotConfigured, что на DEX: без повтора, причина человеку (О3). Стакан биржи у одной валюты этим кодом не отвечает |

## П3.3 — тик, порядок пар, паузы; без списка валют разница с прежним — ноль
Только сторож 521; снимки `single_currency_*`, `net_*` прежние, добавлены `pass`, `hold` (сняты на bb8b3282b).
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/executor.rs | `5ddd7a50cfb654627eda1691c5114faa39664fd5637caa88069187747b5d12d8` | `6a20101e765664b8167fd0758ade6e0a6b8365836bd9cf7c4bd22ab34d2d5f94` | направление биржи со списком валют, ждущее пополнения, до замка монеты не доходит (проект 5.2); счётчик пополнений — валюты покупки; отказ «свободно 0» у такой биржи ставит ту же паузу. Списка нет — одно чтение признака в памяти |
| src/core/trade_ops.rs | `2bb92f354ccf7891b42abd219ebd5ae12f44010c0779ba37b79373a14bc85808` | `559d87f4e7652650186b98c9f64b5bba0d1c7ab728af7f4c29b6c65eeafd8055` | текст «курсы сделки не записаны …» до запроса котировки (решение судьи 29.12, О3); основная валюта без курсов — прежний путь |

## П8.1 — учёт; без списка валют разница с прежним — ноль
Только сторож 521; снимки `single_currency_*`, `net_*`, `pass`, `hold` прежние, добавлены `ledger_*` (сняты на 1261f7dfb).
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/executor.rs | `6a20101e765664b8167fd0758ade6e0a6b8365836bd9cf7c4bd22ab34d2d5f94` | `76e450987359a5ba1bab3dd34a9845d9cbbcb1caeea66de3ea117f80ea54d305` | снимок валют и K входа — до первой записи сделки и той же записью (`deal_cash::open`), при пересчёте плана — заново (`renew`); цена перевода — в валюте сети; сумма покупки в уведомлении — в её валюте. Без списка — одно сравнение в памяти |
| src/core/relay.rs | `0419a74e303f645e7bf524790658b79adfa62c9a9ed6b7cbfa7f1fccfae873dc` | `42a2ef103a65189a959967f01075c8cac0616fb47b4bf8b409a5cbe84f3212e3` | K биржи-цели, которой не было в плане, — в запись «перевод»; цена покупки для потерь — в валюте сети |
| src/core/sell.rs | `1dfa656201fe4876a91146fac6ac1605527f731f5262d0bfafaa595a066e8b92` | `6d320df3547efa9ba08e058d2a04281e2ab97bcc5dd173c0cc63472229636ded` | две строки: порог пыли — по паре продажи, выручка в уведомлении — в валюте этой пары (таблица 4.3) |
| src/core/sell_range_run.rs | `af0b886d4fd0b2207100019fe5ec086897e6614f2e321a6af57e78884f4267b4` | `a146530b2743379180f69094bf9c299909b501fabb9c27e31e3c49fa6bab6bc9` | одна строка хронологии: цена с валютой пары (таблица 4.3, «текст») |
| src/core/sell_slip.rs | `d950acb651833d52c1a0d89c539a5b1ad1efd622d4faacf358326c4d8607df52` | `48a56e38b1f839d4c5b3d7ff8ccefd5dfdbaf91294211853c8d5a68ce045a41f` | факт продажи — в валюте сети, как план |

## П5.1 — баланс, резерв, бронь; без списка валют разница с прежним — ноль
Только сторож 521; прежние снимки не менялись, добавлены `money_*` (сняты на cced19760). precheck_balance.rs не менялся.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/executor.rs | `76e450987359a5ba1bab3dd34a9845d9cbbcb1caeea66de3ea117f80ea54d305` | `66dc9a24a854fb5ac976948c4a8825c6f6360d8751f6218ed96cc683564b4dda` | предел брони при открытии и пересчёте плана — в валюте пары (`own_spend_max`); «свободно 0» — по прочитанному остатку, а не по тексту отказа; отказ «денег нет» один раз пересчитывает монету, когда она свободна. Без списка — три чтения признака в памяти, предел и тексты прежние |

## Правки критика П5.1; без списка валют разница с прежним — ноль
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/executor.rs | `66dc9a24a854fb5ac976948c4a8825c6f6360d8751f6218ed96cc683564b4dda` | `acc9cc4f456efce3b0a7ffc51e400b547e306b64c5774e3e8af6c2d2358da806` | до замка монеты: пара без денег уступает паре с деньгами, если та сейчас кандидат (`free_cash::yields`; решение судьи 30.12, О1); временный замок второй валюты — функцией `locked`; замок монеты снимает сам `push` (М1). Без списка — одно чтение признака в памяти |

## П4.2 — маршрут и план денег; без списка валют разница с прежним — ноль
Только сторож 521; прежние снимки не менялись, добавлен `refusals` (снят на e529d91cf). costs_withdraw.rs и executor.rs не менялись.
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/costs_source.rs | `f52cb6da38c0aa1d3590c2be1fc0baba272147087182e0ff74c8f3dd22381e8f` | `50d60bd2a038fb5724bb5e5ccec5df4bad311a4e45a625a83e23077658d34015` | `ret`: у контекста есть маршруты возврата — цену даёт cash_route_cost.rs, и докупке тоже; признак докупки — функцией `shared`. Без списка — одно чтение признака в памяти |
| src/core/costs_types.rs | `6922160809cff96c79d6b1c46e08c623756e51db6e5816fa1767a5fe7bc4e802` | `01e083db1de858a3808974913cc3b8fdcd801b344b5edb3f0980a8a5bee3bcb0` | одно поле `CashPlan.route` (решение судьи 30.12): формулы прежние, без списка в запись не попадает |
| src/core/costs.rs | `0fbf0b724109dd8f266badf8bf780cfa1b3d972ef964b9aa1e664a3a2b83f630` | `3fe37b359a5f3a3eade5c2effc7c3bb1c20af09f3f8f049737b31ed33db05e88` | одна вставка `route: None` в сборке CashPlan: Rust требует все поля; расчёт не меняется (решение судьи 30.12) |

## П4.3 — DEX продаёт за валюту возврата; за валюту сети разница с прежним — ноль
Только сторож 579, все функции — venues/bsc_dex/venue.rs (раздел 12.3 проекта). У пары и запроса без другой валюты добавлена одна проверка признака в памяти. trade_logs не менялась.
| Функция | Было | Стало | Почему |
|---|---|---|---|
| `trade#0` | `01f4cea5da0ef883960bc98d2d46eab6ce4916c889c88f28113626d8bc853765` | `d4048f9b8effede5e6475be39e577684bee6e6ae11c501cf0b698436c8ba12d3` | первая строка: запрос за другую валюту сети (cash = Token) уходит в venue_sell_for.rs; иначе — прежнее тело |
| `resolve_trade#0` | `ba119c9a898b36812d2277643378a2881ce0eec58e0c99adcb5347d197fc43d6` | `b577095c817a2b3d91ad609d4d9e0ce01819fdebca744fc69e57de24178e9bef` | то же для выяснения исхода |
| `quote#0` | `91c8c6e33936dff2160cbb60a68a286f278b54d98f50d047c697550268c2a20b` | `5da77c63aa22df12202e2da41dc60324de3871d2d8dce3351a5374e0b0c210c3` | то же для котировки |
| `quote_breaks#0` | `92d03f9161b209ae73cfec26260693d50b237bf77200f7a3bec9b02938c6e00a` | `f6113286c26ca06ba7a2338cb94efa2ecc0c284d2f853cff5c1b2d0024c6c7b5` | то же для изломов кривой |
| `quote_fills#0` | `be365ee38f2ac01ef3c0bf7d6362e1a76d2b78fb60486f8922ce9437585ada43` | `9f5d0c3f0df4b629cae98742b9212ddc8e0d6cdeae3710d9cc460789041a59c6` | то же для исполнимого объёма |
| `quote_snapshot#0` | `eb47d9dc65fa713f7007da92829a073a1a9cfe7e288e2afe24b62d33d6ac3796` | `d6407972257c122699567594697ab50c8ff894cb301bdc33d9dfbbac7d616ebd` | снимок берётся с окружением продажи за другую валюту, если она названа; иначе — прежнее |

## П4.4, часть 2 — удержания вывода и свободное в валюте пары
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/executor.rs | `acc9cc4f456efce3b0a7ffc51e400b547e306b64c5774e3e8af6c2d2358da806` | `056059ab1ea9300aa9ccf454c0ea5b453554cda36e2eadd8675896fbf0ae1b4b` | образец Read::Got с новым полем own; действия прежние |
| src/core/precheck.rs | `d71db5a775e8755e449d652cf4a266dfd5da48be830b5fd0f3be425466ebcf89` | `2653328408ac043685063c7cee64a42a3780dbcdb0f1083be35757043a1c248f` | предпроверка сторон и отдельный запрос удержаний — в области «чем платит покупка»; удержания сверяются со свободным в валюте пары |
| src/core/precheck_balance.rs | `9ef91a8b3483b3d249e4a5610293125a7a1cf81ad35600a00bf20e9f2523dcd5` | `5ecd22937e0557480ae4074297e2afb1b78382212cce4919787dbfb2c268cf21` | Read::Got.own — свободное после резерва в валюте пары; нет K валюты пары — отказ |
| src/core/precheck_withdraw.rs | `4d6d0f5f08cbbe87e7312fe599537608b76e1a338416c14cdc89a26b140bb421` | `a56448f99ff58742920f47798895ad6504c8fd04981304e76872fcee31e2009c` | удержания, свободное и сумма покупки — в валюте пары; полученное в другой валюте — отказ; удержание в другой монете — через K |

## П4.4, часть 3 — ордер, предел, продажа до покупки и чаевые в валюте пары
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/executor.rs | `056059ab1ea9300aa9ccf454c0ea5b453554cda36e2eadd8675896fbf0ae1b4b` | `ee44077c0d15af2599d7993178c17e755ccd73fed7f24bbb25ff8b1d3deda145` | покупка — через trade_ops.rs buy (валюта, цены и предел пары); строка о лимите — в валюте пары (limit_note); свободное в валюте пары — рядом с пределом |
| src/core/trade_ops.rs | `559d87f4e7652650186b98c9f64b5bba0d1c7ab728af7f4c29b6c65eeafd8055` | `7f983ca11b9cdc19e0ef2f434e6ac7bf6cc9207f3c9bdf5a2cc3f4452b15dc21` | валюта пары — параметр trade и trade_as; trade_seen — обёртка с основной; buy — ордер по плану; бюджет чаевых при продаже за R получает курс входа |
| src/core/costs_types.rs | `01e083db1de858a3808974913cc3b8fdcd801b344b5edb3f0980a8a5bee3bcb0` | `9f580914c6abe0ae8b6d00d02b3bd81852c99844cea3c3e417a8d2d0c2adfd66` | новые own_rate и own_order_cap; прежние поля и формулы не тронуты (разрешение судьи 30.12) |
| src/core/precheck_sell.rs | `5ba8e3e4d3514ee045a39525b6937f3cef2ec2113721711375c662b92594a04b` | `15458a44704aa45b3333284d4657db4f3f436f4db077108fc73cef7986848072` | валюта и средняя цена запроса — пары, на DEX — маршрута плана |
| src/core/precheck_dex_sell.rs | `8a35bf70312f272b5f992acbea2cd3b935164fee75328b6202ac109462172035` | `38315d558a286e7a500da0c89ad50588c908dc997faef83ead45ce2805834ec2` | выход симуляции за R переводится в валюту сети один раз |
| src/core/precheck_dex_cut.rs | `8e5534bdaebdbfbfa929d3abfa31f87bb8c55aedad03ec546401c6e837b44e44` | `ddc6cf9740639d2e5f0a99b686f89a9169786870ced7fd5fef71094f8e276b15` | подпись прибыли — валюта сети плана |
| src/core/precheck_hint.rs | `895e2eee924470a6fbde54161ca0e18fac826acefa60c14e33678932d5158fe7` | `e382f5ba2ee489850e8436fe0dd26d6cfb9b5de44ca412a0e579d40fe4eea90c` | строки стакана второй валюты — через K (ask.rs unit_rows) |
| src/core/precheck_balance.rs | `5ecd22937e0557480ae4074297e2afb1b78382212cce4919787dbfb2c268cf21` | `007964f287b7b35663cc93be720921997f6345c5406a396d7edffb6fe3bc511c` | расчёт own — общей функцией limits.rs own_left |
| src/core/precheck_withdraw.rs | `a56448f99ff58742920f47798895ad6504c8fd04981304e76872fcee31e2009c` | `6ec78e820f11935d5e0ad6a77c7f7c377a8d61754863cce4350adb0c06bdc28c` | покупка за вторую валюту без курсов: удержание в чужой монете — отказ (судья, С1) |

## П4.4, часть 4 — нет курса второй валюты: ордера нет (С2)
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/costs_types.rs | `9f580914c6abe0ae8b6d00d02b3bd81852c99844cea3c3e417a8d2d0c2adfd66` | `01e08f201616acf6dc37c2bedb62fb560eb79c2e4a2fbecce59fc11a1c9a5172` | own_rate и own_order_cap различают «валюта одна» и «курса нет»: во втором случае предела нет (судья, С2) |
| src/core/trade_ops.rs | `7f983ca11b9cdc19e0ef2f434e6ac7bf6cc9207f3c9bdf5a2cc3f4452b15dc21` | `ce3c7d28a4da31c7f409e9311bd27a17de55b725a77af689ba8c4fc62759b88f` | buy: нет курса второй валюты у плана — ордера нет, с причиной |
| src/core/executor.rs | `ee44077c0d15af2599d7993178c17e755ccd73fed7f24bbb25ff8b1d3deda145` | `b17e38f60f4b9f5c5c1be5578250b9ee0cd640e822bd86a2d16772e16b38260a` | limit_note — под новый own_rate; без курса строка без тикера |
| src/core/precheck_hint.rs | `e382f5ba2ee489850e8436fe0dd26d6cfb9b5de44ca412a0e579d40fe4eea90c` | `729819d64af5d1fc936e25ddc1dca1139477e9601436d4442eef5fc4a0500ec1` | отметка рынка (Stamp, stamp) публична для теста; действия прежние |

## П4.4, часть 5 — «списка нет» у второй валюты — отказ (С3)
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/precheck_dex_sell.rs | `38315d558a286e7a500da0c89ad50588c908dc997faef83ead45ce2805834ec2` | `f183224f22b4ce84fba2f86f0705e7bddaf15877c3d15249fd9b350bdb85cd57` | продажа за валюту возврата, а курсов у плана нет — отказ, а не сумма как есть |

## П4.4, часть 6 — найдено полным прогоном 52841924826
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/precheck_withdraw.rs | `6ec78e820f11935d5e0ad6a77c7f7c377a8d61754863cce4350adb0c06bdc28c` | `454994a2333399cf46960549b2252a5ed512c70af8d9023537a4acb3031b8ccd` | own_price спрашивает K по тикеру прямо у курсов, без своей подписи валюты (сторож cash_tag_guard_770); число то же |

Вне 521: exec/executor/trade.rs — расчётная монета площадки для бюджета чаевых при продаже за R читается до отправки (решение 398, settings_before_send_guard);
сторож private_buy_source_627 — правки 770 названы поимённо, база прежняя (550614dd6).

## П6.1 — номер части в ID перегона
| Файл | Было | Стало | Почему |
|---|---|---|---|
| src/core/relay_owner.rs | `f2928d2541549fe158c29e5d1ba347b6c371c737738cd449ac9c2e59f859f8df` | `111a0496bd9232ad726ec199654a4bfce79bf0368cd9541fca73f5e7f0057b75` | новые виды `v<номер>…` и `x<n>` после прежнего разбора; ответы на прежние ID те же (multicur_state_770 old_ids_answer_same) |
