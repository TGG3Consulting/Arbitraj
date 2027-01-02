//! Файл: core/sell_for_tests.rs
//! Что проверяет: решение 770, П7.2, часть 3 — какие отказы ордера говорят о валюте продажи (sell_for.rs refused) и что остаётся в памяти сделки после исполненного ордера (sold).
//! Кто вызывает: cargo test. От чего зависит: sell_for.rs. Настроек и сети нет.

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::deal_cash::{DealCash, sold_at};
use crate::core::types::{Asset, Direction, VenueId};

use super::*;

/// Куплено на bingx, план — продать на DEX за USDC.
fn deal() -> Deal {
    let coin = |t: &str, n: u8| Asset { ticker: t.into(), chain: None, contract: Some(Address::repeat_byte(n)) };
    let dir = Direction { asset: coin("DOGE", 1), buy_on: VenueId("bingx".into()), sell_on: VenueId("bsc_dex".into()), buy_cash: Cash::Base, sell_cash: Cash::Base };
    let mut x = Deal::new("a1".into(), dir, serde_json::Value::Null, Decimal::ZERO);
    x.at = VenueId("bsc_dex".into());
    x.cash = Some(Box::new(DealCash {
        unit: "USDT".into(),
        buy: "USDC".into(),
        k: vec![],
        main: vec![],
        sell: "USDC".into(),
        dex_out: Some(coin("USDC", 2)),
        back: None,
        goes: None,
        unpriced: Decimal::ZERO,
        closing: None,
        steps: vec![],
        ways: vec![],
        moved: None,
        priors: vec![], swapped: vec![],
    }));
    x
}

/// Котировка за валюту сети: монета по 1.
fn quote() -> Quote {
    serde_json::from_value(serde_json::json!({"venue": "bsc_dex", "asset": deal().direction.asset, "side": "Sell", "qty": "1", "fillable_qty": "1", "avg_price": "1", "costs": [], "route": null, "at": chrono::Utc::now()})).unwrap()
}

fn token() -> Cash {
    Cash::Token(Box::new(("USDC".into(), Address::repeat_byte(2))))
}

/// О валюте говорят только отказ по цене, нет пути и откат пробы. Транзакция ушла, лимит, остановленная очередь, каналы, исход неизвестен — нет.
#[test]
fn only_refusals_of_the_currency_are_remembered() {
    use ErrorCode::*;
    for (code, sent, kept) in [
        (QuoteMismatch, false, true),
        (NoRoute, false, true),
        (SwapReverted, false, true),
        (SwapReverted, true, false),
        (QuoteMismatch, true, false),
        (RateLimited, false, false),
        (QueueHalted, false, false),
        (ChannelRejected, false, false),
        (OutcomeUnknown, false, false),
        (StaleData, false, false),
    ] {
        let mut x = deal();
        let e = OpError { code: Some(code), sent, ..OpError::from("составлено".to_string()) };
        refused(&mut x, &quote(), &mut e.clone(), Some(Decimal::ONE));
        assert_eq!(!x.sale_for.refused.is_empty(), kept, "{code:?}, ушла: {sent}");
        assert_eq!(x.sale_for.broken(false), kept && code != QuoteMismatch, "{code:?}");
    }
    let mut plain = deal();
    plain.cash.as_mut().unwrap().dex_out = None;
    let e = OpError { code: Some(QuoteMismatch), ..OpError::from("составлено".to_string()) };
    refused(&mut plain, &quote(), &mut e.clone(), Some(Decimal::ONE));
    assert_eq!(plain.sale_for, SaleFor::default(), "валюта продажи одна — памяти нет");
}

/// Исполнен ордер за валюту сети (нашли и после перезапуска, признака не было): остаток судят за неё же; отказ R помнят, свой — забыт. Исполнен за R — памяти нет.
#[test]
fn filled_order_sets_the_currency_of_the_rest() {
    let mut x = deal();
    let all = vec![Refused { net: false, worst: Some(Decimal::ONE), price: true, part: None }, Refused { net: true, worst: Some(Decimal::TWO), price: true, part: None }];
    x.sale_for.refused.clone_from(&all);
    sold(&mut x, &Cash::Base);
    assert_eq!((sold_at(&x), &x.sale_for.refused), (Cash::Base, &all[..1].to_vec()));
    sold(&mut x, &token());
    assert_eq!((sold_at(&x), x.sale_for.refused.len()), (token(), 0));
}

/// Таблица выбора (sell_for.rs choose): каждая строка, в обе стороны. Порог — 88; R — 90,9, D — 90 или 86,4.
#[test]
fn table_of_choice() {
    use State::*;
    let n = |x: &str| x.parse::<Decimal>().unwrap();
    let mut deal = deal();
    deal.sale_for.limit = Limit::Least(n("88"));
    let (free, closed, dark) = (Home::Costs(Decimal::ZERO), Home::NoWay("закрыто".into()), Home::Unknown);
    let c = |net: bool, way, state, broken, left: &str| Choice { net, way, state, broken, left: n(left) };
    let rows = [
        // Домой.
        ("D не доедет", c(false, &free, Same, false, "90.9"), c(true, &closed, Free, false, "91.08"), true),
        ("D не доедет, а R не исполняется", c(false, &free, Same, true, "90.9"), c(true, &closed, Free, false, "91.08"), false),
        ("R не доедет", c(false, &closed, Free, false, "90.9"), c(true, &free, Free, false, "86.4"), false),
        ("не доедет никто", c(false, &closed, Free, false, "90.9"), c(true, &closed, Free, false, "90"), true),
        // Отказ по цене, цена та же.
        ("R отказана, D проходит", c(false, &free, Same, false, "90.9"), c(true, &free, Free, false, "90"), false),
        ("R отказана, D не проходит", c(false, &free, Same, false, "90.9"), c(true, &free, Free, false, "86.4"), true),
        ("D отказана, R проходит", c(false, &free, Free, false, "88.5"), c(true, &free, Same, false, "90"), true),
        ("D отказана, R не проходит", c(false, &free, Free, false, "86"), c(true, &free, Same, false, "90"), false),
        // Маршрут не исполнился.
        ("R не исполнилась, цена та же", c(false, &free, Same, true, "90.9"), c(true, &free, Free, false, "86.4"), false),
        ("R не исполнилась, цена новая, D проходит", c(false, &free, Moved, true, "90.9"), c(true, &free, Free, false, "90"), false),
        ("R не исполнилась, цена новая, D не проходит", c(false, &free, Moved, true, "90.945"), c(true, &free, Free, false, "86.4"), true),
        ("R не исполнилась, цена новая, не проходит никто", c(false, &free, Moved, true, "87"), c(true, &free, Free, false, "86.4"), false),
        ("D не исполнилась", c(false, &free, Free, false, "86"), c(true, &free, Same, true, "90"), true),
        ("обе не исполнились, новая цена у R", c(false, &free, Moved, true, "88.5"), c(true, &free, Same, true, "90"), true),
        ("обе не исполнились, новая цена у D", c(false, &free, Same, true, "90.9"), c(true, &free, Moved, true, "88.5"), false),
        ("R не исполнилась, цена новая, обе проходят, D не доедет", c(false, &free, Moved, true, "88.5"), c(true, &closed, Free, false, "90"), true),
        ("то же, но R порога не проходит", c(false, &free, Moved, true, "87"), c(true, &closed, Free, false, "90"), false),
        ("R не доедет, D не исполнилась, но цена новая и проходит", c(false, &closed, Free, false, "90.9"), c(true, &free, Moved, true, "90"), false),
        ("то же, но D порога не проходит", c(false, &closed, Free, false, "90.9"), c(true, &free, Moved, true, "87"), true),
        ("то же, но цена D та же", c(false, &closed, Free, false, "90.9"), c(true, &free, Same, true, "90"), true),
        // Поровну.
        ("выгоднее D", c(false, &free, Free, false, "90.9"), c(true, &free, Free, false, "91"), false),
        ("поровну — R", c(false, &free, Free, false, "90"), c(true, &free, Free, false, "90"), true),
        ("обе отказаны — выгоднее D", c(false, &free, Same, false, "89"), c(true, &free, Same, false, "90"), false),
        ("путь D не посчитан", c(false, &free, Free, false, "90.945"), c(true, &dark, Free, false, "91.08"), true),
        ("путь D не посчитан, R не проходит", c(false, &free, Free, false, "87"), c(true, &dark, Free, false, "91.08"), false),
        ("путь не посчитан у обеих", c(false, &dark, Free, false, "90.9"), c(true, &dark, Free, false, "91.08"), false),
    ];
    for (what, x, y, r) in rows {
        let (sum_x, sum_y) = (x.left, y.left);
        assert_eq!(pick(&deal, "USDC", (&x, sum_x), (&y, sum_y)).0, r, "{what}");
    }
}

/// Предел кнопки без затрат, на всё количество.
fn floor(gross: &str) -> Floor {
    Floor { gross: gross.parse().unwrap(), costs: Decimal::ZERO, qty: Decimal::ZERO }
}

/// Показанное 86,1 — это выручка 89,1 без газа 3. Остатку в девять раз меньше — 9,9 − 3 = 6,9: газ у него свой, целиком. Делили бы готовое число — вышло бы 9,57.
#[test]
fn gas_of_the_rest_is_not_shared() {
    let n = |x: &str| x.parse::<Decimal>().unwrap();
    let x = Floor { gross: n("89.1"), costs: n("3"), qty: n("9000") };
    assert_eq!((x.at(n("9000")), x.at(n("1000"))), (n("86.1"), n("6.9")));
}

/// Кнопка порога не знает: D — не хуже худшей цены отказанного ордера за R после его пути домой. 90,9 − 1 % = 89,991.
#[test]
fn button_takes_net_money_down_to_the_worst_price_of_the_refused_order() {
    let n = |x: &str| x.parse::<Decimal>().unwrap();
    let mut x = deal();
    x.qty = Decimal::ONE;
    let q = Quote { avg_price: n("90.9"), qty: Decimal::ONE, ..quote() };
    let any = Remeasure { floor: Decimal::ZERO, tax_seen_pct: None, any_executor: false, limit: None, shown: false };
    take(&mut x, &q, Some(&any), Some(n("90.9")), true);
    x.sale_for.net = false;
    let e = OpError { code: Some(ErrorCode::QuoteMismatch), ..OpError::from("составлено".to_string()) };
    refused(&mut x, &q, &mut e.clone(), Some(n("89.991")));
    assert_eq!(x.sale_for.limit, Limit::Any(Some(Floor { qty: Decimal::ONE, ..floor("89.991") })));
    for (left, r, want) in [("89.991", None, true), ("89.99", None, false), ("89.5", Some(n("0.5")), true), ("50", None, false)] {
        assert_eq!(passes(&x, true, n(left), r), want, "{left}");
    }
    assert!(passes(&x, false, n("50"), None), "сама R у кнопки порога не знает");
    // Ордер за D предел не стирает — ни отправленный, ни отклонённый.
    let d = Quote { avg_price: n("90"), qty: Decimal::ONE, ..quote() };
    take(&mut x, &d, Some(&any), Some(n("90")), true);
    assert!(x.sale_for.net);
    refused(&mut x, &d, &mut e.clone(), Some(n("89.1")));
    assert_eq!(x.sale_for.limit, Limit::Any(Some(Floor { qty: Decimal::ONE, ..floor("89.991") })));
    assert!(!passes(&x, true, n("50"), None));
    // Путь R домой стоит 0,5 — и D можно дешевле на столько же.
    let (way, free) = (Home::Costs(n("0.5")), Home::Costs(Decimal::ZERO));
    let a = Choice { net: false, way: &way, state: State::Same, broken: false, left: n("90.4") };
    let b = |left: &str| Choice { net: true, way: &free, state: State::Free, broken: false, left: n(left) };
    for (left, r) in [("89.6", false), ("89.4", true)] {
        assert_eq!(pick(&x, "USDC", (&a, n("90.9")), (&b(left), n(left))).0, r, "{left}");
    }
    // Предела ещё нет — D у кнопки не берут. Автоматика судит по своему порогу.
    x.sale_for.limit = Limit::Any(None);
    assert!(!passes(&x, true, n("1000"), None));
    x.sale_for.button = true;
    who(&mut x, false);
    assert_eq!(x.sale_for.limit, Limit::Profit);
}

/// Граница 0 бывает и у автоматики: вложено 0 или затраты уже покрыты. Это порог, а не кнопка: любая выручка его проходит.
#[test]
fn zero_bound_of_the_bot_is_a_threshold() {
    let mut x = deal();
    x.qty = Decimal::ONE;
    let bound = Remeasure { floor: Decimal::ZERO, tax_seen_pct: None, any_executor: false, limit: None, shown: false };
    take(&mut x, &quote(), Some(&bound), Some(Decimal::ONE), false);
    assert_eq!(x.sale_for.limit, Limit::Least(Decimal::ZERO));
    assert!(passes(&x, true, Decimal::ONE, None));
}

/// У кнопки предел — и когда маршрут R не исполнился: D 50 не берут, в отказе — почему; D 90 берут. Продажа с порогом от сломанного маршрута уходит, как в таблице.
#[test]
fn button_keeps_its_limit_when_the_route_is_broken() {
    let n = |x: &str| x.parse::<Decimal>().unwrap();
    let (free, mut x) = (Home::Costs(Decimal::ZERO), deal());
    let c = |net: bool, state, broken, left: &str| Choice { net, way: &free, state, broken, left: n(left) };
    for (limit, left, r) in [(Limit::Any(Some(floor("89.991"))), "50", true), (Limit::Any(Some(floor("89.991"))), "90", false), (Limit::Least(n("88")), "50", false)] {
        x.sale_for.limit = limit;
        let (a, b) = (c(false, State::Same, true, "90.9"), c(true, State::Free, false, left));
        let (first, why) = pick(&x, "USDC", (&a, a.left), (&b, b.left));
        assert_eq!(first, r, "{left}");
        assert_eq!(why.as_deref() == Some("за USDC маршрут не исполняется, а за USDT сейчас 50 — ниже показанного"), r, "{why:?}");
    }
}

/// Кнопка, R домой не уедет, но продаётся: D — с тем же пределом; ниже — за R, и человеку сказано, что выручка останется на кошельке. У автоматики — D, как в таблице.
#[test]
fn button_keeps_its_limit_when_money_stays_on_the_wallet() {
    let n = |x: &str| x.parse::<Decimal>().unwrap();
    let (free, closed, mut x) = (Home::Costs(Decimal::ZERO), Home::NoWay("вход закрыт".into()), deal());
    let a = Choice { net: false, way: &closed, state: State::Same, broken: false, left: n("90.9") };
    for (limit, left, r) in [(Limit::Any(Some(floor("89.991"))), "50", true), (Limit::Any(Some(floor("89.991"))), "90", false), (Limit::Least(n("88")), "50", false)] {
        x.sale_for.limit = limit;
        let b = Choice { net: true, way: &free, state: State::Free, broken: false, left: n(left) };
        let (first, why) = pick(&x, "USDC", (&a, a.left), (&b, b.left));
        assert_eq!(first, r, "{left}");
        let want = "за USDT сейчас 50 — ниже показанного; USDC домой сама не уедет и останется на кошельке DEX: вход закрыт";
        assert_eq!(why.as_deref() == Some(want), r, "{why:?}");
    }
    // D откатилась, цена её та же: снова R — и слова те же. Автоматике их говорить некому.
    let b = Choice { net: true, way: &free, state: State::Same, broken: true, left: n("90") };
    for (limit, said) in [(Limit::Any(Some(floor("89.991"))), true), (Limit::Least(n("88")), false)] {
        x.sale_for.limit = limit;
        let (first, why) = pick(&x, "USDC", (&a, a.left), (&b, b.left));
        assert_eq!((first, why.is_some_and(|w| w.ends_with("USDC домой сама не уедет и останется на кошельке DEX: вход закрыт"))), (true, said));
    }
    // Предела ещё нет: «ниже показанного» было бы неправдой.
    x.sale_for.limit = Limit::Any(None);
    let b = Choice { net: true, way: &free, state: State::Free, broken: false, left: n("91.5") };
    let why = pick(&x, "USDC", (&a, a.left), (&b, b.left)).1.unwrap();
    assert!(why.starts_with("за USDT сейчас 91.5 — сравнить не с чем; USDC домой"), "{why}");
}

/// Кто продаёт: кнопка после автоматики начинает с чистой памяти, её повтор память не трогает, а автоматика после кнопки судит по своему порогу. У сделки с одной валютой памяти нет.
#[test]
fn memory_belongs_to_the_one_who_sells() {
    let all = vec![Refused { net: false, worst: Some(Decimal::ONE), price: false, part: None }];
    let mut x = deal();
    (x.sale_for.limit, x.sale_for.refused) = (Limit::Least(Decimal::ONE), all.clone());
    who(&mut x, false);
    assert_eq!((&x.sale_for.limit, &x.sale_for.refused), (&Limit::Least(Decimal::ONE), &all));
    who(&mut x, true);
    assert_eq!((&x.sale_for.limit, x.sale_for.refused.len()), (&Limit::Any(None), 0));
    (x.sale_for.limit, x.sale_for.refused) = (Limit::Any(Some(floor("1"))), all.clone());
    who(&mut x, true);
    assert_eq!((&x.sale_for.limit, &x.sale_for.refused), (&Limit::Any(Some(floor("1"))), &all));
    who(&mut x, false);
    assert_eq!((&x.sale_for.limit, &x.sale_for.refused), (&Limit::Profit, &all));
    x.cash = None;
    x.sale_for = SaleFor::default();
    who(&mut x, true);
    assert_eq!(x.sale_for, SaleFor::default());
}

/// Порог — чистая выручка: затраты продажи вычтены, откуда бы их ни назвали. Граница 89 при затратах 1 — это 88. Остаток после продажи прежнего порога не держит.
#[test]
fn threshold_is_net_of_the_sale_costs() {
    let n = |x: &str| x.parse::<Decimal>().unwrap();
    let mut x = deal();
    x.qty = Decimal::ONE;
    let q = Quote { avg_price: n("90"), ..quote() };
    let bound = Remeasure { floor: n("89"), tax_seen_pct: None, any_executor: false, limit: None, shown: false };
    take(&mut x, &q, Some(&bound), Some(n("89")), false);
    assert_eq!(x.sale_for.limit, Limit::Least(n("88")));
    valued(&mut x, n("89"));
    take(&mut x, &q, Some(&bound), None, false);
    assert_eq!(x.sale_for.limit, Limit::Least(n("88")), "выручку назвала продажа по рынку");
    sold(&mut x, &Cash::Base);
    assert_eq!(x.sale_for.limit, Limit::Profit);
    x.sale_for.button = true;
    sold(&mut x, &Cash::Base);
    assert_eq!(x.sale_for.limit, Limit::Any(None), "остаток кнопки — без порога, но и без согласия на любую цену");
}

/// «Не настроено» — только если так ответили обе.
#[test]
fn sale_stops_only_when_both_are_not_configured() {
    let set = || OpError::not_configured("нет в списке".into());
    let old = || OpError::from("данные устарели".to_string());
    for (no, e, stops) in [(set(), set(), true), (set(), old(), false), (old(), set(), false)] {
        let both = neither(&deal(), no, e);
        assert_eq!(both.code == Some(ErrorCode::NotConfigured), stops);
        assert!(both.message.contains("; за USDT: "), "{}", both.message);
    }
}

/// Монета лежит на бирже, своя пара — основная.
fn on_exchange() -> Deal {
    let mut x = deal();
    (x.direction.sell_on, x.at) = (VenueId("mexc".into()), VenueId("mexc".into()));
    x.cash.as_mut().unwrap().dex_out = None;
    x
}

fn in_usdc() -> Quote {
    let raw = RawQuote { cash: Cash::Named("USDC".into()), avg_price: Decimal::TWO, cur: "USDC".into(), costs: vec![], unit: None, why: None, home: None };
    Quote { raw: Some(Box::new(raw)), ..quote() }
}

/// Ордер — в пару своей котировки; новый ордер выбирает её заново; исполненный и отклонённый её стирают; на другой площадке она не значит ничего. У продажи на DEX её нет.
#[test]
fn order_goes_to_the_pair_of_its_quote() {
    let usdc = Cash::Named("USDC".into());
    let mut x = on_exchange();
    take(&mut x, &in_usdc(), None, None, false);
    assert_eq!(sold_at(&x), usdc);
    let mut there = x.clone();
    there.at = VenueId("bingx".into());
    assert_eq!(sold_at(&there), Cash::Base, "монету увезли");
    head_for(&mut x, &quote());
    assert_eq!(sold_at(&x), Cash::Base);
    for end in [|x: &mut Deal| sold(x, &Cash::Named("USDC".into())), |x: &mut Deal| assert!(ended::<()>(x, &Err(OpError::from("отказ".to_string()))).is_some())] {
        head_for(&mut x, &in_usdc());
        end(&mut x);
        assert_eq!((sold_at(&x), &x.sale_for.pair), (Cash::Base, &None));
    }
    let mut dex = deal();
    take(&mut dex, &quote(), None, None, false);
    assert_eq!((sold_at(&dex), &dex.sale_for.pair), (Cash::Base, &None));
    // Своя пара — USDC: котировка в ней памяти не просит.
    let mut own = on_exchange();
    own.direction.sell_cash = usdc.clone();
    take(&mut own, &in_usdc(), None, None, false);
    assert_eq!((sold_at(&own), own.sale_for == SaleFor::default()), (usdc, true));
}

/// Своя пара — USDC, другая — к USDT, а USDT и есть валюта сети: перевода у её котировки нет, и пару называет метка самой котировки. Основная валюта, названная тикером, — та же пара.
#[test]
fn pair_of_the_network_currency_is_named_by_the_quote() {
    let (usdc, usdt) = (Cash::Named("USDC".into()), Cash::Named("USDT".into()));
    let mut x = on_exchange();
    x.direction.sell_cash = usdc.clone();
    x.cash.as_mut().unwrap().main = vec![(x.at.clone(), "USDT".into())];
    take(&mut x, &quote(), None, None, false);
    assert_eq!((sold_at(&x), &x.sale_for.pair), (Cash::Base, &Some((x.at.clone(), Cash::Base))));
    assert!(one_pair(&x, &Cash::Base, &usdt) && one_pair(&x, &usdt, &Cash::Base) && !one_pair(&x, &usdt, &usdc) && !one_pair(&x, &Cash::Base, &usdc));
    x.direction.sell_cash = Cash::Base;
    head_for(&mut x, &Quote { cash: usdt, ..quote() });
    assert_eq!((sold_at(&x), &x.sale_for.pair), (Cash::Base, &None));
}

/// Ордер в другой паре кончился ничем — пары в памяти нет, чем бы он ни кончился; исход неизвестен — остаётся. Отклонила биржа — в этой сделке пара больше не берётся; сбой, лимит, ключ, нехватка и ушедший
/// ордер — не о ней.
#[test]
fn pair_turned_down_by_the_exchange_is_remembered() {
    use ErrorCode::*;
    let usdc = Cash::Named("USDC".into());
    for (code, sent, kept) in [
        (Some(OrderRejected), false, true),
        (Some(PriceOutOfRange), false, true),
        (Some(InsufficientPermissions), false, true),
        (Some(NotApplicable), false, true),
        (Some(OrderRejected), true, false),
        (Some(RateLimited), false, false),
        (Some(StaleData), false, false),
        (Some(Timeout), false, false),
        (Some(InvalidCredentials), false, false),
        (Some(InsufficientBalance), false, false),
        (Some(OrderNotFilled), false, false),
        (Some(QueueHalted), false, false),
        (None, false, false),
    ] {
        let e = OpError { code, sent, ..OpError::from("составлено".to_string()) };
        let mut x = on_exchange();
        take(&mut x, &in_usdc(), None, None, false);
        let pair = ended::<()>(&mut x, &Err(e.clone())).unwrap();
        assert_eq!((&pair, &x.sale_for.pair), (&(x.at.clone(), usdc.clone()), &None), "{code:?}");
        assert_eq!(deny(&mut x, pair, &e), kept, "{code:?}, ушёл: {sent}");
        assert_eq!(x.sale_for.denied(&x.at, &usdc), kept, "{code:?}, ушёл: {sent}");
        assert!(!x.sale_for.denied(&x.at, &Cash::Base) && !x.sale_for.denied(&VenueId("bingx".into()), &usdc));
        // Своя пара, и сделка без снимка валют: отмечать нечего, текст ошибки прежний.
        for bare in [false, true] {
            let mut own = on_exchange();
            own.cash = own.cash.filter(|_| !bare);
            take(&mut own, &quote(), None, None, false);
            assert_eq!(ended::<()>(&mut own, &Err(e.clone())), None);
            let mut told = e.clone();
            earlier(&own, &mut told);
            assert_eq!((&told.message, &own.sale_for), (&e.message, &SaleFor::default()), "{code:?}");
        }
    }
    let mut x = on_exchange();
    take(&mut x, &in_usdc(), None, None, false);
    let lost = OpError { code: Some(OutcomeUnknown), ..OpError::from("составлено".to_string()) };
    assert_eq!((ended::<()>(&mut x, &Err(lost)), ended(&mut x, &Ok(()))), (None, None));
    assert_eq!(sold_at(&x), usdc);
}

/// Показанное количество — с показанным путём домой, хотя он с тех пор подешевел: 89,1 − 0,63 = 88,47. У остатка в девять раз меньше — свой путь, 0,07: 9,9 − 0,07. Путь, посчитанный на 500 монет, остатку в 1000 не
/// подходит: берут показанный. Другая площадка — предела нет.
#[tokio::test]
async fn way_home_belongs_to_its_quantity() {
    let (core, _dex) = crate::core::closed_flow_tests::stand("way-qty").await;
    let n = |x: &str| x.parse::<Decimal>().unwrap();
    let mut x = deal();
    x.qty = n("9000");
    let told = SaleLeast { at: x.at.clone(), qty: n("9000"), gross: n("89.1"), costs: Decimal::ZERO, way: Some(n("0.63")), stays: false, plan: false };
    agree(&core, &mut x, Some(&told));
    let least = |x: &Deal, qty: &str| crate::core::shown_net::least(&core, x, n(qty));
    crate::core::shown_net::way(&core, &x, &Home::Costs(n("0.07")));
    assert_eq!(least(&x, "9000"), Some(n("88.47")));
    for (counted, qty, want) in [("1000", "1000", "9.83"), ("500", "1000", "9.27"), ("500", "9000", "88.47")] {
        let part = Deal { qty: n(counted), ..x.clone() };
        crate::core::shown_net::way(&core, &part, &Home::Costs(n("0.07")));
        assert_eq!(least(&x, qty), Some(n(want)), "путь на {counted}, продают {qty}");
    }
    x.at = VenueId("bingx".into());
    assert_eq!(least(&x, "9000"), None);
}
