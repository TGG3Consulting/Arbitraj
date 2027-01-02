//! Файл: tests/multicur_drawdown_770.rs
//! Что проверяет: решение 770, П5.2 — деньги биржи с двумя валютами в просадке, итоге дня и «мало денег»: слепок — сумма всех валют через K, одна сумма
//! один раз; новый K не рисует ни прибыли, ни убытка; возвраты — в валюте сети по K сделки; сделка, ждущая K, ни дневной лимит, ни просадку не двигает;
//! нет K — слепок по остальным валютам, а с ним деньги прибавляются без прибыли; список валют удалён при идущей сделке; «мало денег» — по каждой валюте один раз.
//! Проверка механизма, не запись: сделки и остатки СОСТАВЛЕНЫ. Одна валюта — tests/multicur_drawdown_single_770.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_money,multicur_ledger,multicur_net,t533}_common, arb::core.

mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod t533_common;

use arb::core::cash_return_state::{Swap, UsdtReturn};
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::{DealCash, Rate};
use arb::core::drawdown::Snap;
use arb::core::drawdown_fact::Place;
use arb::core::proceeds_ledger::CashPart;
use arb::core::types::*;
use arb::core::view::CoreEvent;
use arb::core::{Core, cash_rate, cash_rate_job, cash_sources, daily, drawdown_ask, drawdown_ledger, drawdown_pending, drawdown_snap, ledger, manual_return, proceeds_ledger, reconcile};
use arb::notify::menu;
use arb::settings::scope::Scope;
use multicur_ledger_common::{coin, fill};
use multicur_money_common::{Purse, accepted, core, d, deal, done, group, keep, lost, pending, retrying, two, way};
use multicur_net_common::{BASE, BASE_USDT, ETHEREUM, big};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

const DEX: &str = "ethereum_dex";
/// Направление, чью просадку считаем: покупка на BingX.
const P: &str = "bingx:cex_dex@ethereum";

fn to(from: &str, at: &str) -> Direction {
    way(Some(ETHEREUM.chain()), from, at)
}

fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

/// Валюты сделки: основная везде USDT, K(USDC) входа — `k`; пусто — K нет.
fn entry(k: &str) -> Option<Box<DealCash>> {
    let at = "2026-12-29T00:00:00Z".parse().unwrap();
    let all = ["bingx", "mexc", DEX];
    let k = Some(k).filter(|k| !k.is_empty());
    Some(Box::new(DealCash {
        unit: "USDT".into(),
        buy: "USDT".into(),
        k: k.into_iter().flat_map(|k| all.map(|m| Rate { venue: v(m), cur: "USDC".into(), k: d(k), manual: false, at })).collect(),
        main: all.map(|m| (v(m), "USDT".to_string())).to_vec(),
        sell: "USDT".into(),
        dex_out: None,
        back: None,
        goes: None,
        unpriced: Decimal::ZERO,
        closing: None, steps: vec![], ways: vec![], moved: None, priors: vec![], swapped: vec![],
    }))
}

/// Сделка со снимком валют на этом шаге.
fn moving(id: &str, dir: Direction, step: Step, invested: &str, k: &str) -> Deal {
    let mut x = deal(id, dir, vec![]);
    (x.step, x.invested, x.cash) = (step, d(invested), entry(k));
    x
}

/// Продано на `at` за 100 USDC, а K нет; вложено 90.
fn sold(id: &str, qty: &str) -> Deal {
    let mut x = moving(id, to(DEX, "mexc"), Step::Selling, "90", "");
    (x.qty, x.at) = (d(qty), v("mexc"));
    x.buy = Some(fill(DEX, &coin(Some(ETHEREUM.chain())), Cash::Base, Side::Buy, "100", "0.9", &[]));
    x.cash_parts = vec![CashPart { venue: v("mexc"), quote: "USDC".into(), raw: d("100"), ledger: Decimal::ZERO, unpriced: d("100"), gone: Decimal::ZERO }];
    x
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

/// Список валют биржи и K человека; None — K не вписан.
async fn list(core: &Core, venue: &str, k: Option<&str>) {
    let at = || Scope::Venue(venue.into());
    set(core, "venue.quote_list", at(), json!(["USDT", "USDC"])).await;
    set(core, "venue.quote_k_manual", at(), json!(true)).await;
    if let Some(k) = k {
        set(core, "venue.quote_k", at(), json!([format!("USDC {k}")])).await;
        cash_rate_job::start(core).await;
        let has = || core.inner.cash_rates.all().get(&v(venue)).and_then(|m| m.get("USDC")).is_some_and(|r| r.k == d(k));
        until("K в памяти", has).await;
    }
    assert!(cash_rate::unit(core, "USDT", false).is_some());
}

/// Пределы просадки; фоновые слепки, которые от этого снимаются, — закончены.
async fn limits(core: &Core) {
    set(core, "risk.drawdown_pct", Scope::Global, json!("5")).await;
    set(core, "risk.drawdown_max_usd", Scope::Global, json!("30")).await;
    until("слепок по настройке", || core.control().day.draw.contains_key(P)).await;
}

async fn snap(core: &Core) -> Snap {
    drawdown_snap::once(core, P).await.unwrap()
}

/// Слепок — все валюты биржи через K; своё в пути — по K входа сделки, чужое на счёте — по K слепка: деньги вычитаются тем же числом, каким вошли.
#[test]
fn sum_of_currencies() {
    big(async {
        let (core, purse) = two("770-draw-sum").await;
        purse.put("bingx", "USDT", "1000");
        purse.put("bingx", "USDC", "300");
        limits(&core).await;
        let s = snap(&core).await;
        assert_eq!((s.base_usd, s.fact_usd), (d("1150"), d("1150")));
        assert_eq!(drawdown_snap::once(&core, "bingx:cex_cex").await.unwrap().base_usd, d("1150"));
        assert!(s.place.ends_with("(1000 USDT + 300 USDC)"), "{}", s.place);
        // Своё: идёт — вложено 50; закрыта — 80 USDC едут домой, вошла при K 0,9.
        let a1 = moving("a1", to("bingx", DEX), Step::Transfer, "50", "0.9");
        let mut a2 = deal("a2", to("bingx", DEX), vec![pending(DEX, "bingx", "80", Some("USDC"))]);
        a2.cash = entry("0.9");
        // Чужое: продала здесь 40 USDC (комиссия 2 USDC) и 5 USDT; две закрытые ждут возврата 60 USDC и 10 USDT.
        let a = coin(Some(ETHEREUM.chain()));
        let mut b1 = moving("b1", to("mexc", "bingx"), Step::Selling, "45", "0.9");
        b1.sells = vec![
            fill("bingx", &a, usdc(), Side::Sell, "40", "1", &[("USDC", "2")]),
            fill("bingx", &a, Cash::Base, Side::Sell, "5", "1", &[]),
        ];
        let mut b2 = deal("b2", to("mexc", "bingx"), vec![retrying("bingx", "mexc", "60", Some("USDC"))]);
        b2.cash = entry("0.9");
        let b3 = deal("b3", to("mexc", "bingx"), vec![retrying("bingx", "mexc", "10", None)]);
        keep(&core, &[a1, a2, b1, b2, b3]).await;
        let s = snap(&core).await;
        assert_eq!((s.own_usd, s.own), (d("122"), vec![("a1".into(), d("50")), ("a2".into(), d("72"))]));
        assert_eq!(s.foreign, [("b1".into(), d("24")), ("b2".into(), d("30")), ("b3".to_string(), d("10"))]);
        assert_eq!(s.base_usd, d("1150") + d("122") - d("64"));
    });
}

/// Обмен 300 USDC → USDT: отдано и получено; `wait` — ждём от отправленного ордера.
fn swap(at: &str, from: &str, home: &str, after: bool, (given, got, wait): (&str, &str, Option<&str>)) -> UsdtReturn {
    let step = match wait {
        None => Swap::Ready { why: None },
        Some(sum) => Swap::Sent {
            req: Box::new(TradeRequest {
                venue: v(at), asset: Asset { chain: None, ticker: "USDC".into(), contract: None }, side: Side::Sell, qty: d("1"), worst_price: OwnPx::for_test(d("0.5")),
                deal_id: "a1".into(), route: None, exit_position: false, remeasure: None, cash: Cash::Base, client_id: Some("s1".into()),
            }),
            pending: Default::default(), order_id: None, expect: d(sum), at: chrono::Utc::now(), window_ms: None, account: None, ask: None,
        },
    };
    UsdtReturn::Converting {
        amount: d("300"), give: "USDC".into(), take: "USDT".into(), at: v(at), from: v(from), to: v(home), cur: None, no: None, after, given: d(given), got: d(got), fee: Decimal::ZERO,
        n: 1, burnt: 0, block: None, step,
    }
}

/// Обмен валют считается один раз: деньги в пути — «своё», деньги на площадке покупки (после прихода или обмен на месте) — в факте, чужие на счёте —
/// «чужое». Слепок равен деньгам на каждом шаге обмена и в каждой валюте; затраты возврата впереди при этом не теряются.
#[test]
fn swap_is_counted_once() {
    big(async {
        let (core, purse) = two("770-draw-swap").await;
        purse.put("bingx", "USDT", "1000");
        limits(&core).await;
        let plan = json!({"costs": [{"stage": arb::core::costs_types::RETURN_STAGE, "asset": "USDT", "amount": "3", "usdt": "3", "kind": "UsdtReturn"}]});
        // Обмен 300 USDC по K 0,5 — 150 в валюте сети, сколько бы ни было уже отдано.
        for (given, got, wait) in [("0", "0", None), ("0", "0", Some("50")), ("100", "50", None), ("100", "50", Some("100")), ("300", "150", None)] {
            let left = d("300") - d(given);
            let on_bingx = |yes: bool| {
                purse.put("bingx", "USDT", &(d("1000") + if yes { d(got) } else { Decimal::ZERO }).to_string());
                purse.put("bingx", "USDC", &(if yes { left } else { Decimal::ZERO }).to_string());
            };
            let mine = |at: &str, from: &str, after: bool| {
                let mut x = deal("a1", to("bingx", DEX), vec![swap(at, from, "bingx", after, (given, got, wait))]);
                (x.cash, x.plan) = (entry("0.5"), plan.clone());
                x
            };
            for (name, x, home) in [("до вывода", mine(DEX, DEX, false), false), ("после прихода", mine("bingx", DEX, true), true), ("на месте", mine("bingx", "bingx", false), true)] {
                on_bingx(home);
                assert_eq!(drawdown_pending::pending_cost(&x), d("3"), "{name}: затраты впереди");
                keep(&core, &[x]).await;
                let s = snap(&core).await;
                assert_eq!((s.base_usd, s.own_usd), (d("1150"), if home { Decimal::ZERO } else { d("150") }), "{name}, {given}, {wait:?}");
            }
            // Чужая сделка меняет свои деньги на этом счёте: слепок её не видит, и ожидаемого от ордера не вычитает.
            on_bingx(true);
            let mut b = deal("a1", to("mexc", "bingx"), vec![swap("bingx", "bingx", "mexc", false, (given, got, wait))]);
            b.cash = entry("0.5");
            keep(&core, &[b]).await;
            let s = snap(&core).await;
            assert_eq!((s.base_usd, s.foreign_usd), (d("1000"), d("150")), "чужое, {given}, {wait:?}");
        }
    });
}

/// Единица — валюта сети направления, а не основная валюта биржи: бот Base, D = USDC, основная — USDC или USDT. Старая база — то же.
#[test]
fn net_currency_is_the_unit() {
    for (n, (bot, new_base, alone)) in [(BASE, true, "1000"), (BASE, false, "1000"), (BASE_USDT, true, "100")].into_iter().enumerate() {
        big(async move {
            let (core, purse) = core(&bot, &format!("770-draw-unit{n}"), new_base).await;
            // Без списка — одна валюта, без K.
            purse.put("bingx", "USDC", "1000");
            purse.put("bingx", "USDT", "100");
            for p in ["bingx:cex_dex@base", "bingx:cex_cex"] {
                assert_eq!(drawdown_snap::once(&core, p).await.unwrap().base_usd, d(alone), "{p}");
            }
            list(&core, "bingx", Some("0.5")).await;
            for p in ["bingx:cex_dex@base", "bingx:cex_cex"] {
                assert_eq!(drawdown_snap::once(&core, p).await.unwrap().base_usd, d("1200"), "{p}: 100 USDT — 200 USDC");
            }
        });
    }
}

/// Новый K: баланс просадки не меняется; чужие USDC на счёте гасятся ровно при любом K.
#[test]
fn k_refresh_is_not_a_loss() {
    big(async {
        let (core, purse) = two("770-draw-k").await;
        purse.put("bingx", "USDT", "1000");
        purse.put("bingx", "USDC", "2000");
        limits(&core).await;
        assert_eq!(snap(&core).await.base_usd, d("2000"));
        // K упал вдвое: сделка в минус 1 — просадка 1, а не 501.
        list(&core, "bingx", Some("0.25")).await;
        let mut x = moving("k1", to("bingx", DEX), Step::Selling, "10", "0.5");
        x.proceeds = d("9");
        ledger::finish(&core, &mut x, Step::Closed, "составлено").await;
        let r = core.control();
        let view = r.day.pairs[P].draw.clone().unwrap();
        assert_eq!((view.balance_usd, view.peak_usd, view.drawdown_usd), (d("1999"), d("2000"), Decimal::ONE));
        assert!(r.pair_paused.is_empty(), "{:?}", r.pair_paused);
        // Все USDC — чужие: слепок их не видит ни при каком K.
        let mut b = deal("b1", to("mexc", "bingx"), vec![retrying("bingx", "mexc", "2000", Some("USDC"))]);
        b.cash = entry("0.9");
        keep(&core, &[b]).await;
        assert_eq!(snap(&core).await.base_usd, d("1000"));
        list(&core, "bingx", Some("0.7")).await;
        assert_eq!(snap(&core).await.base_usd, d("1000"));
    });
}

/// Одни деньги — один раз: в пути — «своё», дошли — остаток. Выручка чужой сделки, ждущей K, лежит на счёте и в резерве — вычитается один раз.
#[test]
fn money_is_counted_once() {
    big(async {
        let (core, purse) = two("770-draw-once").await;
        purse.put("bingx", "USDT", "1000");
        limits(&core).await;
        let mut x = deal("a1", to("bingx", "mexc"), vec![pending("mexc", "bingx", "100", Some("USDC"))]);
        x.cash = entry("0.5");
        x.direction = to("bingx", DEX);
        keep(&core, std::slice::from_ref(&x)).await;
        assert_eq!(snap(&core).await.base_usd, d("1050"));
        x.usdt_return = Some(done("mexc", "bingx", "100"));
        keep(&core, &[x]).await;
        purse.put("bingx", "USDC", "100");
        assert_eq!(snap(&core).await.base_usd, d("1050"));
        let mut b = moving("b1", to("mexc", "bingx"), Step::Halted, "45", "");
        b.cash.as_mut().unwrap().closing = Some("продано".into());
        b.sells = vec![fill("bingx", &coin(Some(ETHEREUM.chain())), usdc(), Side::Sell, "70", "1", &[])];
        b.cash_parts = vec![CashPart { venue: v("bingx"), quote: "USDC".into(), raw: d("70"), ledger: Decimal::ZERO, unpriced: d("70"), gone: Decimal::ZERO }];
        keep(&core, &[b]).await;
        assert_eq!(snap(&core).await.foreign, [("b1".to_string(), d("35"))]);
    });
}

/// Незаконченные возвраты — в валюте сети, по K сделки; у сделки без снимка валют — как есть; K нет — не 1:1.
#[test]
fn unfinished_returns_are_in_unit() {
    let parts = vec![lost("mexc", "100", Some("USDC")), pending("mexc", "bingx", "60", None), done("mexc", "bingx", "5")];
    let mut x = deal("u1", to("bingx", "mexc"), parts);
    x.usdt_accepted = vec![accepted("u1", "mexc", "20", "100")];
    x.group = Some(group("u1", "mexc", "30", Some("USDC")));
    x.plan = json!({"costs": [{"stage": arb::core::costs_types::RETURN_STAGE, "asset": "USDT", "amount": "3", "usdt": "3", "kind": "UsdtReturn"}]});
    assert_eq!(drawdown_pending::unreturned(&x), d("170"));
    x.cash = entry("0.5");
    // 80 × 0,5 + 60 + 30 × 0,5; доля затрат — от 100 × 0,5 + 60 + 5 + 30 × 0,5.
    assert_eq!(drawdown_pending::unreturned(&x), d("115"));
    assert_eq!(drawdown_pending::pending_cost(&x).round_dp(10), (d("3") * d("115") / d("130")).round_dp(10));
    x.cash = entry("");
    assert_eq!(drawdown_pending::unreturned(&x), d("60"));
}

/// Продано за USDC, K нет: дневной лимит и просадка стоят на месте, сделка видна отдельной строкой и переживает перезапуск; K пришёл — итог в дне.
#[test]
fn waiting_deal_is_not_a_loss() {
    big(async {
        let (core, _) = core(&ETHEREUM, "770-draw-wait", true).await;
        set(&core, "risk.max_daily_loss_total_usd", Scope::Global, json!("50")).await;
        set(&core, "risk.max_daily_loss_usd", Scope::Global, json!("50")).await;
        let mut x = sold("w1", "0");
        ledger::finish(&core, &mut x, Step::Closed, "составлено").await;
        assert_eq!((x.step, x.provisional_usd, x.duty_halted_pnl_usdt), (Step::Halted, None, None));
        let r = core.control();
        assert_eq!((r.day.result_usd, r.day.provisional.len(), r.daily_stop), (Decimal::ZERO, 0, false));
        assert!(r.pair_paused.is_empty(), "{:?}", r.pair_paused);
        assert_eq!(r.day.waits_k.iter().collect::<Vec<_>>(), ["w1"]);
        assert!(menu::state(&r, 0).0.contains("Ждёт K: 1 — w1"), "{}", menu::state(&r, 0).0);
        assert!(x.timeline.iter().any(|t| t.1.contains("не входит — ждёт K") && t.1.contains("нет K для USDC")), "{:?}", x.timeline);
        assert!(core.halted().iter().any(|h| h.id == "w1"), "запись человеку видна");
        // В слепке просадки она — капитал в пути, как идущая: вложенное.
        let wallet = Place { venue: v(DEX), acc: x.dex_account.clone(), dex: true, others: vec![] };
        assert_eq!(drawdown_ledger::own_of(&x, &wallet, "USDT"), d("90"));
        // Оценка прежнего вида уже стояла в дне: снята той же проводкой.
        let mut y = sold("w2", "0");
        let parts = std::mem::take(&mut y.cash_parts);
        ledger::finish(&core, &mut y, Step::Halted, "составлено").await;
        assert_eq!(core.control().day.result_usd, d("-90"));
        y.cash_parts = parts;
        ledger::finish(&core, &mut y, Step::Halted, "составлено").await;
        assert_eq!((core.control().day.result_usd, core.control().day.waits_k.len()), (Decimal::ZERO, 2));
        assert_eq!(y.day_book.iter().map(|e| e.amount).sum::<Decimal>(), Decimal::ZERO);
        // Перезапуск в тот же день и в другой.
        for sql in ["SELECT 1", "UPDATE daily_result SET day = '2026-12-01'"] {
            core.inner.deps.db.ledger().write(move |c| c.execute_batch(sql)).await.unwrap();
            let again = Core::start(core.inner.deps.clone()).await;
            assert_eq!((again.control().day.result_usd, again.control().day.waits_k.len()), (Decimal::ZERO, 2), "{sql}");
        }
        list(&core, "mexc", Some("0.999")).await;
        until("w1 закрыта", || !core.control().day.waits_k.contains("w1")).await;
        until("итог в дне", || core.control().day.final_usd == d("9.9")).await;
    });
}

/// В сделке ещё монеты (или её взял человек), а часть выручки ждёт K: вне итога дня; K пришёл — возвращается обычная оценка, и карточка, и база.
#[test]
fn waiting_deal_with_coins_is_valued_when_rate_comes() {
    big(async {
        let (core, _) = core(&ETHEREUM, "770-draw-coins", true).await;
        set(&core, "risk.max_daily_loss_total_usd", Scope::Global, json!("50")).await;
        for (id, step) in [("c1", Step::Halted), ("c2", Step::TakenOver)] {
            let mut x = sold(id, "7");
            ledger::finish(&core, &mut x, step, "составлено").await;
            assert_eq!((x.step, x.provisional_usd), (step, None));
            if step == Step::TakenOver {
                held(&core, x);
            }
        }
        let r = core.control();
        assert_eq!((r.day.result_usd, r.day.waits_k.len(), r.daily_stop), (Decimal::ZERO, 2, false));
        list(&core, "mexc", Some("0.999")).await;
        until("оценки в дне", || core.control().day.waits_k.is_empty()).await;
        // Цены монет у стенда нет: худший случай — но с выручкой: 99,9 − 90 у каждой.
        let find = |id: &str| core.deals().into_iter().find(|x| x.id == id).unwrap();
        until("записи", || ["c1", "c2"].iter().all(|id| find(id).provisional_usd == Some(d("9.9")))).await;
        assert_eq!(core.control().day.result_usd, d("19.8"));
        assert_eq!((find("c1").step, find("c1").proceeds, find("c2").step), (Step::Halted, d("99.9"), Step::TakenOver));
        assert_eq!(find("c1").day_book.iter().map(|e| e.amount).sum::<Decimal>(), d("9.9"));
    });
}

/// «Вернуть боту» у сделки, ждущей K: отметка снята, оценки нет ни у прежней, ни у новой — итог даст новая.
#[test]
fn returned_deal_stops_waiting() {
    big(async {
        let (core, _) = core(&ETHEREUM, "770-draw-back", true).await;
        let mut old = sold("t1", "7");
        ledger::finish(&core, &mut old, Step::TakenOver, "составлено").await;
        assert_eq!(core.control().day.waits_k.len(), 1);
        let mut new = moving("t1r", to(DEX, "mexc"), Step::Selling, "45", "");
        daily::transfer(&core, &mut old, &mut new, d("0.5")).await;
        let r = core.control();
        assert!(r.day.waits_k.is_empty() && r.day.provisional.is_empty());
        assert_eq!((old.provisional_usd, new.provisional_usd, r.day.result_usd), (None, None, Decimal::ZERO));
        assert!(old.timeline.last().unwrap().1.contains("в итог дня не вошла"), "{:?}", old.timeline.last());
    });
}

/// Убыток сделки направления `sum`.
async fn loss(core: &Core, id: &str, sum: &str) {
    let mut x = moving(id, to("bingx", DEX), Step::Selling, "100", "0.5");
    x.proceeds = d("100") - d(sum);
    ledger::finish(core, &mut x, Step::Closed, "составлено").await;
}

/// K нет: слепок — по остальным валютам, без повторных запросов, свои деньги без K записаны отдельно и видны. K пришёл среди дня — они прибавлены и к
/// балансу, и к пику: просадка и пауза прежние.
#[test]
fn late_rate_adds_money_not_profit() {
    big(async {
        let (core, purse) = core(&ETHEREUM, "770-draw-late", true).await;
        list(&core, "bingx", None).await;
        purse.put("bingx", "USDT", "400");
        assert!(snap(&core).await.missing.is_empty(), "денег без K нет — и говорить не о чем");
        purse.put("bingx", "USDC", "300");
        // Из 300 USDC чужих 100: 60 ждут возврата, 40 — выручка идущей сделки.
        let mut b = deal("b1", to("mexc", "bingx"), vec![retrying("bingx", "mexc", "60", Some("USDC"))]);
        b.cash = entry("");
        let mut c = moving("c1", to("mexc", "bingx"), Step::Selling, "45", "");
        c.sells = vec![fill("bingx", &coin(Some(ETHEREUM.chain())), usdc(), Side::Sell, "40", "1", &[])];
        keep(&core, &[b, c]).await;
        set(&core, "risk.drawdown_max_usd", Scope::Global, json!("10")).await;
        let s = snap(&core).await;
        assert_eq!((s.base_usd, s.missing), (d("400"), vec![("USDC".to_string(), d("200"))]));
        until("фоновый слепок снят", || !core.control().day.draw_want.contains_key(P)).await;
        loss(&core, "l1", "15").await;
        let state = || core.control().day.draw[P].clone();
        assert_eq!((state().balance_usd, state().peak_usd), (d("385"), d("400")));
        assert!(core.control().pair_paused.contains_key(P));
        let text = "не вошли 200 USDC — нет K";
        assert!(menu::state(&core.control(), 0).0.contains(text), "{}", menu::state(&core.control(), 0).0);
        purse.asked();
        list(&core, "bingx", Some("0.5")).await;
        until("деньги прибавлены", || state().snap.missing.is_empty()).await;
        assert_eq!((state().snap.base_usd, state().balance_usd, state().peak_usd), (d("500"), d("485"), d("500")));
        assert!(core.control().pair_paused.contains_key(P), "просадка прежняя — пауза стоит");
        assert_eq!(purse.asked(), 0, "биржу заново не спрашивали");
        assert!(!menu::state(&core.control(), 0).0.contains(text));
    });
}

/// Мелочь в валюте без K не держит старый слепок: новый день и «Сбросить лимит» снимают новый, пауза уходит.
#[test]
fn dust_without_rate_does_not_hold_the_snapshot() {
    big(async {
        let (core, purse) = core(&ETHEREUM, "770-draw-dust", true).await;
        list(&core, "bingx", None).await;
        purse.put("bingx", "USDT", "400");
        purse.put("bingx", "USDC", "0.001");
        set(&core, "risk.drawdown_max_usd", Scope::Global, json!("10")).await;
        until("слепок по настройке", || core.control().day.draw.contains_key(P) && !core.control().day.draw_want.contains_key(P)).await;
        for (id, by, human) in [("l1", "новый день (UTC)", false), ("l2", "человек", true)] {
            loss(&core, id, "15").await;
            assert!(core.control().pair_paused.contains_key(P), "{by}");
            drawdown_ask::request(&core, &[P.to_string()], by, human).await;
            until("слепок новый", || !core.control().day.draw_want.contains_key(P)).await;
            let r = core.control();
            assert!(r.pair_paused.is_empty(), "{by}: {:?}", r.pair_paused);
            assert_eq!((r.day.draw[P].peak_usd, &r.day.draw[P].snap.missing), (d("400"), &vec![("USDC".to_string(), d("0.001"))]));
        }
    });
}

/// Сделка направления ждёт K: её вложенное — капитал в пути, предел в процентах прежний. Её выручка, лежащая дома в валюте без K, второй раз не считается.
#[test]
fn waiting_deal_is_capital_in_flight() {
    big(async {
        let (core, purse) = core(&ETHEREUM, "770-draw-way", true).await;
        list(&core, "bingx", None).await;
        purse.put("bingx", "USDT", "500");
        purse.put("bingx", "USDC", "40");
        let mut x = moving("w1", to("bingx", DEX), Step::Halted, "500", "");
        x.sells = vec![fill("bingx", &coin(Some(ETHEREUM.chain())), usdc(), Side::Sell, "40", "1", &[])];
        x.cash_parts = [("bingx", "40"), ("mexc", "470")]
            .map(|(at, sum)| CashPart { venue: v(at), quote: "USDC".into(), raw: d(sum), ledger: Decimal::ZERO, unpriced: d(sum), gone: Decimal::ZERO })
            .to_vec();
        keep(&core, &[x]).await;
        set(&core, "risk.drawdown_pct", Scope::Global, json!("5")).await;
        let s = snap(&core).await;
        assert_eq!((s.base_usd, s.own_usd, s.missing), (d("1000"), d("500"), vec![]));
        loss(&core, "l1", "30").await;
        let r = core.control();
        assert_eq!(r.day.pairs[P].draw.as_ref().unwrap().limit_usd, d("50"));
        assert!(r.pair_paused.is_empty(), "30 из 50");
    });
}

/// Направления одной биржи снимают слепки вместе — остатки спрошены один раз; следующий слепок спрашивает заново.
#[test]
fn one_balance_request_per_venue() {
    big(async {
        let (core, purse) = two("770-draw-ask").await;
        purse.put("bingx", "USDT", "1000");
        purse.asked();
        let (a, b) = tokio::join!(drawdown_snap::once(&core, P), drawdown_snap::once(&core, "bingx:cex_cex"));
        assert_eq!((a.unwrap().base_usd, b.unwrap().base_usd, purse.asked()), (d("1000"), d("1000"), 1));
        purse.put("bingx", "USDT", "900");
        assert_eq!((snap(&core).await.base_usd, purse.asked()), (d("900"), 1));
    });
}

/// Взятая человеком сделка с монетами на `at`, часть выручки ждёт K; её запись «Беру на себя» — h1.
async fn taken(core: &Core, at: &str) {
    let mut x = moving("t1", to("bingx", DEX), Step::Selling, "90", "");
    (x.qty, x.at) = (d("7"), v(at));
    x.buy = Some(fill("bingx", &coin(Some(ETHEREUM.chain())), Cash::Base, Side::Buy, "100", "0.9", &[]));
    x.cash_parts = vec![CashPart { venue: v("mexc"), quote: "USDC".into(), raw: d("100"), ledger: Decimal::ZERO, unpriced: d("100"), gone: Decimal::ZERO }];
    ledger::finish(core, &mut x, Step::TakenOver, "составлено").await;
    held(core, x);
}

/// Запись «Беру на себя» h1 этой сделки.
fn held(core: &Core, x: Deal) {
    let h = ManualHolding { id: "h1".into(), deal_id: x.id.clone(), venue: x.at.clone(), asset: x.direction.asset.clone(), qty: x.qty, reason: "тест".into(), taken_at: chrono::Utc::now() };
    core.inner.holdings.lock().unwrap().insert("h1".into(), (h, x));
}

fn find(core: &Core, id: &str) -> Deal {
    core.deals().into_iter().find(|x| x.id == id).unwrap()
}

/// K пришёл, оценка сделки ждёт котировку, а человек вернул монеты боту: в день не пишется ничего — итог даст новая сделка. Нажал, но перенос ещё
/// не дошёл до итога дня, — то же.
#[test]
fn returned_while_valued_is_not_booked() {
    big(async {
        for moved in [true, false] {
            let (core, purse) = core(&ETHEREUM, &format!("770-draw-race-{moved}"), true).await;
            taken(&core, DEX).await;
            purse.hold_quotes(true);
            list(&core, "mexc", Some("0.999")).await;
            until("котировка спрошена", || purse.quoted() > 0).await;
            let (_, mut old) = core.inner.holdings.lock().unwrap().remove("h1").unwrap();
            let mut new = moving("t1r", to("bingx", DEX), Step::Selling, "90", "");
            proceeds_ledger::carry(&mut old, &mut new, Decimal::ONE);
            if moved {
                daily::transfer(&core, &mut old, &mut new, Decimal::ONE).await;
            }
            purse.hold_quotes(false);
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let r = core.control();
            assert_eq!((r.day.result_usd, r.day.provisional.len(), r.day.waits_k.len()), (Decimal::ZERO, 0, usize::from(!moved)), "{moved}");
            assert_eq!((find(&core, "t1").provisional_usd, find(&core, "t1").proceeds), (None, Decimal::ZERO));
            if !moved {
                daily::transfer(&core, &mut old, &mut new, Decimal::ONE).await;
                assert!(core.control().day.waits_k.is_empty() && core.control().day.provisional.is_empty());
            }
            assert_eq!((old.cash_parts[0].raw, old.cash_parts[0].unpriced, new.cash_parts[0].raw, new.cash_parts[0].unpriced), (d("0"), d("0"), d("100"), d("100")));
        }
    });
}

/// Обратный порядок: сначала оценка, потом «Вернуть боту» — он берёт уже переведённую запись, оценка переходит новой сделке и стоит в дне один раз.
#[test]
fn valued_then_returned_keeps_the_proceeds() {
    big(async {
        let (core, purse) = core(&ETHEREUM, "770-draw-then", true).await;
        purse.put("mexc", "XCOIN", "7");
        taken(&core, "mexc").await;
        list(&core, "mexc", Some("0.999")).await;
        until("оценка в дне", || find(&core, "t1").provisional_usd == Some(d("9.9"))).await;
        assert_eq!(core.inner.holdings.lock().unwrap()["h1"].1.proceeds, d("99.9"));
        manual_return::return_to_bot(&core, "h1").await.unwrap();
        let old = find(&core, "t1");
        assert_eq!((old.proceeds, old.provisional_usd, old.cash_parts[0].unpriced), (d("99.9"), Some(Decimal::ZERO), Decimal::ZERO));
        assert!(!core.control().day.provisional.contains_key("t1"));
    });
}

/// «Вернуть боту» без K: ждущая выручка переходит новой сделке той же долей, что и вложенное.
#[test]
fn returned_deal_takes_waiting_proceeds() {
    big(async {
        let (core, purse) = core(&ETHEREUM, "770-draw-carry", true).await;
        purse.put("mexc", "XCOIN", "3.5");
        taken(&core, "mexc").await;
        manual_return::return_to_bot(&core, "h1").await.unwrap();
        let (old, new) = (find(&core, "t1"), find(&core, "t1r"));
        assert_eq!((new.invested, new.cash_parts[0].raw, new.cash_parts[0].unpriced), (d("45"), d("50"), d("50")));
        assert_eq!((old.cash_parts[0].raw, old.cash_parts[0].unpriced), (d("50"), d("50")));
        assert!(new.timeline.iter().any(|t| t.1.contains("выручка 50 USDC на mexc ждёт K")), "{:?}", new.timeline);
    });
}

/// Список удалён, а сделка в USDC идёт: её валюта в слепке до конца; кончилась — валюта снова одна.
#[test]
fn removed_list_counts_running_currency() {
    big(async {
        let (core, purse) = two("770-draw-unlist").await;
        purse.put("bingx", "USDT", "1000");
        purse.put("bingx", "USDC", "300");
        let mut x = moving("r1", Direction { buy_cash: usdc(), ..to("bingx", DEX) }, Step::Transfer, "50", "0.5");
        keep(&core, std::slice::from_ref(&x)).await;
        core.inner.deps.settings.set("venue.quote_list", Scope::Venue("bingx".into()), None, "тест").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(snap(&core).await.base_usd, d("1200"));
        (x.step, x.result_usd) = (Step::Closed, Some(Decimal::ZERO));
        keep(&core, &[x]).await;
        assert_eq!(snap(&core).await.base_usd, d("1000"));
    });
}

/// Круги сверки: ждёт `n` ответов.
async fn rounds(core: &Core, n: usize) {
    let mut rx = core.subscribe();
    let mut left = n;
    while left > 0 {
        if let Ok(CoreEvent::Balances(_)) = rx.recv().await {
            left -= 1;
        }
    }
}

async fn told(core: &Core, kind: &str) -> Vec<String> {
    let mut all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.sort_by_key(|e| e.id);
    all.into_iter().filter(|e| e.kind == kind).map(|e| e.message).collect()
}

/// «Мало денег» — по каждой валюте списка, один раз на пересечение; деньги такой биржи в «отдельный» перегон не идут.
#[test]
fn second_currency_low_is_told() {
    big(async {
        let (core, purse): (Core, Purse) = two("770-draw-low").await;
        for (k, x) in [("ledger.reconcile_interval_s", json!(1)), ("ledger.reconcile_confirm_rounds", json!(100)), ("usdt_return.mode", json!("separate"))] {
            set(&core, k, Scope::Global, x).await;
        }
        for id in ["bingx", "mexc"] {
            for (k, x) in [("alert.min_usdt", "100"), ("usdt_return.low_balance_usd", "50"), ("usdt_return.amount_usd", "200")] {
                set(&core, k, Scope::Venue(id.into()), json!(x)).await;
            }
        }
        for (id, cur, x) in [("bingx", "USDT", "1000"), ("bingx", "USDC", "5"), ("mexc", "USDT", "10"), ("mexc", "USDC", "1000")] {
            purse.put(id, cur, x);
        }
        let task = tokio::spawn(reconcile::run(core.clone()));
        rounds(&core, 3).await;
        let mine = async || -> Vec<String> { told(&core, "core.low_usdt").await.into_iter().filter(|m| m.contains("свободно")).collect() };
        let low = ["bingx: свободно 5 USDC — не больше порога алерта 100", "mexc: свободно 10 USDT — не больше порога алерта 100"];
        let mut had = mine().await;
        had.sort();
        assert_eq!(had, low, "по разу за три круга");
        purse.put("bingx", "USDC", "500");
        rounds(&core, 2).await;
        assert_eq!(mine().await[2..], ["bingx: свободно 500 USDC — снова выше порога алерта 100"]);
        task.abort();
        let keys = core.inner.usdt_below.lock().unwrap().clone();
        assert_eq!((keys.get(&v("bingx")), keys.get(&v("bingx/USDC")), keys.get(&v("mexc"))), (Some(&false), Some(&false), Some(&true)));
        for kind in ["core.usdt_return", "core.usdt_transfer"] {
            assert!(told(&core, kind).await.is_empty(), "перегона не было");
        }
    });
}

/// Экран: суммы биржи по валютам и деньги сделок в другой валюте на кошельке; прежнее поле — основная валюта.
#[test]
fn balances_list_currencies() {
    big(async {
        let (core, purse) = two("770-draw-show").await;
        purse.put("bingx", "USDT", "1000");
        purse.put("bingx", "USDC", "300");
        purse.put(DEX, "USDT", "20");
        let all = cash_sources::all(&core, None).await;
        let x = all.iter().find(|s| s.end.venue == v("bingx")).unwrap();
        assert_eq!((x.usdt, &x.sums), (Some(d("1000")), &vec![("USDT".to_string(), d("1000")), ("USDC".to_string(), d("300"))]));
        assert_eq!(x.to_json()["sums"], json!([["USDT", "1000"], ["USDC", "300"]]));
        let accounts = core.inner.deps.settings.accounts();
        let w = accounts.reserve_id().await.unwrap();
        accounts.add(&w, "стенд", &format!("wallet.{w}.key"), &format!("wallet:{w}"), "тест").await.unwrap();
        let mut y = deal("s1", to("bingx", DEX), vec![lost(DEX, "9", Some("USDC"))]);
        y.dex_account = Some(DexAccountId(w.clone()));
        keep(&core, &[y]).await;
        for age in [None, Some(std::time::Duration::from_secs(60))] {
            let b = core.wallet_balances_on(&v(DEX), &w, age).await.unwrap();
            assert_eq!((b.usdt, b.deals), (Some(d("20")), vec![("USDC".to_string(), d("9"))]));
        }
    });
}

/// Чужих денег в валюте без K по учёту больше, чем лежит на счёте: отрицательное «не вошли» человеку не показывается (критик П5.2, Н2).
#[test]
fn more_foreign_than_money_is_not_shown() {
    big(async {
        let (core, purse) = two("770-draw-minus").await;
        purse.put("bingx", "USDT", "400");
        purse.put("bingx", "USDC", "200");
        let mut s = snap(&core).await;
        let told = |s: &_| arb::core::drawdown_note::missing(s);
        s.missing = vec![("USDC".into(), d("-5"))];
        assert_eq!(told(&s), "");
        s.missing.push(("FDUSD".into(), d("7.0")));
        assert_eq!(told(&s), "; не вошли 7 FDUSD — нет K, прибавятся, когда он появится");
    });
}
