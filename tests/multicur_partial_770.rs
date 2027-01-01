//! Файл: tests/multicur_partial_770.rs
//! Что проверяет: решение 770, П7.2, часть 4 — частичная покупка в двух валютах (partial.rs): «продать на A» считается и проверяется в паре покупки, а сравнивается в валюте сети;
//! «довезти» ждёт ордер только своей пары, а неизвестный исход — любой; обмен на кошельке — по своей сумме; выручка, которая домой не дойдёт, «довезти» не выигрывает.
//! Проверка механизма, не запись: цены, K, комиссии и сети — стенда tests/multicur_cases_common. Числа посчитаны от руки. Бот без списка — multicur_partial_single_770.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_cases,t533}_common, arb::core.

mod multicur_cases_common;
mod t533_common;

use std::time::Duration;

use arb::core::costs::Calc;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::dry::Mode;
use arb::core::op_error::OpError;
use arb::core::partial::{Choice, choose};
use arb::core::profit::{Verdict, decide};
use arb::core::types::*;
use arb::core::{coin_ride, credit_lock, deal_cash, dex_account, fills, ledger};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use multicur_cases_common::{BSC, Desk, X, big, d};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

fn fill(at: &VenueId, a: &Asset, cash: &Cash, side: Side, qty: &str, price: &str) -> TradeResult {
    TradeResult {
        request: TradeRequest {
            venue: at.clone(),
            asset: a.clone(),
            side,
            qty: d(qty),
            worst_price: OwnPx::for_test(d(price)),
            deal_id: "770".into(),
            route: None,
            exit_position: side == Side::Sell,
            remeasure: None,
            cash: cash.clone(),
            client_id: None,
        },
        status: TradeStatus::PartiallyFilled,
        filled_qty: d(qty),
        avg_price: d(price),
        fees: vec![],
        venue_ref: "стенд".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    }
}

/// Сделка по плану `plan`: куплено 500 монет по `price` в валюте пары покупки.
async fn bought(t: &Desk, plan: &Calc, id: &str, price: &str) -> Deal {
    let way = &plan.direction;
    let mut x = Deal::new(id.into(), way.clone(), serde_json::to_value(plan).unwrap(), plan.profit_usd);
    x.cash = deal_cash::entry(&t.core, way, plan).unwrap();
    x.dex_account = dex_account::of_direction_now(&t.core, way);
    let r = fill(&way.buy_on, &way.asset, &way.buy_cash, Side::Buy, "500", price);
    fills::trade(&t.core, &mut x, &r).await;
    x.buy = Some(r);
    ledger::save(&t.core, &x).await;
    x
}

async fn planned(t: &Desk, way: &Direction) -> Calc {
    match decide(&t.core, way, &Mode::Live).await {
        Verdict::Accept(c) => c,
        Verdict::Reject { reason, .. } => panic!("{reason}"),
    }
}

/// Биржа покупки mexc, продажи bingx: обе с парами к USDT и USDC. K у mexc — 0,998, у bingx — 0,999.
async fn exchanges(name: &str) -> Desk {
    let t = Desk::new(&format!("part-{name}"), BSC, "USDT", &["USDT", "USDC"]).await;
    t.price("mexc", X, "USDT", "0.998");
    t.price("mexc", X, "USDC", "1");
    t.price("mexc", "USDC", "USDT", "0.9981");
    t.price("bingx", X, "USDT", "1.0110");
    t.price("bingx", X, "USDC", "1.0120");
    t.price("bingx", "USDC", "USDT", "0.9993");
    t
}

/// Куплено 500 по 1 USDC — 499 USDT. На bingx монету продать некому, на mexc за неё дают 0,99 USDC: 500 × 0,99 × 0,998 = 494,01, комиссия 0,1 % — 0,49401, итог −5,48401. В основной паре
/// по 0,98802 — то же. Минимум ордера биржа сверяет с 495 USDC, а не с 494,01 USDT. Курс сделки не записан — пути нет, и сказано почему.
#[test]
fn selling_back_is_counted_in_the_pair_of_the_buy() {
    big(async {
        for (cur, buy, back) in [("USDT", "0.998", "0.98802"), ("USDC", "1", "0.99")] {
            let t = exchanges(&format!("back-{cur}")).await;
            let plan = t.plan(&t.way(("mexc", cur), ("bingx", "USDT")), "1000").await;
            let mut x = bought(&t, &plan, "b1", buy).await;
            assert_eq!(x.invested, d("499"));
            t.no_price("bingx", X, "USDT");
            t.price("mexc", X, cur, back);
            assert_eq!(choose(&t.core, &mut x).await, Choice::SellBack(d("-5.48401")), "{cur}");
            let sum = d("500") * d(back);
            t.least("494.005");
            assert_eq!(choose(&t.core, &mut x).await, Choice::SellBack(d("-5.48401")), "{cur}");
            assert_eq!(t.judged(), [(cur.to_string(), sum)]);
            t.least("496");
            let Choice::Neither(why) = choose(&t.core, &mut x).await else { panic!("меньше минимума") };
            assert!(why.contains(&format!("продать на A: стенд: сумма {sum} меньше минимума 496")), "{why}");
            if cur == "USDC" {
                // K сменился после покупки: итог — по курсу сделки.
                set(&t.core, "venue.quote_k", Scope::Venue("mexc".into()), json!(["USDC 0.9"])).await;
                let now = || t.core.inner.cash_rates.all().get(&v("mexc")).and_then(|m| m.get("USDC")).is_some_and(|r| r.k == d("0.9"));
                for _ in 0..500 {
                    if now() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(now(), "новый K виден");
                t.least("494.5");
                assert_eq!(choose(&t.core, &mut x).await, Choice::SellBack(d("-5.48401")), "495 USDC проходит, хотя это 494,01 USDT");
                // Курс не записан в сделку и не задан сейчас.
                x.cash.as_mut().unwrap().k.clear();
                t.core.inner.deps.settings.set("venue.quote_k", Scope::Venue("mexc".into()), None, "тест").await.unwrap();
                let gone = || t.core.inner.cash_rates.all().get(&v("mexc")).is_none_or(|m| !m.contains_key("USDC"));
                for _ in 0..500 {
                    if gone() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(gone(), "K снят");
                let Choice::Neither(why) = choose(&t.core, &mut x).await else { panic!("без курса") };
                assert!(why.contains("продать на A: курсы сделки не записаны (USDC на MEXC)"), "{why}");
            }
        }
    });
}

/// Покупка на DEX, продажа за USDC, домой — обменом на кошельке: 500 × 1,015 = 507,5 USDC, комиссия 0,5075, вывод 0,30 — на обмен 506,6925. Цена обмена падает на 0,000001 за единицу:
/// 0,9988 − 0,0005066925. Придёт 505,8277317, газ перевода и обмена 0,07, вложено 500: итог 5,757732. По верхнему объёму подбора (5105 USDC) вышло бы 3,427751.
#[test]
fn swap_on_the_wallet_is_asked_for_the_bought_amount() {
    big(async {
        let t = Desk::new("part-wallet", BSC, "USDT", &["USDT", "USDC"]).await;
        t.wallet(&["USDC"]).await;
        t.depth("1000");
        t.slope("0.000001");
        t.price("bsc_dex", X, "USDT", "1");
        t.price("bsc_dex", "USDC", "USDT", "0.9988");
        t.price("bingx", X, "USDC", "1.0150");
        let plan = t.plan(&t.way(("bsc_dex", ""), ("bingx", "USDC")), "1000").await;
        let mut x = bought(&t, &plan, "w1", "1").await;
        t.sized();
        let Choice::Deliver(sum) = choose(&t.core, &mut x).await else { panic!("довезти") };
        let asked: Vec<_> = t.sized().iter().map(|q| q.round_dp(4)).collect();
        assert_eq!((sum.round_dp(6), asked), (d("5.757732"), vec![d("506.6925")]));
    });
}

/// Довезти дороже, чем продать на mexc (−5,48), но домой идёт только USDT: 498 × 1,011 = 503,478, комиссия 0,503478, вывод 0,30 — дойдёт 502,674522. Минимум депозита 502,68 — деньги
/// остались бы на bingx: продают на mexc. Минимум 502,67 — довозят: 3,674522 без потери обмена дома; 503,37 USDC стоят 502,664804, а по K — 502,36326, потеря 0,301544, итог 3,372978.
#[test]
fn money_that_would_not_come_home_does_not_win() {
    big(async {
        let t = exchanges("min").await;
        let plan = t.plan(&t.way(("mexc", "USDC"), ("bingx", "USDT")), "1000").await;
        let mut x = bought(&t, &plan, "m1", "1").await;
        t.price("mexc", X, "USDC", "0.99");
        t.edit("mexc", "USDC", |i| i.deposit_enabled = false);
        for (min, home) in [("502.67", true), ("502.68", false)] {
            t.edit("mexc", "USDT", |i| i.deposit_min = Some(d(min)));
            match choose(&t.core, &mut x).await {
                Choice::Deliver(sum) => assert_eq!((home, sum.round_dp(6)), (true, d("3.372978")), "{min}"),
                other => assert_eq!((home, other), (false, Choice::SellBack(d("-5.48401"))), "{min}"),
            }
        }
    });
}

/// Куплено за FDUSD (K 0,997 — 498,5 вложено), ввод FDUSD на mexc закрыт: монету на DEX продают за USDT или за USDC, дома меняют. Первой в расчёте идёт USDT, а план взял USDC — она выгоднее. «Довезти»
/// судят по плану: 498 × 1,017 = 506,466 USDC — 505,453068; газ 0,07; дома 506,46 USDC станут 505,953667 FDUSD по 0,9995 за вычетом 0,05 % — потеря 1,011274. Итог 5,871794.
/// Пула к USDT больше нет — это плану не мешает. План за USDT — спрашивают USDT, хотя за USDC теперь дают больше.
#[test]
fn delivery_is_counted_for_the_currency_of_the_plan() {
    big(async {
        for (usdc, cur) in [("1.0170", "USDC"), ("1.0140", "USDT")] {
            let t = Desk::new(&format!("part-dex-{cur}"), BSC, "USDT", &["USDT", "USDC", "FDUSD"]).await;
            t.wallet(&["USDC"]).await;
            t.depth("1000");
            t.price("mexc", X, "FDUSD", "1");
            t.price("mexc", "FDUSD", "USDT", "0.9975");
            t.price("mexc", "USDC", "FDUSD", "0.9995");
            t.price("bsc_dex", X, "USDT", "1.0130");
            t.price("bsc_dex", X, "USDC", usdc);
            let way = t.way(("mexc", "FDUSD"), ("bsc_dex", ""));
            t.edit("mexc", "FDUSD", |i| i.deposit_enabled = false);
            let plan = planned(&t, &way).await;
            let mut x = bought(&t, &plan, "d1", "1").await;
            assert_eq!((x.invested, x.cash.as_ref().unwrap().sell.as_str()), (d("498.5"), cur));
            if cur == "USDC" {
                t.no_price("bsc_dex", X, "USDT");
            } else {
                t.price("bsc_dex", X, "USDC", "1.5");
            }
            t.asked();
            let got = choose(&t.core, &mut x).await;
            let asked: Vec<_> = t.asked().into_iter().filter(|q| q.at == "bsc_dex" && q.coin == X).map(|q| q.cur).collect();
            let Choice::Deliver(sum) = got else { panic!("{cur}: {got:?}, вопросы {asked:?}") };
            assert!(!asked.is_empty() && asked.iter().all(|c| c == cur), "{cur}: {asked:?}");
            assert!(cur != "USDC" || sum.round_dp(6) == d("5.871794"), "{sum}");
        }
    });
}

/// Сделка `id` продаёт свои 500 монет на bingx; докупка включена.
async fn selling(t: &Desk, plan: &Calc, id: &str) -> Deal {
    let mut x = bought(t, plan, id, "0.998").await;
    (x.step, x.at) = (Step::Selling, v("bingx"));
    x.group = Some(Box::new(DealGroup::new(id)));
    ledger::save(&t.core, &x).await;
    coin_ride::board(&t.core, &x.direction, id, Some(id.into()));
    x
}

/// Ордер продажи сделки, который кончится по команде: исполнилось 10 монет.
fn order(t: &Desk, x: &Deal) -> (oneshot::Sender<Result<(), OpError>>, JoinHandle<()>) {
    let (end, ended) = oneshot::channel::<Result<(), OpError>>();
    let (core, x) = (t.core.clone(), x.clone());
    let job = tokio::spawn(async move {
        let work = async {
            let sold = fill(&x.at, &x.direction.asset, &x.direction.sell_cash, Side::Sell, "10", "1.012");
            ended.await.expect("тест отпускает ордер").map(|()| sold)
        };
        let _ = credit_lock::selling(&core, &x, work).await;
    });
    (end, job)
}

fn choosing(t: &Desk, x: &Deal) -> JoinHandle<(Choice, Deal)> {
    let (core, mut x) = (t.core.clone(), x.clone());
    tokio::spawn(async move { (choose(&core, &mut x).await, x) })
}

/// То же, что big, но со сроком снаружи: пустой круг выбора не отдаёт поток, и срок внутри его не остановит.
fn timed<F: Future<Output = ()> + Send + 'static>(body: F) {
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        big(body);
        let _ = done.send(());
    });
    if let Err(e) = wait.recv_timeout(Duration::from_secs(90)) {
        panic!("тест упал или крутится вхолостую: {e}");
    }
}

async fn a_while() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

/// Покупка за USDT, продажа за USDC; рядом продают ту же монету за USDT (`f1`) и за USDC (`a1`).
async fn neighbours(name: &str) -> (Desk, Deal, Deal, Deal) {
    let t = exchanges(name).await;
    set(&t.core, coin_ride::TOP_UP, Scope::Global, json!(true)).await;
    let (main, own) = (t.way(("mexc", "USDT"), ("bingx", "USDT")), t.way(("mexc", "USDT"), ("bingx", "USDC")));
    let (main, own) = (t.plan(&main, "1000").await, t.plan(&own, "1000").await);
    let x = bought(&t, &own, "x1", "0.998").await;
    let (f, a) = (selling(&t, &main, "f1").await, selling(&t, &own, "a1").await);
    (t, x, f, a)
}

/// Пока шла котировка, своя пара продала — расчёт повторяется сразу, хотя ордер за USDT ещё в полёте: у той пары другой стакан. Ордер своей пары в полёте — ждут его конца.
#[test]
fn only_the_order_of_own_pair_is_waited_for() {
    timed(async {
        let (t, x, f, a) = neighbours("pair").await;
        let count = || t.asked().iter().filter(|q| q.at == "bingx" && q.coin == X && q.cur == "USDC").count();
        // Сколько вопросов задаёт один расчёт.
        count();
        choose(&t.core, &mut x.clone()).await;
        let one = count();
        let (foreign, foreign_job) = order(&t, &f);
        a_while().await;
        // Первый вопрос о цене за USDC — глубина, второй — сама продажа на bingx: счёт своих продаж взят перед ним, сверяется после.
        let (came, go) = t.hold("USDC", 1);
        let job = choosing(&t, &x);
        came.await.unwrap();
        let (own, own_job) = order(&t, &a);
        a_while().await;
        assert!(own.send(Ok(())).is_ok());
        own_job.await.unwrap();
        go.send(()).unwrap();
        let (got, _) = tokio::time::timeout(Duration::from_secs(10), job).await.expect("чужой ордер не держит").unwrap();
        assert!(matches!(got, Choice::Deliver(_) | Choice::SellBack(_)), "{got:?}");
        let asked = count();
        assert!(!foreign_job.is_finished() && one > 1 && asked == 2 * one, "расчётов два, второй — после своей продажи: вопросов {asked}, в одном {one}");
        drop(foreign);
        foreign_job.abort();
        let _ = foreign_job.await;

        // Чужого ордера нет: ждать заставляет только свой.
        let (own, own_job) = order(&t, &a);
        a_while().await;
        let job = choosing(&t, &x);
        a_while().await;
        // Пока ордер идёт, расчёт был один: он отказывает до вопроса о цене продажи.
        let asked = count();
        assert!(!job.is_finished() && asked <= 1, "ордер своей пары ещё идёт: вопросов {asked}");
        assert!(own.send(Ok(())).is_ok());
        own_job.await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), job).await.expect("ордер кончился").unwrap();
    });
}

/// Чем кончилась чужая продажа за USDT, неизвестно: сколько монет ушло со счёта, не знает никто, а счёт у пар один — сделка за USDC ждёт разбора, и это записано.
#[test]
fn unknown_outcome_of_another_pair_holds_the_coin() {
    timed(async {
        let (t, x, f, _) = neighbours("lost").await;
        let (end, job) = order(&t, &f);
        a_while().await;
        let lost = OpError { code: Some(ErrorCode::OutcomeUnknown), sent: true, ..OpError::not_configured("тест: ответ потерян".into()) };
        assert!(end.send(Err(lost)).is_ok());
        job.await.unwrap();
        let job = choosing(&t, &x);
        let waits = || t.core.deals().into_iter().find(|x| x.id == "x1").is_some_and(|x| x.timeline.iter().any(|(_, l)| l.contains("«довезти» ждёт разбора сделки f1")));
        for _ in 0..500 {
            if waits() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(waits() && !job.is_finished());
        job.abort();
    });
}

/// Чужая сделка монеты на bingx с неизвестным исходом продажи.
async fn lost_deal(t: &Desk, plan: &Calc) -> Deal {
    let mut z = Deal::new("z1".into(), plan.direction.clone(), serde_json::to_value(plan).unwrap(), plan.profit_usd);
    (z.at, z.step, z.qty, z.sale_unsure) = (v("bingx"), Step::Halted, d("500"), true);
    ledger::save(&t.core, &z).await;
    z
}

/// Сделка ждёт разбора `z`; `f` случается за это время, потом `z` разобрана.
async fn after_the_wait(t: &Desk, x: &Deal, z: &Deal, f: impl FnOnce()) -> (Choice, Deal) {
    let job = choosing(t, x);
    let waits = || t.core.deals().into_iter().find(|y| y.id == x.id).is_some_and(|y| y.timeline.iter().any(|(_, l)| l.contains("«довезти» ждёт разбора сделки z1")));
    for _ in 0..500 {
        if waits() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(waits() && !job.is_finished(), "ждёт разбора");
    f();
    let mut z = z.clone();
    z.sale_unsure = false;
    ledger::save(&t.core, &z).await;
    tokio::time::timeout(Duration::from_secs(10), job).await.expect("разобрана").unwrap()
}

/// Решение 771. Пока частичная покупка ждала разбора чужой сделки, биржа закрыла вывод монеты на mexc или ввод на bingx: не довозят. На mexc дают 0,99 — убыток 5,48401 из 499, это 1,099 %:
/// при пороге 1,1 — продают, при 1,09 и без порога решает человек; в плюс (по 1,01 — 4,48601) продают и без порога. То же, когда записи сети больше нет, справочник старше срока и когда вместе со
/// вводом пропала цена на bingx. Открыто, закрыто не то (вывод на bingx, ввод на mexc), закрыт чужой токен с тем же тикером — довозят. Цены нет, а ввод открыт — продают, как и раньше, при любом
/// убытке. Бирж ни о чём не спрашивают. Так же у бота без списка валют.
#[test]
fn closed_transfer_after_a_long_wait_is_seen() {
    timed(async {
        for (list, cur, buy) in [(vec!["USDT", "USDC"], "USDC", "1"), (vec![], "USDT", "0.998")] {
            for (n, back, max, want) in [
                ("ввод", "0.99", Some("1.1"), "назад"),
                ("вывод", "0.99", Some("1.1"), "назад"),
                ("ввод", "0.99", Some("1.09"), "человек"),
                ("вывод", "0.99", Some("1.09"), "человек"),
                ("ввод", "0.99", None, "человек"),
                ("ввод", "1.01", None, "назад"),
                ("нет записи", "0.99", Some("1.1"), "назад"),
                ("нет записи", "0.99", Some("1.09"), "человек"),
                ("старый", "0.99", Some("1.1"), "назад"),
                ("старый", "0.99", Some("1.09"), "человек"),
                ("ввод и цена", "0.99", Some("1.1"), "назад"),
                ("ввод и цена", "0.99", Some("1.09"), "человек"),
                ("цена", "0.99", Some("1.09"), "как раньше"),
                ("открыто", "0.99", Some("1.1"), "довезти"),
                ("не то", "0.99", Some("1.1"), "довезти"),
                ("чужой", "0.99", Some("1.1"), "довезти"),
            ] {
                let t = Desk::new(&format!("part-shut-{cur}-{n}-{back}-{max:?}"), BSC, "USDT", &list).await;
                let k = if cur == "USDC" { Decimal::ONE } else { d("0.998") };
                t.price("mexc", X, cur, buy);
                t.price("mexc", "USDC", "USDT", "0.9981");
                t.price("bingx", X, "USDT", "1.0110");
                t.price("bingx", "USDC", "USDT", "0.9993");
                if let Some(max) = max {
                    set(&t.core, "stuck.relay_max_loss_pct", Scope::Global, json!(max)).await;
                }
                let plan = t.plan(&t.way(("mexc", cur), ("bingx", "USDT")), "1000").await;
                let x = bought(&t, &plan, "s1", buy).await;
                let z = lost_deal(&t, &plan).await;
                t.price("mexc", X, cur, &(d(back) * k).to_string());
                let had = t.nets_asked();
                let (got, x) = after_the_wait(&t, &x, &z, || match n {
                    "ввод" => t.edit("bingx", X, |i| i.deposit_enabled = false),
                    "вывод" => t.edit("mexc", X, |i| i.withdraw_enabled = false),
                    "нет записи" => t.edit("bingx", X, |i| i.asset.contract = None),
                    "старый" => t.edit("bingx", X, |i| i.updated_at -= chrono::Duration::hours(5)),
                    "ввод и цена" => {
                        t.edit("bingx", X, |i| i.deposit_enabled = false);
                        t.no_price("bingx", X, "USDT");
                    }
                    "цена" => t.no_price("bingx", X, "USDT"),
                    "чужой" => {
                        let mut nets = t.core.inner.networks.write().unwrap();
                        let rows = std::sync::Arc::make_mut(nets.get_mut(&v("bingx")).unwrap());
                        let mut other = rows.iter().find(|i| i.asset.ticker == X).unwrap().clone();
                        (other.asset.contract, other.deposit_enabled) = (Some(alloy_primitives::Address::repeat_byte(0x11)), false);
                        rows.insert(0, other);
                    }
                    "не то" => {
                        t.edit("bingx", X, |i| i.withdraw_enabled = false);
                        t.edit("mexc", X, |i| i.deposit_enabled = false);
                    }
                    _ => {}
                })
                .await;
                let what = format!("{cur}, {n}, {back}, {max:?}: {got:?}");
                assert_eq!(t.nets_asked(), had, "{what}");
                let shut = match n {
                    "вывод" => "mexc: вывод XCOIN закрыт",
                    "нет записи" => "bingx: записи сети XCOIN в справочнике больше нет",
                    "старый" => "старше venue.networks_stale_s",
                    _ => "bingx: ввод XCOIN закрыт",
                };
                let said = x.timeline.iter().any(|(_, l)| l.contains(shut));
                match (want, got) {
                    ("назад", Choice::SellBack(sum)) => assert!(said && sum == if back == "0.99" { d("-5.48401") } else { d("4.486010") }, "{what}"),
                    ("человек", Choice::Neither(why)) => {
                        let over = if max.is_some() { "выше порога" } else { "не задана настройка stuck.relay_max_loss_pct" };
                        assert!(said && why.contains(shut) && why.contains(over), "{what}");
                    }
                    ("как раньше", Choice::SellBack(sum)) => assert!(!said && sum == d("-5.48401"), "{what}"),
                    ("довезти", Choice::Deliver(_)) => assert!(!said, "{what}"),
                    _ => panic!("{what}: ждали «{want}»"),
                }
            }
        }
    });
}

/// Разобрали одну чужую сделку, а неизвестна ещё вторая: ждут и её, и проверка после обеих — одна.
#[test]
fn two_unknown_outcomes_in_a_row() {
    timed(async {
        let t = exchanges("two").await;
        set(&t.core, "stuck.relay_max_loss_pct", Scope::Global, json!("1.09")).await;
        let plan = t.plan(&t.way(("mexc", "USDC"), ("bingx", "USDT")), "1000").await;
        let x = bought(&t, &plan, "s1", "1").await;
        let z = lost_deal(&t, &plan).await;
        let mut other = z.clone();
        other.id = "z2".into();
        t.price("mexc", X, "USDC", "0.99");
        let (core, second) = (t.core.clone(), other.clone());
        let (got, x) = {
            // Вторая становится неизвестной раньше, чем разобрана первая.
            ledger::save(&core, &second).await;
            let job = choosing(&t, &x);
            let waits = |id: &str| t.core.deals().into_iter().find(|y| y.id == "s1").is_some_and(|y| y.timeline.iter().any(|(_, l)| l.contains(&format!("ждёт разбора сделки {id}"))));
            let mut left = vec![z, other];
            while !left.is_empty() {
                for _ in 0..500 {
                    if left.iter().any(|z| waits(&z.id)) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                let i = left.iter().position(|z| waits(&z.id)).expect("ждёт одну из них");
                let mut z = left.remove(i);
                if left.is_empty() {
                    t.edit("bingx", X, |i| i.deposit_enabled = false);
                }
                assert!(!job.is_finished());
                z.sale_unsure = false;
                ledger::save(&t.core, &z).await;
            }
            tokio::time::timeout(Duration::from_secs(10), job).await.expect("разобраны обе").unwrap()
        };
        let Choice::Neither(why) = got else { panic!("{got:?}") };
        assert!(why.contains("bingx: ввод XCOIN закрыт") && why.contains("выше порога"), "{why}");
        assert_eq!(x.timeline.iter().filter(|(_, l)| l.contains("(решение 771)")).count(), 1, "{:?}", x.timeline);
    });
}

/// Сделка не ждала вовсе или ждала только конца ордера своей пары — проверки нет, как и раньше: довозят, хотя ввод закрыт.
#[test]
fn closed_transfer_without_the_wait_is_as_before() {
    timed(async {
        let (t, mut x, _, a) = neighbours("calm").await;
        t.edit("bingx", X, |i| i.deposit_enabled = false);
        t.edit("mexc", X, |i| i.withdraw_enabled = false);
        let (own, own_job) = order(&t, &a);
        a_while().await;
        let job = choosing(&t, &x);
        a_while().await;
        assert!(!job.is_finished() && own.send(Ok(())).is_ok());
        own_job.await.unwrap();
        let (got, after) = tokio::time::timeout(Duration::from_secs(10), job).await.expect("ордер кончился").unwrap();
        assert!(matches!(got, Choice::Deliver(_)), "{got:?}");
        assert!(!after.timeline.iter().any(|(_, l)| l.contains("закрыт")), "{:?}", after.timeline);
        let got = choose(&t.core, &mut x).await;
        assert!(matches!(got, Choice::Deliver(_)), "{got:?}");
    });
}
