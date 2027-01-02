//! Файл: tests/multicur_ledger_770.rs
//! Что проверяет: решение 770, П8.1 — учёт сделки в двух валютах: вложено, выручка, комиссии и затраты возврата — в валюте сети D по K входа,
//! каждая сумма один раз; итог считается при закрытии и больше не меняется; разные валюты не складываются; комиссию называет биржа; чего не
//! посчитать — видно в сделке. Случаи Д1–Д13 проекта (раздел 5.3) — в части факта: проводки те же, что у executor.rs, relay.rs и sell.rs.
//! Проверка механизма, не запись: сделки и числа СОСТАВЛЕНЫ. Итоги Д1–Д13 посчитаны отдельно (Python Decimal, 40 знаков).
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_ledger_common, arb::core.

mod multicur_ledger_common;
mod multicur_net_common;
mod t533_common;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::{self, DealCash, Rate};
use arb::core::types::*;
use arb::core::{
    Core, cash_rate, cash_rate_job, cash_return_parts, deal_gas, deal_return_cost, drawdown_fact, drawdown_ledger, gas_stats, ledger, manual_feed, manual_own, manual_rows,
    proceeds_ledger, quotes, sell_slip,
};
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::settings::read::At;
use arb::settings::scope::Scope;
use multicur_ledger_common::{buy, coin, core, d, day, fill, go, journal, moved, sell, shown, swap};
use multicur_net_common::{BASE, Bot, ETHEREUM, big};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use t533_common::{set, v};

const B: Cash = Cash::Base;

fn cur(t: &str) -> Cash {
    Cash::Named(t.into())
}

/// Валюта продажи на DEX не за D: монета с адресом.
fn token(t: &str) -> Cash {
    Cash::Token(Box::new((t.into(), "0x00000000000000000000000000000000000000cc".parse().unwrap())))
}

/// Снимок входа: D, основные валюты площадок, K валют — одни на всех площадках.
fn entry(unit: &str, main: &[(&str, &str)], k: &[(&str, &str)]) -> Option<Box<DealCash>> {
    let at = "2026-12-29T00:00:00Z".parse().unwrap();
    let rate = |venue: &str, c: &str, x: &str| Rate { venue: v(venue), cur: c.into(), k: d(x), manual: false, at };
    Some(Box::new(DealCash {
        unit: unit.into(),
        buy: main[0].1.into(),
        k: main.iter().flat_map(|(m, _)| k.iter().map(move |(c, x)| rate(m, c, x))).collect(),
        main: main.iter().map(|(m, c)| (v(m), c.to_string())).collect(),
        sell: unit.into(),
        dex_out: None,
        back: None,
        goes: None,
        unpriced: Decimal::ZERO,
        closing: None, steps: vec![], ways: vec![], moved: None, priors: vec![], swapped: vec![],
    }))
}

/// K случаев Д1–Д13.
const K: [(&str, &str); 2] = [("USDC", "0.9990"), ("FDUSD", "0.9980")];

fn deal(id: &str, bot: &Bot, from: (&str, Cash), to: (&str, Cash)) -> Deal {
    let direction = Direction { asset: coin(Some(bot.chain())), buy_on: v(from.0), sell_on: v(to.0), buy_cash: from.1, sell_cash: to.1 };
    let mut x = Deal::new(id.into(), direction, json!({"sell_avg": "1.02"}), d("5"));
    x.dex_account = Some(DexAccountId("w".into()));
    x
}

fn cents(x: Decimal) -> Decimal {
    x.round_dp(2)
}

fn near(x: Decimal, want: &str) {
    assert_eq!(x.round_dp(8), d(want), "{x}");
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}");
}

/// Список валют биржи и K человека; ждёт, пока K в памяти.
async fn listed(core: &Core, venue: &str, main: &str, k: &str) {
    let at = || Scope::Venue(venue.into());
    // Основная валюта биржи со списком не меняется: её задают до списка.
    let now = core.inner.deps.settings.text("venue.quote_asset", At { venue: Some(venue), coin: None });
    if now.ok().as_deref() != Some(main) {
        set(core, "venue.quote_asset", at(), json!(main)).await;
    }
    set(core, "venue.quote_list", at(), json!(["USDT", "USDC"])).await;
    set(core, "venue.quote_k_manual", at(), json!(true)).await;
    set(core, "venue.quote_k", at(), json!([format!("USDC {k}")])).await;
    cash_rate_job::start(core).await;
    for _ in 0..500 {
        if core.inner.cash_rates.all().get(&v(venue)).and_then(|m| m.get("USDC")).is_some_and(|r| r.k == d(k)) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("K не пришёл");
}

/// Куплено за 1000 USDC, продано за 1001 USDT, K(USDC) = 1,001001: итог 0,00, а не +1,00.
#[test]
fn different_currencies_do_not_cancel() {
    big(async {
        let c = core(&ETHEREUM, "770-cancel", true).await;
        let mut x = deal("c1", &ETHEREUM, ("bingx", cur("USDC")), ("mexc", B));
        x.cash = entry("USDT", &[("bingx", "USDT"), ("mexc", "USDT")], &[("USDC", "1.001001")]);
        let a = coin(Some(ETHEREUM.chain()));
        buy(&c, &mut x, fill("bingx", &a, cur("USDC"), Side::Buy, "1000", "1", &[])).await;
        go(&c, &mut x, moved("bingx", "mexc", &a, "1000", "1000", None)).await;
        sell(&c, &mut x, fill("mexc", &a, B, Side::Sell, "1000", "1.001", &[])).await;
        ledger::finish(&c, &mut x, Step::Closed, "составлено").await;
        assert_eq!((x.invested, x.proceeds), (d("1001.001"), d("1001")));
        assert_eq!(x.result_usd.map(cents), Some(d("0.00")));
    });
}

/// Комиссия: валюта пары, сама монета, монета биржи — покупка и продажа X/USDC. Основная валюта биржи — USDT, D — тоже: 0,1 USDC = 0,0999 D.
#[test]
fn fee_ticker_of_second_pair() {
    big(async {
        let c = core(&ETHEREUM, "770-fee", true).await;
        let a = coin(Some(ETHEREUM.chain()));
        // Тикер, количество, в затратах D, сколько монет ушло. GT в стенде стоит 10 в основной валюте биржи.
        for (i, (ticker, amount, spent, coins)) in [("USDC", "0.1", "0.0999", "0"), ("USDT", "0.1", "0.1", "0"), ("XCOIN", "0.5", "0", "0.5"), ("GT", "0.02", "0.2", "0")]
            .into_iter()
            .enumerate()
        {
            let mut x = deal(&format!("f{i}"), &ETHEREUM, ("bingx", cur("USDC")), ("mexc", cur("USDC")));
            x.cash = entry("USDT", &[("bingx", "USDT"), ("mexc", "USDT")], &K);
            buy(&c, &mut x, fill("bingx", &a, cur("USDC"), Side::Buy, "100", "1", &[(ticker, amount)])).await;
            assert_eq!((x.invested, x.spent, x.qty), (d("99.9"), d(spent), d("100") - d(coins)), "покупка, {ticker}");
            x.spent = Decimal::ZERO;
            let had = x.qty;
            sell(&c, &mut x, fill("mexc", &a, cur("USDC"), Side::Sell, "50", "1", &[(ticker, amount)])).await;
            assert!(x.timeline.iter().any(|t| t.1.contains("50 по 1 USDC (")), "цена — с валютой пары: {:?}", x.timeline.last());
            assert_eq!((x.proceeds, x.spent, had - x.qty), (d("49.95"), d(spent), d("50") + d(coins)), "продажа, {ticker}");
            assert!(x.uncounted.is_empty());
        }
    });
}

/// Комиссия в валюте другой пары вычтена; баллы HTX названы в USDT — в D по K; монета не названа — видно в сделке, журнале и уведомлении.
#[test]
fn fee_of_other_currency_is_deducted() {
    big(async {
        let c = core(&BASE, "770-other", true).await;
        let a = coin(Some(BASE.chain()));
        let snap = || entry("USDC", &[("bingx", "USDC"), ("base_dex", "USDC")], &[("USDC", "0.5")]);
        let mut x = deal("o1", &BASE, ("bingx", cur("USDT")), ("base_dex", B));
        x.cash = snap();
        let mut r = fill("bingx", &a, cur("USDT"), Side::Buy, "100", "1", &[("USDC", "0.3"), ("USDT", "0.1"), ("HBPOINT", "7")]);
        r.fees[2].usd = Some(d("0.05"));
        buy(&c, &mut x, r).await;
        assert_eq!((x.invested, x.spent), (d("200"), d("0.3") + d("0.2") + d("0.1")));
        let mut x = deal("o2", &BASE, ("bingx", cur("USDT")), ("base_dex", B));
        x.cash = snap();
        buy(&c, &mut x, fill("bingx", &a, cur("USDT"), Side::Buy, "100", "1", &[("", "0.4")])).await;
        assert_eq!((x.spent, x.uncounted.as_slice()), (Decimal::ZERO, ["0.4 на BingX: монета не названа".to_string()].as_slice()));
        ledger::finish(&c, &mut x, Step::Closed, "составлено").await;
        assert!(arb::core::deal_text::closed(&x, "", None).contains("Итог неточный"));
        let log = journal(&c).await;
        assert!(log.iter().any(|l| l.contains("итог неточный — комиссия не учтена: 0.4 на BingX")), "{log:?}");
        assert!(serde_json::to_value(&x).unwrap()["uncounted"].is_array());
        // Третья монета без живой цены в итог не вошла — тоже неточный (М3).
        let mut x = deal("o4", &BASE, ("bingx", cur("USDT")), ("base_dex", B));
        x.cash = snap();
        buy(&c, &mut x, fill("bingx", &a, cur("USDT"), Side::Buy, "100", "1", &[("NOPE", "0.4")])).await;
        assert_eq!((x.spent, x.uncounted.as_slice()), (Decimal::ZERO, ["0.4 NOPE: нет живой цены".to_string()].as_slice()));
        // Бот с одной валютой: та же пометка; учёт прочих комиссий прежний.
        let mut x = deal("o3", &BASE, ("bingx", B), ("base_dex", B));
        buy(&c, &mut x, fill("bingx", &a, B, Side::Buy, "100", "1", &[("", "0.4"), ("USDC", "0.1")])).await;
        assert_eq!((x.spent, x.uncounted.len(), x.cash.is_none()), (d("0.1"), 1, true));
    });
}

/// Выручка — по частям (площадка, валюта): сырая сумма и она же в D. Разные валюты одной суммой не называются.
#[test]
fn cash_parts_written() {
    big(async {
        let c = core(&ETHEREUM, "770-parts", true).await;
        let a = coin(Some(ETHEREUM.chain()));
        let mut x = deal("p1", &ETHEREUM, ("ethereum_dex", B), ("mexc", B));
        x.cash = entry("USDT", &[("ethereum_dex", "USDT"), ("mexc", "USDT")], &K);
        for (cash, qty) in [(B, "600"), (cur("USDC"), "300"), (cur("USDC"), "100")] {
            sell(&c, &mut x, fill("mexc", &a, cash, Side::Sell, qty, "1", &[])).await;
        }
        let row = |quote: &str, raw: &str, ledger: &str| json!({"venue": "mexc", "quote": quote, "raw": raw, "ledger": ledger, "unpriced": "0"});
        assert_eq!(serde_json::to_value(&x.cash_parts).unwrap(), json!([row("USDT", "600", "600"), row("USDC", "400", "399.6000")]));
        assert_eq!(x.proceeds, d("999.6"));
        let e = proceeds_ledger::cash(&x).unwrap_err();
        assert!(e.contains("600 USDT") && e.contains("400 USDC"), "{e}");
        assert_eq!(proceeds_ledger::ledger_of(&x, &v("mexc"), Some("USDC"), d("200")), Some(d("199.8")));
        x.cash_parts.remove(0);
        x.proceeds = d("399.6");
        assert_eq!(proceeds_ledger::cash(&x), Ok(d("400")), "одна валюта — её сырая сумма");
        // Последние знаки деления на K — не вторая валюта (М5).
        x.proceeds += d("0.0000000000000000000000001");
        assert!(proceeds_ledger::cash(&x).is_ok());
        // Продано до появления снимка: выручка в D без части — тоже своя валюта.
        x.proceeds += d("50");
        let e = proceeds_ledger::cash(&x).unwrap_err();
        assert!(e.contains("50 USDT") && e.contains("400 USDC"), "{e}");
    });
}

/// Продано за USDC на mexc, а K там нет; закрытие не вышло.
async fn halted(c: &Core, id: &str) -> Deal {
    let a = coin(Some(ETHEREUM.chain()));
    let mut x = deal(id, &ETHEREUM, ("ethereum_dex", B), ("mexc", B));
    x.cash = entry("USDT", &[("ethereum_dex", "USDT"), ("mexc", "USDT")], &[]);
    buy(c, &mut x, swap(fill("ethereum_dex", &a, B, Side::Buy, "100", "0.9", &[("ETH", "0.0001")]), "0", "0")).await;
    go(c, &mut x, moved("ethereum_dex", "mexc", &a, "100", "100", None)).await;
    sell(c, &mut x, fill("mexc", &a, cur("USDC"), Side::Sell, "100", "1", &[])).await;
    assert_eq!((x.proceeds, x.cash_parts[0].unpriced), (Decimal::ZERO, d("100")));
    ledger::finish(c, &mut x, Step::Closed, "составлено").await;
    assert_eq!((x.step, x.result_usd), (Step::Halted, None));
    x
}

fn now(c: &Core, id: &str) -> Deal {
    c.deals().into_iter().find(|y| y.id == id).unwrap()
}

/// Ждёт, пока сделку закроет сам бот; итог — 99,9 − 90 − 0,3.
async fn closes(c: &Core, id: &str) {
    for _ in 0..500 {
        if now(c, id).step == Step::Closed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let x = now(c, id);
    assert_eq!((x.step, x.proceeds, x.cash_parts[0].unpriced), (Step::Closed, d("99.9"), Decimal::ZERO), "{:?}", x.timeline.last());
    assert_eq!(x.result_usd, Some(d("99.9") - d("90") - d("0.3")));
    assert!(x.cash.as_ref().unwrap().closing.is_none());
    let ends = x.timeline.iter().filter(|t| t.1.contains("составлено; K валюты получен")).count();
    assert_eq!(ends, 1, "закрыта один раз, с прежней причиной: {:?}", x.timeline);
}

/// K при продаже нет: сумма ждёт, 1:1 её никто не считает, причина видна. K этой валюты появился — сделка закрылась сама, без человека.
#[test]
fn sale_without_rate_closes_when_rate_comes() {
    big(async {
        let c = core(&ETHEREUM, "770-wait", true).await;
        let x = halted(&c, "w1").await;
        assert!(drawdown_on(&x, "mexc").is_zero());
        assert!(x.timeline.iter().any(|t| t.1.contains("нет K для USDC") && t.1.contains("закроется сама")), "{:?}", x.timeline);
        assert!(!x.is_open() && c.inner.exposure.lock().unwrap().per_coin.is_empty(), "лимита не держит");
        // Выручка видна на карточке; второй раз её не записать: принимается только 0 (критик П8.1, О1).
        let card = manual_feed::halted_record_ask(&x, &manual_own::sold_text::Ask::of(&c, &x));
        assert!(card.text.contains("Выручка записана, ждём K") && card.text.contains("100.00 USDC на MEXC"), "{}", card.text);
        let ask = card.buttons.iter().find(|b| b.code == "sold_man").and_then(|b| b.input.clone()).unwrap();
        assert!(ask.contains("100.00 USDC на MEXC") && ask.contains("только 0"), "{ask}");
        let e = manual_own::sold::sold_manually(&c, "w1", ("100", None), Some(&v("mexc")), "тест").await.unwrap_err();
        assert!(e.contains("100.00 USDC на MEXC уже записана, ждём K"), "{e}");
        assert_eq!((now(&c, "w1").step, now(&c, "w1").human_sales.len(), now(&c, "w1").proceeds), (Step::Halted, 0, Decimal::ZERO));
        // Нажатие человека без K ничего не портит: сделка ждёт дальше.
        manual_own::sold::sold_manually(&c, "w1", ("0", None), Some(&v("mexc")), "тест").await.unwrap();
        // Другую человек взял себе — она уже не ждёт.
        let mut taken = halted(&c, "w2").await;
        ledger::finish(&c, &mut taken, Step::TakenOver, "взял человек").await;
        let h = ManualHolding { id: "h2".into(), deal_id: "w2".into(), venue: v("mexc"), asset: taken.direction.asset.clone(), qty: d("1"), reason: "тест".into(), taken_at: chrono::Utc::now() };
        c.inner.holdings.lock().unwrap().insert("h2".into(), (h, taken));
        // Третья остановлена по другой причине, монет нет, K ей хватает: её разбирает человек, K тут ни при чём.
        let mut other = deal("w3", &ETHEREUM, ("ethereum_dex", B), ("mexc", B));
        other.cash = entry("USDT", &[("ethereum_dex", "USDT"), ("mexc", "USDT")], &K);
        ledger::finish(&c, &mut other, Step::Halted, "исход неизвестен").await;
        // K пришёл у другой биржи — не о ней.
        listed(&c, "bingx", "USDT", "0.5").await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!((now(&c, "w1").step, now(&c, "w1").result_usd), (Step::Halted, None));
        // Паузу направления поставила остановка; закрытие по приходу K второй не ставит (О2). Срок паузы у стенда не задан: каждая — запись.
        let pauses = async || journal(&c).await.iter().filter(|l| l.contains("signal.route_cooldown_s")).count();
        let had = pauses().await;
        assert!(had > 0);
        listed(&c, "mexc", "USDT", "0.999").await;
        closes(&c, "w1").await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(pauses().await, had);
        // Взятую человеком бот не закрывает, но K пришёл — её оценка с выручкой снова в итоге дня (П5.2).
        let w2 = now(&c, "w2");
        assert_eq!((w2.step, w2.proceeds, w2.result_usd, w2.provisional_usd), (Step::TakenOver, d("99.9"), None, Some(d("9.6"))));
        assert_eq!(now(&c, "w3").step, Step::Halted);
        // Следующий K записанного не меняет.
        listed(&c, "mexc", "USDT", "0.5").await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(now(&c, "w1").proceeds, d("99.9"));
    });
}

/// Список валют убран, а K бирже взять неоткуда: карточка и вопрос говорят, что сделать; список на месте — просто ждём. Сделали — сделка закрылась.
#[test]
fn removed_list_without_rate_tells_what_to_do() {
    big(async {
        let c = core(&ETHEREUM, "770-advice", true).await;
        let at = || Scope::Venue("mexc".into());
        set(&c, "venue.quote_list", at(), json!(["USDT", "USDC"])).await;
        set(&c, "venue.quote_k_manual", at(), json!(true)).await;
        let x = halted(&c, "w1").await;
        cash_rate_job::start(&c).await;
        until("причина названа", || !c.inner.cash_rates.whys().is_empty()).await;
        let card = || manual_feed::halted_record_ask(&x, &manual_own::sold_text::Ask::of(&c, &x));
        assert!(!card().text.contains("верните"), "{}", card().text);
        c.inner.deps.settings.set("venue.quote_list", at(), None, "тест").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(quotes::need_k(&c, &v("mexc")), ["USDC"], "сделка без монет держит свою валюту: K для неё ищут и без списка");
        let advice = "верните USDC в список валют MEXC и задайте K";
        assert!(card().text.contains(advice), "{}", card().text);
        assert!(card().buttons.iter().any(|b| b.disabled.as_deref().is_some_and(|w| w.contains(advice))), "{:?}", card().buttons);
        assert!(card().buttons.iter().any(|b| b.input.as_deref().is_some_and(|w| w.contains(advice))));
        listed(&c, "mexc", "USDT", "0.999").await;
        closes(&c, "w1").await;
    });
}

/// Сделку взял человек, список валют убран: K для неё уже никто не ищет — карточка говорит, что сделать; список на месте — молчит (критик П5.2, М2).
#[test]
fn taken_deal_tells_how_to_get_rate() {
    big(async {
        let c = core(&ETHEREUM, "770-advice-taken", true).await;
        let at = || Scope::Venue("mexc".into());
        set(&c, "venue.quote_list", at(), json!(["USDT", "USDC"])).await;
        let mut x = halted(&c, "w1").await;
        ledger::finish(&c, &mut x, Step::TakenOver, "взял человек").await;
        let h = ManualHolding { id: "h1".into(), deal_id: "w1".into(), venue: v("mexc"), asset: x.direction.asset.clone(), qty: d("1"), reason: "тест".into(), taken_at: chrono::Utc::now() };
        let card = || manual_rows::holding_record_ask(&h, &manual_own::sold_text::Ask::of(&c, &x)).text;
        assert!(!card().contains("верните"), "{}", card());
        c.inner.deps.settings.set("venue.quote_list", at(), None, "тест").await.unwrap();
        assert!(card().contains("верните USDC в список валют MEXC и задайте K"), "{}", card());
    });
}

/// Бот перезапущен, K уже есть: сделка закрывается при запуске, после подъёма K.
#[test]
fn waiting_sale_closes_after_restart() {
    big(async {
        let was = core(&ETHEREUM, "770-wait-was", true).await;
        let x = halted(&was, "w1").await;
        let c = core(&ETHEREUM, "770-wait-next", true).await;
        listed(&c, "mexc", "USDT", "0.999").await;
        arb::core::persist::save_deal(&c.inner.deps.db, &x).await.unwrap();
        let again = Core::start(c.inner.deps.clone()).await;
        closes(&again, "w1").await;
    });
}

/// Выручка сделки на счёте биржи — как её видит просадка.
fn drawdown_on(x: &Deal, venue: &str) -> Decimal {
    let pl = drawdown_fact::Place { venue: v(venue), acc: x.dex_account.clone(), dex: false, others: vec![] };
    drawdown_ledger::on_place(x, &pl, "USDT")
}

/// Биржи в плане не было (Д10): её K дописан один раз и потом не меняется; список валют удалён (М5) — сделка считает по своему.
#[test]
fn third_venue_learns_once_and_list_removal_changes_nothing() {
    big(async {
        let c = core(&ETHEREUM, "770-learn", true).await;
        let a = coin(Some(ETHEREUM.chain()));
        listed(&c, "bingx", "USDT", "0.999").await;
        listed(&c, "mexc", "USDC", "0.998").await;
        let mut x = deal("l1", &ETHEREUM, ("bingx", B), ("ethereum_dex", B));
        x.cash = entry("USDT", &[("bingx", "USDT"), ("ethereum_dex", "USDT")], &K);
        deal_cash::learn(&c, &mut x, &v("mexc"));
        let k = |x: &Deal| x.cash.as_ref().unwrap().k.iter().find(|r| r.venue == v("mexc") && r.cur == "USDC").map(|r| r.k);
        assert_eq!((k(&x), deal_cash::name(&x, &v("mexc"), &B)), (Some(d("0.998")), Some("USDC".into())));
        listed(&c, "mexc", "USDC", "0.5").await;
        deal_cash::learn(&c, &mut x, &v("mexc"));
        assert_eq!(k(&x), Some(d("0.998")));
        for venue in ["bingx", "mexc"] {
            let s = &c.inner.deps.settings;
            s.set("venue.quote_list", Scope::Venue(venue.into()), None, "тест").await.unwrap();
        }
        sell(&c, &mut x, fill("mexc", &a, B, Side::Sell, "100", "1", &[("USDC", "0.1"), ("GT", "0.02")])).await;
        // GT: 10 в основной валюте биржи-источника (bingx, USDT).
        assert_eq!((x.proceeds, x.spent), (d("99.8"), d("0.0998") + d("0.2")));
        // Список — только у третьей биржи: снимок появляется с ней, а не раньше.
        listed(&c, "bingx", "USDT", "0.999").await;
        let mut y = deal("l3", &ETHEREUM, ("ethereum_dex", B), ("mexc", B));
        deal_cash::learn(&c, &mut y, &v("mexc"));
        assert!(y.cash.is_none());
        deal_cash::learn(&c, &mut y, &v("bingx"));
        assert_eq!(deal_cash::value(&y, &v("bingx"), &cur("USDC"), d("10")), Ok(d("9.99")));
        c.inner.deps.settings.set("venue.quote_list", Scope::Venue("bingx".into()), None, "тест").await.unwrap();
        // Списков нет ни у кого, снимка у сделки нет — он не появляется.
        let mut y = deal("l2", &ETHEREUM, ("bingx", B), ("ethereum_dex", B));
        deal_cash::learn(&c, &mut y, &v("mexc"));
        assert!(y.cash.is_none());
    });
}

/// K валюты дописан позже K самой D: отношение — нынешнее, а не из двух моментов (М6).
#[test]
fn late_rate_keeps_its_ratio() {
    big(async {
        let c = core(&BASE, "770-late-k", true).await;
        listed(&c, "mexc", "USDC", "0.8").await;
        set(&c, "venue.quote_list", Scope::Venue("mexc".into()), json!(["USDC", "USDT", "FDUSD"])).await;
        set(&c, "venue.quote_k", Scope::Venue("mexc".into()), json!(["USDC 0.8", "FDUSD 0.6"])).await;
        until("K(FDUSD)", || c.inner.cash_rates.all().get(&v("mexc")).is_some_and(|m| m.contains_key("FDUSD"))).await;
        let mut x = deal("m6", &BASE, ("mexc", B), ("base_dex", B));
        x.cash = entry("USDC", &[("mexc", "USDC"), ("base_dex", "USDC")], &[("USDC", "0.5")]);
        deal_cash::learn(&c, &mut x, &v("mexc"));
        assert_eq!(deal_cash::value(&x, &v("mexc"), &cur("FDUSD"), d("10")), Ok(d("7.5")), "0,6 / 0,8");
        assert_eq!(deal_cash::value(&x, &v("mexc"), &cur("USDT"), d("10")), Ok(d("20")), "записанное прежнее: 1 / 0,5");
    });
}

/// Список валют убрали, а сделка в другой валюте не кончилась: её K держится, и ждущая сделка закрывается; кончилась — K больше не нужен
/// (критики П1.2, М5; П8.1, М2).
#[test]
fn removed_list_keeps_rate_for_running_deals() {
    big(async {
        let c = core(&ETHEREUM, "770-unlist", true).await;
        listed(&c, "mexc", "USDT", "0.999").await;
        let mut x = deal("h1", &ETHEREUM, ("bingx", B), ("mexc", cur("USDC")));
        x.step = Step::Transfer;
        ledger::save(&c, &x).await;
        c.inner.deps.settings.set("venue.quote_list", Scope::Venue("mexc".into()), None, "тест").await.unwrap();
        let has = || c.inner.cash_rates.all().get(&v("mexc")).is_some_and(|m| m.contains_key("USDC"));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(has() && quotes::need_k(&c, &v("mexc")) == ["USDC"]);
        assert!(quotes::need_k(&c, &v("bingx")).is_empty(), "другая биржа без списка — как раньше");
        // Продана, а в её снимке K нет: берёт удержанный.
        x.cash = entry("USDT", &[("bingx", "USDT"), ("mexc", "USDT")], &[]);
        let a = coin(Some(ETHEREUM.chain()));
        sell(&c, &mut x, fill("mexc", &a, cur("USDC"), Side::Sell, "100", "1", &[])).await;
        ledger::finish(&c, &mut x, Step::Closed, "составлено").await;
        assert_eq!((x.step, x.proceeds), (Step::Closed, d("99.9")));
        x.usdt_return = Some(UsdtReturn::Manual { amount: d("100"), at: v("mexc"), to: v("bingx"), by: "составлено".into(), credited: None, cur: Some("USDC".into()), no: None });
        ledger::save(&c, &x).await;
        assert!(quotes::need_k(&c, &v("mexc")).is_empty(), "держать нечего");
    });
}

/// «Итог на момент отказа» возврата: затраты дошедших частей — в валюте сети, как и сам итог (М4).
#[test]
fn result_at_failure_is_in_unit() {
    let mut x = deal("m4", &BASE, ("bingx", B), ("mexc", cur("USDT")));
    x.cash = entry("USDC", &[("bingx", "USDC"), ("mexc", "USDC")], &[("USDC", "0.5")]);
    (x.result_usd, x.return_cost_usd) = (Some(d("5")), Some(Decimal::ZERO));
    // Прежняя часть этой же площадки кончилась с затратами 1 USDT = 2 USDC и ещё не вошла в итог.
    x.usdt_return = Some(UsdtReturn::Manual { amount: d("10"), at: v("mexc"), to: v("bingx"), by: "составлено".into(), credited: Some(d("9")), cur: Some("USDT".into()), no: None });
    cash_return_parts::put(&mut x, UsdtReturn::NotReturned { result_at_failure: None, amount: d("10"), at: v("mexc"), why: "составлено".into(), maybe_sent: None, cur: Some("USDT".into()), no: None });
    let Some(UsdtReturn::NotReturned { result_at_failure, .. }) = &x.usdt_return else { panic!("{:?}", x.usdt_return) };
    assert_eq!(*result_at_failure, Some(d("5")), "своя прежняя часть вычтена целиком");
}

/// Смена K и удаление списка между продажей и закрытием и после него чисел сделки и дня не меняет.
#[test]
fn setting_change_between_sale_and_close() {
    big(async {
        let mut all = vec![];
        for (n, change) in ["none", "sold", "closed"].into_iter().enumerate() {
            let c = core(&ETHEREUM, &format!("770-change{n}"), true).await;
            let a = coin(Some(ETHEREUM.chain()));
            listed(&c, "bingx", "USDT", "0.999").await;
            listed(&c, "mexc", "USDT", "0.998").await;
            let mut x = deal("s1", &ETHEREUM, ("bingx", cur("USDC")), ("mexc", cur("USDC")));
            x.cash = entry("USDT", &[("bingx", "USDT"), ("mexc", "USDT")], &K);
            buy(&c, &mut x, fill("bingx", &a, cur("USDC"), Side::Buy, "1000", "1", &[("USDC", "1")])).await;
            go(&c, &mut x, moved("bingx", "mexc", &a, "1000", "998", Some(("XCOIN", "2")))).await;
            sell(&c, &mut x, fill("mexc", &a, cur("USDC"), Side::Sell, "998", "1.02", &[("USDC", "1.01796")])).await;
            for step in ["sold", "closed"] {
                if step == "closed" {
                    ledger::finish(&c, &mut x, Step::Closed, "составлено").await;
                }
                if change == step {
                    listed(&c, "bingx", "USDT", "0.7").await;
                    listed(&c, "mexc", "USDT", "0.6").await;
                    let s = &c.inner.deps.settings;
                    s.set("venue.quote_list", Scope::Venue("mexc".into()), None, "тест").await.unwrap();
                }
            }
            // day_reads_ready_result: день, учёт ядра и повторное чтение — готовый итог.
            let kept = c.deals().into_iter().find(|y| y.id == "s1").unwrap();
            assert_eq!(kept.result_usd, x.result_usd);
            let book = serde_json::to_value(&c.inner.risk.lock().unwrap().day).unwrap();
            assert_eq!(book["final_usd"], json!(x.result_usd.unwrap()));
            all.push((x.invested, x.proceeds, x.spent, x.result_usd, day(&c).await, shown(&x)));
        }
        assert_eq!(all[0], all[1]);
        assert_eq!(all[0], all[2]);
        assert_eq!(all[0].0, d("999"));
    });
}

/// План — 1,0110 USDC, продано по 1,0100 USDT при K(USDC) 0,9990: это та же цена, а не «хуже плана» на 0,1 %.
#[test]
fn slip_of_equal_sale_is_zero() {
    let mut x = deal("z1", &BASE, ("base_dex", B), ("mexc", cur("USDT")));
    x.cash = entry("USDC", &[("base_dex", "USDC"), ("mexc", "USDC")], &K);
    x.plan = json!({"sell_avg": "1.0110"});
    let a = coin(Some(BASE.chain()));
    x.sells = vec![fill("mexc", &a, cur("USDT"), Side::Sell, "1000", "1.0100", &[])];
    x.step = Step::Closed;
    assert_eq!(sell_slip::observe(&x).unwrap().pct.round_dp(2), Decimal::ZERO);
    x.cash = None;
    assert!(sell_slip::observe(&x).is_none(), "вторая валюта без снимка — сравнивать нечего");
    x.sells[0].request.cash = Cash::Base;
    assert_eq!(sell_slip::observe(&x).unwrap().pct.round_dp(2), d("0.10"), "без снимка — как раньше, цена к цене");
}

/// Основная валюта и K площадки — из снимка, даже если в настройках уже другие; площадки, которой в снимке нет, — нынешние.
#[test]
fn deal_unit_prefers_its_snapshot() {
    let cash = entry("USDT", &[("bingx", "USDC")], &[("USDC", "0.5")]).unwrap();
    let now: Mains = ["bingx", "mexc"].into_iter().map(|x| (v(x), Main { name: "USDT".into(), listed: true })).collect();
    let rate = |k: &str| cash_rate::Rate { k: d(k), manual: true, at: chrono::Utc::now(), from: "тест".into(), was: None };
    let fresh: cash_rate::Table = ["bingx", "mexc"].into_iter().map(|x| (v(x), [("USDC".to_string(), rate("0.9"))].into())).collect();
    let unit = Unit::of_deal(&cash, std::sync::Arc::new(now), &fresh);
    assert_eq!((unit.name(&v("bingx"), &B), unit.name(&v("mexc"), &B)), (Ok("USDC"), Ok("USDT")));
    let k = |x: &str| unit.ratio(&v(x), &cur("USDC")).unwrap();
    assert_eq!((k("bingx"), k("mexc")), (Some(d("0.5")), Some(d("0.9"))));
}

/// Цена покупки: для денег сделки — в D, для правил пары биржи — в валюте этой пары; куплено за неё же — сама цена, без пересчёта.
#[test]
fn credit_dust_uses_pair_price() {
    let a = coin(Some(BASE.chain()));
    let mut x = deal("u1", &BASE, ("bingx", cur("USDT")), ("mexc", B));
    x.buy = Some(fill("bingx", &a, cur("USDT"), Side::Buy, "10", "2", &[]));
    x.qty = d("10");
    assert_eq!((deal_cash::buy_price(&x), deal_cash::price_at(&x, &v("mexc"), &B)), (Some(d("2")), Some(d("2"))));
    x.cash = entry("USDC", &[("bingx", "USDC"), ("mexc", "USDC")], &[("USDC", "0.5")]);
    assert_eq!(deal_cash::buy_price(&x), Some(d("4")));
    assert_eq!(deal_cash::price_at(&x, &v("mexc"), &cur("USDT")), Some(d("2")));
    assert_eq!(deal_cash::price_at(&x, &v("mexc"), &B), Some(d("4")));
    x.cash = entry("USDT", &[("bingx", "USDC"), ("mexc", "USDC")], &[("USDC", "0.5")]);
    assert_eq!(deal_cash::price_at(&x, &v("mexc"), &B), Some(d("4")), "D — USDT, пара — USDC: 2 USDT = 4 USDC");
    // Пара места: покупка — к USDT, продажа — основная, прочие площадки — основная.
    let pair = |at: &str| deal_cash::pair_at(&x, &v(at));
    assert_eq!((pair("bingx"), pair("mexc"), pair("gate")), (cur("USDT"), B, B));
    // «Беру на себя»: цены рынка нет — монеты по цене покупки, в D.
    x.cash = entry("USDC", &[("bingx", "USDC"), ("mexc", "USDC")], &[("USDC", "0.5")]);
    (x.taken_unpriced, x.invested, x.at) = (true, d("40"), v("bingx"));
    let e = manual_own::taken_value::of(&x, Err("цены нет".into()));
    assert_eq!(e.amount, Decimal::ZERO, "{}", e.note);
}

/// Деньги в открытых сделках — в D.
#[test]
fn exposure_in_unit() {
    big(async {
        let c = core(&BASE, "770-exposure", true).await;
        let a = coin(Some(BASE.chain()));
        let mut x = deal("e1", &BASE, ("bingx", cur("USDT")), ("base_dex", B));
        x.cash = entry("USDC", &[("bingx", "USDC"), ("base_dex", "USDC")], &[("USDC", "0.5")]);
        buy(&c, &mut x, fill("bingx", &a, cur("USDT"), Side::Buy, "100", "1", &[])).await;
        x.step = Step::Transfer;
        ledger::save(&c, &x).await;
        let ex = c.inner.exposure.lock().unwrap();
        assert_eq!((ex.per_coin[&a], ex.in_transit), (d("200"), d("200")));
    });
}

/// Газ вне сделки — в валюте сети по K биржи, где взята цена; круг DEX ↔ DEX при заданном списке — байт в байт прежний.
#[test]
fn circle_fact_is_byte_equal_with_list() {
    big(async {
        let mut all = vec![];
        for with_list in [false, true] {
            let c = core(&ETHEREUM, &format!("770-circle{with_list}"), true).await;
            let a = coin(Some(ETHEREUM.chain()));
            if with_list {
                // Основная — USDC: цена газа на бирже — в ней, а курса круг не берёт.
                listed(&c, "bingx", "USDC", "0.5").await;
                listed(&c, "mexc", "USDC", "0.5").await;
            }
            let dex = "ethereum_dex";
            let mut x = deal("r1", &ETHEREUM, (dex, B), (dex, B));
            let r = swap(fill(dex, &a, B, Side::Sell, "1", "1.005", &[("ETH", "0.0002")]), "0", "0");
            let mut failed = serde_json::to_value(r.chain.as_ref().unwrap()).unwrap();
            failed["outcome"] = json!("Reverted");
            let failed: ChainTx = serde_json::from_value(failed).unwrap();
            gas_stats::record_cycle_tx(&c, &a, &failed, d("3000")).await;
            (x.invested, x.proceeds, x.spent) = (d("250"), d("251.25"), d("0.6"));
            x.buy = Some(r);
            ledger::finish(&c, &mut x, Step::Closed, "составлено").await;
            let stats = multicur_ledger_common::calm(&serde_json::to_string(&c.gas_stats()).unwrap());
            all.push((shown(&x), stats, day(&c).await, journal(&c).await));
            let before = c.gas_stats()[0].result_usdt;
            gas_stats::record_tx(&c, &a, &failed).await;
            assert_eq!(before - c.gas_stats()[0].result_usdt, if with_list { d("0.3") } else { d("0.6") });
        }
        assert_eq!(all[0], all[1]);
    });
}

/// Газ сделки, газ закрытой (возврат) и комиссия вывода возврата — по K входа, а не по нынешнему: ETH на бирже 3000 в её валюте USDC, K входа 0,5.
#[test]
fn gas_and_return_fee_use_entry_rates() {
    big(async {
        let c = core(&ETHEREUM, "770-gas", true).await;
        let a = coin(Some(ETHEREUM.chain()));
        for venue in ["bingx", "mexc"] {
            listed(&c, venue, "USDC", "0.9").await;
        }
        let mut x = deal("g1", &ETHEREUM, ("ethereum_dex", B), ("bingx", B));
        x.cash = entry("USDT", &[("ethereum_dex", "USDT"), ("bingx", "USDC"), ("mexc", "USDC")], &[("USDC", "0.5")]);
        // Газ обмена 0,0002 и чаевые 0,0001 ETH: 0,3 + 0,15 USDT.
        buy(&c, &mut x, swap(fill("ethereum_dex", &a, B, Side::Buy, "100", "1", &[("ETH", "0.0002")]), "0", "0.0001")).await;
        assert_eq!((x.spent, x.timeline.last().unwrap().1.contains("= 0.15000 USDT")), (d("0.45"), true), "{:?}", x.timeline);
        sell(&c, &mut x, fill("bingx", &a, B, Side::Sell, "100", "3", &[])).await;
        ledger::finish(&c, &mut x, Step::Closed, "составлено").await;
        assert_eq!(x.result_usd, Some(d("150") - d("100.45")));
        let mut late = vec![deal_gas::Wasted { tx_hash: None, what: "откат перевода".into(), kind: CostKind::TransferGas, bnb: d("0.0002") }];
        deal_gas::charge_closed(&c, "g1u", &v("ethereum_dex"), &mut late).await;
        let closed = c.deals().into_iter().find(|y| y.id == "g1").unwrap();
        assert_eq!(closed.result_usd, Some(d("150") - d("100.75")));
        let fee = Cost::new(CostKind::WithdrawFee, d("0.0002"), "ETH", false);
        let cost = async |id: &str| deal_return_cost::fee_usd(&c, id, &v("ethereum_dex"), "USDT", Some(&fee)).await.unwrap();
        assert_eq!(cost("g1u").await, Some(d("0.3")));
    });
}

/// Пыль после продажи в своей паре, не основной: порог — по её правилам и цене, стоимость в тексте — в валюте сети. Мал одной паре, но не другой — multicur_pair_770.rs.
#[test]
fn dust_is_measured_in_the_sold_pair() {
    big(async {
        let c = core(&ETHEREUM, "770-dust", true).await;
        let rule = |cash: Cash, min: &str| SpotPairState {
            ticker: "XCOIN".into(),
            status: 1,
            online: true,
            api_buy: true,
            api_sell: true,
            step_size: d("0.01"),
            min_notional: Some(d(min)),
            max_notional: None,
            min_qty: None,
            max_qty: None,
            order_block: None,
            price_band: None,
            cash,
        };
        let pairs = vec![rule(B, "1"), rule(cur("USDC"), "5")];
        let ev = MarketEvent::SpotPairs { venue: v("mexc"), tickers: vec!["XCOIN".into()], pairs, loaded_at: chrono::Utc::now(), cut: vec![] };
        c.inner.market.write().unwrap().apply(ev);
        for (cash, dust) in [(B, "0"), (cur("USDC"), "2")] {
            let mut x = deal("u1", &ETHEREUM, ("ethereum_dex", B), ("mexc", cash.clone()));
            x.cash = entry("USDT", &[("ethereum_dex", "USDT"), ("mexc", "USDT")], &[("USDC", "0.5")]);
            (x.at, x.qty) = (v("mexc"), d("2"));
            arb::core::dust::settle(&c, &mut x, &cash, d("2")).await;
            assert_eq!(x.dust, d(dust), "{cash:?}");
            assert!(dust == "0" || x.timeline.last().unwrap().1.contains("≈ 2.0 USDT"), "{:?}", x.timeline.last());
        }
    });
}

/// Одна продажа случая: площадка, валюта, количество, цена; комиссия — 0,1 % в валюте пары.
type Sold = (&'static str, Cash, &'static str, &'static str);

/// Проводит случай от покупки до итога. Возврат закончен: `cost` — его затраты в D (обмены считает пакет П6.4).
async fn case(name: &'static str, unit: &'static str, from: (&'static str, Cash), sells: Vec<Sold>, cost: &str, want: &str) {
    let bot = if unit == "USDC" { &BASE } else { &ETHEREUM };
    let c = core(bot, &format!("770-{name}"), true).await;
    let a = coin(Some(bot.chain()));
    let dex = format!("{}_dex", bot.net);
    let cex = |x: &str| x != dex;
    let gas = |x: &str| if unit == "USDC" { "0.01".to_string() } else { x.to_string() };
    let mut x = deal(name, bot, from.clone(), (sells[0].0, B));
    let mut main = vec![(from.0, unit), (sells[0].0, unit)];
    main.dedup();
    x.cash = entry(unit, &main, &K);
    let paid = from.1.clone();
    if cex(from.0) {
        let fee = if let Cash::Named(t) = &paid { t.to_string() } else { unit.to_string() };
        buy(&c, &mut x, fill(from.0, &a, paid, Side::Buy, "1000", "1", &[(&fee, "1")])).await;
        if sells[0].0 != from.0 {
            let fee = Some(("XCOIN", "2"));
            // Д10: на кошелёк, а с него — на третью биржу.
            go(&c, &mut x, moved(from.0, sells[0].0, &a, "1000", "998", fee)).await;
            if name == "d10" {
                x.spent += d("0.02");
            }
        }
    } else {
        buy(&c, &mut x, swap(fill(from.0, &a, paid, Side::Buy, "1000", "1", &[(unit, &gas("0.05"))]), "0", "0")).await;
        go(&c, &mut x, moved(from.0, sells[0].0, &a, "1000", "1000", Some((unit, &gas("0.02"))))).await;
    }
    for (at, cash, qty, price) in &sells {
        let fee = match cash {
            Cash::Named(t) => t.to_string(),
            _ => unit.to_string(),
        };
        let amount = (d(qty) * d(price) * d("0.001")).normalize().to_string();
        let r = if cex(at) {
            fill(at, &a, cash.clone(), Side::Sell, qty, price, &[(&fee, &amount)])
        } else {
            swap(fill(at, &a, cash.clone(), Side::Sell, qty, price, &[(unit, &gas("0.05"))]), "0", "0")
        };
        sell(&c, &mut x, r).await;
    }
    x.usdt_return = Some(UsdtReturn::Done {
        amount: Decimal::ONE,
        credited: Decimal::ONE,
        from: v(sells[0].0),
        to: v(from.0),
        sent: None,
        fee_usd: None,
        cur: None,
        no: None,
        cost: Some(d(cost)),
        swaps: vec![],
        rest: None,
    });
    ledger::finish(&c, &mut x, Step::Closed, "составлено").await;
    assert_eq!(x.qty, Decimal::ZERO, "{name}");
    let got = x.result_usd.unwrap();
    assert_eq!(got.round_dp(8), d(want), "{name}");
    // Повторная загрузка записи и чтение итога ничего не меняют.
    let mut again: Deal = serde_json::from_value(serde_json::to_value(&x).unwrap()).unwrap();
    assert_eq!((deal_return_cost::apply(&mut again), again.result_usd), (Decimal::ZERO, Some(got)), "{name}");
}

#[test]
fn d01_to_d13_facts() {
    big(async {
        let usdt = "USDT";
        let usdc = "USDC";
        let eth = "ethereum_dex";
        case("d01", usdt, ("bingx", B), vec![(eth, B, "998", "1.0100")], "0.02", "6.91").await;
        case("d02", usdt, ("bingx", cur(usdc)), vec![(eth, token(usdc), "998", "1.0110")], "0.02", "7.900022").await;
        case("d03", usdc, ("bingx", cur(usdt)), vec![("base_dex", B, "998", "1.0110")], "0.4135375375", "6.55246046").await;
        case("d04", usdt, (eth, B), vec![("mexc", B, "1000", "1.0080")], "0.30", "6.622").await;
        case("d05", usdt, (eth, B), vec![("mexc", cur(usdc), "1000", "1.0095")], "0.5513381", "6.8606714").await;
        case("d06", usdc, ("base_dex", B), vec![("mexc", cur(usdt), "1000", "1.0100")], "1.0068058058", "8.97319419").await;
        case("d07", usdt, (eth, B), vec![("mexc", cur("FDUSD"), "1000", "1.0110")], "-0.660499216", "8.55952122").await;
        case("d08", usdt, ("bingx", cur(usdc)), vec![("mexc", B, "998", "1.0110")], "0.904388", "7.065634").await;
        case("d10", usdt, ("bingx", B), vec![("mexc", cur(usdc), "998", "1.0040")], "0.8995636205", "-1.93054563").await;
        case("d11", usdt, ("bingx", B), vec![("bingx", cur(usdc), "1000", "0.9990")], "0.598251", "-4.595252").await;
        case("d12", usdt, (eth, B), vec![("mexc", B, "600", "1.0080"), ("mexc", cur(usdc), "400", "1.0095")], "0.73031924", "6.38768456").await;
        case("d13a", usdt, ("bingx", B), vec![(eth, token(usdc), "998", "1.0110")], "0.423134", "6.495888").await;
        case("d13b", usdt, (eth, B), vec![("mexc", B, "1000", "1.0100")], "1.257597", "7.662403").await;
    });
}

/// Д9: списка нет — итог тот же, в записи сделки ничего нового.
#[test]
fn d09_without_list_is_the_old_record() {
    big(async {
        let c = core(&BASE, "770-d09", true).await;
        let a = coin(Some(BASE.chain()));
        let mut x = deal("d09", &BASE, ("bingx", B), ("base_dex", B));
        buy(&c, &mut x, fill("bingx", &a, B, Side::Buy, "1000", "1", &[("USDC", "1")])).await;
        go(&c, &mut x, moved("bingx", "base_dex", &a, "1000", "998", Some(("XCOIN", "2")))).await;
        sell(&c, &mut x, swap(fill("base_dex", &a, B, Side::Sell, "998", "1.0100", &[("USDC", "0.02")]), "0", "0")).await;
        ledger::finish(&c, &mut x, Step::Closed, "составлено").await;
        near(x.result_usd.unwrap(), "6.96");
        let v: Value = serde_json::to_value(&x).unwrap();
        assert!(["cash", "cash_parts", "uncounted"].iter().all(|k| v.get(k).is_none()), "{v}");
    });
}

/// Возврат в валюте не D без готовых затрат: ушло — по K отправителя, пришло — по K получателя; газ уже в D.
#[test]
fn return_cost_is_in_unit() {
    let mut x = deal("rc", &ETHEREUM, ("bingx", B), ("mexc", B));
    x.cash = entry("USDT", &[("bingx", "USDT"), ("mexc", "USDT")], &[("USDC", "0.5")]);
    let done = |cur: Option<&str>, cost: Option<Decimal>| UsdtReturn::Done {
        amount: d("100"),
        credited: d("99"),
        from: v("mexc"),
        to: v("bingx"),
        sent: Some(d("100")),
        fee_usd: Some(d("0.1")),
        cur: cur.map(str::to_string),
        no: None,
        cost,
        swaps: vec![],
        rest: None,
    };
    for (part, want) in [(done(Some("USDC"), None), "0.6"), (done(None, None), "1.1"), (done(Some("USDC"), Some(d("7"))), "7")] {
        x.usdt_return = Some(part);
        assert_eq!(deal_return_cost::known(&x), d(want));
    }
    x.cash = None;
    assert_eq!(deal_return_cost::known(&x), d("1.1"), "без снимка — как раньше");
}
