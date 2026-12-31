//! Файл: tests/multicur_requests_770.rs
//! Что проверяет: решение 770, П4.4 — предпроверка и ордер в валюте пары: удержания вывода и свободное спрошены и сверены в валюте покупки, число
//! запросов — как у сделки в основной валюте; удержания, полученные в другой валюте, — отказ; нет K — отказ, а не «баланс не получен».
//! Проверка механизма, не запись: стенд двух пар tests/multicur_two_common, K = 0,5 — число человека, удержания СОСТАВЛЕНЫ.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_guard,multicur_two}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;
mod multicur_two_common;

use arb::core::costs::Calc;
use arb::core::deal::Deal;
use arb::core::precheck_balance::{self, Bal, Cand, Read};
use arb::core::precheck_fast::Opts;
use arb::core::{deal_cash, executor, limits, precheck, precheck_hint, precheck_sell, precheck_withdraw, proceeds_ledger, trade_ops};
use arb::core::types::*;
use arb::gateway::events::MarketEvent;
use deod_661_common::{COIN, asset, d, v};
use exec_range_common::alone;
use multicur_guard_common::way;
use multicur_two_common::{BASE, Two, until, usdc, ways};
use rust_decimal::Decimal;
use serde_json::json;

/// Предпроверка: одновременные запросы, баланс — перед расчётом.
fn fast(parallel: bool, balance: bool) -> Opts {
    Opts { parallel, balance: balance.then(Cand::default), ..Opts::default() }
}

async fn run(t: &Two, dir: &Direction, fast: Opts) -> Result<(Calc, Option<Bal>), String> {
    t.d1.till.money_asked.lock().unwrap().clear();
    Box::pin(precheck::run(t.core(), dir, false, fast, None)).await.map(|(c, _, bal)| (c, bal))
}

fn asked(t: &Two) -> Vec<String> {
    t.d1.till.money_asked.lock().unwrap().clone()
}

/// На бирже удержано `amount` монеты `asset`.
fn hold(t: &Two, asset: &str, amount: &str) {
    let item = HoldItem { asset: asset.into(), amount: d(amount), reason: "составлено".into() };
    *t.d1.till.hold.lock().unwrap() = Some(WithdrawHold::of(vec![item]));
}

const MODES: [(bool, bool); 4] = [(false, false), (false, true), (true, false), (true, true)];

/// План берёт 100 USDT (предел сделки) — это 200 USDC. Свободно 250 USDC: удержано 30 — хватает, 60 — нет. Сравнение с числом в валюте сети
/// (125 и 100) отказало бы и при 30, а суммы покупки 100 с сырыми 250 пропустило бы и 60.
#[test]
fn withdraw_hold_is_own_currency() {
    alone(async {
        let t = Two::new("req-hold").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let dir = ways(usdc(), BASE);
        for (parallel, balance) in MODES {
            let what = format!("одновременно {parallel}, баланс перед расчётом {balance}");
            hold(&t, "USDC", "30");
            let (c, _) = run(&t, &dir, fast(parallel, balance)).await.unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(c.own_spend_max() > d("190") && c.own_spend_max() <= d("200"), "{what}: {}", c.own_spend_max());
            assert_eq!(c.own_spend_max() * d("0.5"), c.spend_max, "{what}");
            assert!(asked(&t).contains(&"удержания USDC".to_string()), "{what}: {:?}", asked(&t));
            hold(&t, "USDC", "60");
            let why = run(&t, &dir, fast(parallel, balance)).await.unwrap_err();
            assert!(why.contains("можно вывести 250 − 60 = 190 USDC меньше покупки"), "{what}: {why}");
            // Удержан USDT: по K это вдвое больше USDC.
            hold(&t, "USDT", "15");
            run(&t, &dir, fast(parallel, balance)).await.unwrap_or_else(|e| panic!("{what}: {e}"));
            hold(&t, "USDT", "30");
            let why = run(&t, &dir, fast(parallel, balance)).await.unwrap_err();
            assert!(why.contains("можно вывести 250 − 60.0 = 190.0 USDC меньше покупки"), "{what}: {why}");
        }
    });
}

/// Удержана монета: её цена в валюте сети делится на K валюты покупки.
#[test]
fn held_coin_is_valued_in_own_currency() {
    alone(async {
        let t = Two::new("req-coin").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let held = async |dir: Direction, free: &str| {
            hold(&t, COIN, "400000");
            let why = run(&t, &dir, fast(false, false)).await.unwrap_err();
            let (_, tail) = why.split_once(&format!("можно вывести {free} − ")).unwrap_or_else(|| panic!("{why}"));
            d(tail.split(' ').next().unwrap())
        };
        let (own, base) = (held(ways(usdc(), BASE), "250").await, held(way(), "500").await);
        assert!(own > d("0") && (own - base * d("2")).abs() <= d("0.0002"), "{own} USDC и {base} USDT");
    });
}

/// Покупка за вторую валюту спрашивает у биржи то же и в том же порядке, что покупка за основную; удержания — о своей валюте.
#[test]
fn two_currencies_same_calls() {
    alone(async {
        let t = Two::new("req-calls").await;
        *t.d1.till.usdc.lock().unwrap() = d("1000");
        for (parallel, balance) in MODES {
            for held in [false, true] {
                *t.d1.till.hold.lock().unwrap() = None;
                let mut calls = vec![];
                for (dir, cur) in [(way(), "USDT"), (ways(usdc(), BASE), "USDC")] {
                    if held {
                        hold(&t, cur, "1");
                    }
                    run(&t, &dir, fast(parallel, balance)).await.unwrap();
                    let all = asked(&t);
                    assert_eq!(all.iter().filter(|x| **x == format!("удержания {cur}")).count(), 1, "{all:?}");
                    calls.push(all.iter().map(|x| x.replace(cur, "валюта")).collect::<Vec<_>>());
                }
                assert_eq!(calls[0], calls[1], "одновременно {parallel}, баланс {balance}, удержано {held}");
                assert_eq!(calls[0].len(), if balance || held { 2 } else { 1 }, "{calls:?}");
            }
        }
    });
}

/// Удержания спрошены в одной валюте, а план покупает за другую: чужие суммы не сравниваются — ни «пусто», ни число.
#[test]
fn foreign_hold_is_refused() {
    alone(async {
        let t = Two::new("req-foreign").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let (core, a) = (t.core(), v("bingx"));
        let (second, _) = run(&t, &ways(usdc(), BASE), fast(false, false)).await.unwrap();
        let (main, _) = run(&t, &way(), fast(false, false)).await.unwrap();
        for held in [false, true] {
            if held {
                hold(&t, "USDT", "1");
            }
            // Вне области покупки — основная валюта.
            let got = precheck_withdraw::fetch(core, &a, true).await.unwrap_or_else(|e| panic!("{e}"));
            let why = precheck_withdraw::settle(core, &a, got, &second, None).await.unwrap_err();
            assert!(why.contains("не в валюте покупки"), "{why}");
            let got = precheck_withdraw::fetch(core, &a, true).await.unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(precheck_withdraw::settle(core, &a, got, &main, None).await, Ok(()));
        }
    });
}

/// Прочитанный баланс: в валюте сети — для расчёта, как у биржи — для ордера; верен и до первого расчёта. Нет K — отказ с причиной, хотя биржа баланс отдала.
#[test]
fn free_is_known_in_both_currencies() {
    alone(async {
        let t = Two::new("req-free").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let dir = ways(usdc(), BASE);
        let got = precheck_balance::read(t.core(), &dir, None).await.unwrap();
        assert_eq!(got, Read::Got { free: d("125"), quote: "USDT".into(), own: d("250") });
        let got = precheck_balance::read(t.core(), &way(), None).await.unwrap();
        assert_eq!(got, Read::Got { free: d("500"), quote: "USDT".into(), own: d("500") });
        t.d1.r.s.set("venue.quote_k", Some("bingx"), json!([])).await;
        let gone = || t.core().inner.cash_rates.all().get(&v("bingx")).is_none_or(|m| !m.contains_key("USDC"));
        until("K снят", gone).await;
        assert_eq!(precheck_balance::read(t.core(), &dir, None).await.unwrap_err(), "нет K для USDC на BingX");
    });
}

/// Удержана третья монета, а курса валюты покупки нет: её цена в валюте сети к суммам в USDC не прибавляется — отказ (судья, С1). Проверка — та, что идёт
/// и без чтения баланса перед расчётом. Удержание в самой валюте покупки курса не требует.
#[test]
fn held_coin_without_rate_is_refused() {
    alone(async {
        let t = Two::new("req-no-rate").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let dir = ways(usdc(), BASE);
        let (c, _) = run(&t, &dir, fast(false, false)).await.unwrap();
        let ask = async |asset: &str| {
            hold(&t, asset, "1");
            precheck_withdraw::check(t.core(), &dir, &c).await
        };
        assert_eq!((ask(COIN).await, ask("USDC").await), (Ok(()), Ok(())));
        let set = async |name: &str, at: &str, x: serde_json::Value| t.d1.r.s.set(name, Some(at), x).await;
        // K снят.
        set("venue.quote_k", "bingx", json!([])).await;
        until("K снят", || t.core().inner.cash_rates.all().get(&v("bingx")).is_none_or(|m| !m.contains_key("USDC"))).await;
        let why = ask(COIN).await.unwrap_err();
        assert!(why.contains("стоимость в USDC неизвестна (нет K для USDC на BingX)"), "{why}");
        assert_eq!(ask("USDC").await, Ok(()));
        // Курсов нет совсем: валюта сети не известна — у площадки DEX нет сети.
        let core = t.core();
        core.inner.deps.settings.set("dex.net_currency", arb::settings::scope::Scope::Venue("bsc_dex".into()), None, "тест").await.unwrap();
        assert!(arb::core::net_cash::of_dir(core, &dir).is_err());
        let why = ask(COIN).await.unwrap_err();
        assert!(why.contains("курсов валют нет"), "{why}");
        assert_eq!(ask("USDC").await, Ok(()));
    });
}

/// Покупка плана `c` так, как её ставит исполнитель. Возвращает: запрос, дошедший до биржи, или текст отказа.
async fn bought(t: &Two, dir: &Direction, c: &Calc, cap: &str, own: Option<Decimal>) -> Result<TradeRequest, String> {
    let before = t.d1.till.buys.lock().unwrap().len();
    let r = trade_ops::buy(t.core(), "770-BUY", dir, c, Some(c.own_buy_worst()), (d(cap), own), &mut vec![]).await;
    let mut all = t.d1.till.buys.lock().unwrap().split_off(before);
    match r {
        Ok(_) => Ok(all.pop().expect("ордер")),
        Err(e) => {
            assert!(all.is_empty(), "отказ — без ордера");
            Err(e.message)
        }
    }
}

/// Ордер покупки: пара — своя, лимит — худший уровень этой пары, а не он же в валюте сети. При K = 0,5 лимит в валюте сети был бы вдвое ниже рынка.
#[test]
fn order_limit_is_own_price() {
    alone(async {
        let t = Two::new("req-limit").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        for (dir, note) in [(ways(usdc(), BASE), " USDC"), (way(), "")] {
            let (c, _) = run(&t, &dir, fast(false, false)).await.unwrap();
            let req = bought(&t, &dir, &c, "100", None).await.unwrap();
            assert_eq!((&req.cash, req.worst_price.get(), req.qty), (&dir.buy_cash, d("0.0081"), c.qty));
            // Хронология: обе цены — в валюте пары; тикер — только у пары не к валюте сети.
            let avg = c.buy_quote.own_price();
            assert!(avg.get() > d("0.0080") && avg.get() < d("0.0081"), "{avg}");
            assert_eq!(executor::limit_note(&c), format!("Лимит покупки = худший уровень плана 0.0081{note} (план avg {avg}{note})"));
        }
    });
}

/// Предел ордера — в валюте пары: меньшее из бюджета по K плана и сырого свободного. 100 USDT — это 200 USDC.
#[test]
fn cap_is_checked_in_own() {
    alone(async {
        let t = Two::new("req-cap").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let dir = ways(usdc(), BASE);
        let (c, _) = run(&t, &dir, fast(false, false)).await.unwrap();
        assert!(c.own_spend_max() > d("190"));
        assert_eq!(c.own_rate(), Ok(Some(("USDC", d("0.5")))));
        let fee = |cap: &str| arb::core::costs_types::order_cap(d(cap), c.own_spend_max(), c.own_spend_fee());
        for (cap, own, want) in [("100", None, "200"), ("100", Some(d("250")), "200"), ("100", Some(d("150")), "150"), ("90", Some(d("250")), "180")] {
            assert_eq!(c.own_order_cap(d(cap), own), Ok(fee(want)), "{cap} {own:?}");
        }
        bought(&t, &dir, &c, "100", Some(d("250"))).await.unwrap();
        for (cap, own) in [("100", Some(d("150"))), ("90", Some(d("250")))] {
            let why = bought(&t, &dir, &c, cap, own).await.unwrap_err();
            assert!(why.contains("больше бюджета"), "{why}");
        }
        // Валюта одна — прежний предел, свободное в него уже вошло.
        let (c, _) = run(&t, &way(), fast(false, false)).await.unwrap();
        assert_eq!((c.own_rate(), c.own_order_cap(d("100"), Some(d("1")))), (Ok(None), Ok(c.order_cap(d("100")))));
    });
}

/// Проверка ордера продажи на бирже: пара — направления, цена — её стакана.
#[test]
fn sale_request_is_for_its_pair() {
    alone(async {
        let t = Two::new("req-sale").await;
        for dir in [ways(BASE, usdc()), way()] {
            let c = t.calc(&dir, "9000").await;
            let req = precheck_sell::request(t.core(), &dir, &c).unwrap();
            assert_eq!((&req.cash, req.worst_price.get()), (&dir.sell_cash, d("0.0095")));
        }
    });
}

/// У плана нет курса второй валюты — ни в снимке курсов, ни снимка вовсе: предел остался бы в валюте сети, а цена — в валюте пары. Ордера нет, причина названа.
#[test]
fn no_rate_means_no_order() {
    alone(async {
        let t = Two::new("req-cap-rate").await;
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let dir = ways(usdc(), BASE);
        let (c, _) = run(&t, &dir, fast(false, false)).await.unwrap();
        let mut bare = c.clone();
        bare.cash = None;
        let why = bought(&t, &dir, &bare, "100", None).await.unwrap_err();
        assert!(why.contains("у плана нет курса валюты покупки — ордер не ставится"), "{why}");
        let mut empty = c.clone();
        empty.cash.as_mut().unwrap().unit.rates = arb::core::cash_unit::Rates::new("USDT", Default::default());
        let why = bought(&t, &dir, &empty, "100", None).await.unwrap_err();
        assert!(why.contains("нет K для USDC на BingX — ордер не ставится"), "{why}");
        assert!(executor::limit_note(&empty).ends_with(')'));
        // Валюта одна: курса нет и не нужно.
        let (mut c, _) = run(&t, &way(), fast(false, false)).await.unwrap();
        c.cash = None;
        bought(&t, &way(), &c, "100", None).await.unwrap();
    });
}

/// Подсказка объёма стареет от стакана своей пары: новый кадр пары к другой валюте её не трогает.
#[test]
fn hint_of_other_pair_is_stale() {
    alone(async {
        let t = Two::new("req-hint").await;
        t.with_dex();
        let frame = |cash: &Cash| {
            let mut book = t.d1.r.s.bingx.full(&asset(), Side::Sell).book;
            (book.cash, book.received_at) = (cash.clone(), chrono::Utc::now() + chrono::Duration::seconds(1));
            book.exchange_time = None;
            t.core().inner.market.write().unwrap().apply(MarketEvent::Book(book));
        };
        for (own, other) in [(usdc(), BASE), (BASE, usdc())] {
            let mut dir = ways(own.clone(), BASE);
            dir.sell_on = v("bsc_dex");
            let cx = t.cx(&dir);
            let now = || precheck_hint::stamp(t.core(), &cx).expect("стакан своей пары");
            let was = now();
            frame(&other);
            assert!(now() == was, "{own:?}: чужая пара");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            frame(&own);
            assert!(now() != was, "{own:?}: своя пара");
        }
    });
}

/// Списка валют у ядра нет (не прочитан или пуст), а покупка — за вторую валюту: K неизвестен, а не 1. Отказ, а не 250 USDC как 250 в валюте сети
/// (судья, С3). Основная валюта — прежнее число.
#[test]
fn unread_list_is_a_refusal() {
    alone(async {
        let t = Two { d1: multicur_guard_common::desk("req-unread").await };
        *t.d1.till.usdc.lock().unwrap() = d("250");
        let dir = ways(usdc(), BASE);
        let refused = async || {
            let all = [precheck_balance::read(t.core(), &dir, None).await.map(|_| ()).unwrap_err(), limits::buy_cap(t.core(), &dir, d("100"), None).await.map(|_| ()).unwrap_err()];
            assert!(all.iter().all(|e| e.contains("bingx: курс USDC неизвестен")), "{all:?}");
        };
        refused().await;
        // Список задан, но ядро его ещё не прочло: задача K не запущена.
        t.d1.r.s.set("venue.quote_list", Some("bingx"), json!(["USDT", "USDC"])).await;
        refused().await;
        let got = precheck_balance::read(t.core(), &way(), None).await.unwrap();
        assert_eq!(got, Read::Got { free: d("500"), quote: "USDT".into(), own: d("500") });
    });
}

/// У плана нет курсов, а пара — не к основной валюте: снимка сделки нет — ордера нет. Факт такой сделки в итог один к одному не входит, а помечается.
#[test]
fn second_currency_without_rates_is_never_one_to_one() {
    alone(async {
        let t = Two::new("req-bare").await;
        let mut c = t.calc(&way(), "9000").await;
        c.cash = None;
        for dir in [ways(usdc(), BASE), ways(BASE, usdc())] {
            let why = deal_cash::entry(t.core(), &dir, &c).unwrap_err();
            assert!(why.contains("курсов у плана нет"), "{why}");
        }
        assert!(deal_cash::entry(t.core(), &way(), &c).is_ok());
        let mut deal = Deal::new("770-BARE".into(), way(), json!({}), Decimal::ZERO);
        let price = |deal: &Deal, cash: &Cash| deal_cash::value(deal, &v("bingx"), cash, d("10")).map_err(|e| e.to_string());
        assert_eq!((price(&deal, &BASE), price(&deal, &usdc())), (Ok(d("10")), Err("нет K для USDC на BingX".into())));
        let mut r = deod_661_common::deal("770-FACT", "10", "10").buy.unwrap();
        (r.request.venue, r.request.cash) = (v("bingx"), usdc());
        deal_cash::bought(&mut deal, &r);
        assert_eq!((deal.invested, deal.uncounted.len()), (Decimal::ZERO, 1));
        (deal.cash, r.request.cash) = (None, BASE);
        deal_cash::bought(&mut deal, &r);
        assert_eq!((deal.invested, deal.uncounted.len()), (d("10"), 1));
    });
}

/// Выручка второй валюты у сделки без снимка: в итог не входит и помечается; основная — как есть.
#[test]
fn proceeds_without_rates_are_marked() {
    alone(async {
        // Списков валют нет: снимок у сделки не появится и при учёте.
        let t = Two { d1: multicur_guard_common::desk("req-proceeds").await };
        let mut deal = Deal::new("770-SOLD".into(), way(), json!({}), Decimal::ZERO);
        proceeds_ledger::add(t.core(), &mut deal, &v("poloniex"), &usdc(), d("10")).await;
        assert_eq!((deal.proceeds, deal.uncounted.len(), deal.cash.is_none()), (Decimal::ZERO, 1, true));
        assert!(deal.uncounted[0].contains("выручка 10 USDC"), "{:?}", deal.uncounted);
        proceeds_ledger::add(t.core(), &mut deal, &v("poloniex"), &BASE, d("10")).await;
        assert_eq!((deal.proceeds, deal.uncounted.len()), (d("10"), 1));
    });
}
