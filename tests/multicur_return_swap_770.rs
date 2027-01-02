//! Файл: tests/multicur_return_swap_770.rs
//! Что проверяет: решение 770, П6.4, часть Б — возврат с обменом по снимку сделки: обмен до вывода и вывод полученного одной цепочкой; продано на площадке покупки в другой
//! валюте — обмен на месте; база не приняла итог обмена — вывода нет, приняла — он один; вывод валюты плана закрылся — маршрут другой, пока денег не меняли; «Перегнать» без
//! записи не отправляет.
//! Проверка механизма, не запись: суммы, стаканы и ответы бирж составлены. До П7.5 такие сделки бот не открывает — проверяется с записи сделки.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_way,multicur_swap,multicur_ledger,multicur_money,multicur_net,t533}_common, arb::core.

#[path = "multicur_way_common/both.rs"]
mod both;
mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod multicur_way_common;
mod t533_common;

use std::time::Duration;

use arb::core::cash_return_hold::held;
use arb::core::cash_return_parts::{Spot, part};
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::{Back, Goes, SwapPlan};
use arb::core::types::*;
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::core::deal_group::{DealGroup, GroupSum};
use arb::core::proceeds_ledger::CashPart;
use arb::core::{Core, cash_return_parts as parts, cash_swap, ledger, manual_cash};
use arb::settings::scope::Scope;
use both::{book, both, network, process, restart};
use multicur_ledger_common::fill;
use multicur_money_common::{d, deal, usdc, way};
use multicur_net_common::{ETHEREUM, big};
use multicur_swap_common::Act;
use multicur_way_common::{Say, of, until};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

/// Продажа за `cur` на `at`: в учёт выручки и в сделку.
async fn sale(core: &Core, x: &mut Deal, (at, cur, sum): (&str, &str, &str)) {
    let cash = if cur == "USDT" { Cash::Base } else { Cash::Named(cur.into()) };
    arb::core::proceeds_ledger::add(core, x, &v(at), &cash, d(sum)).await;
    x.sells.push(fill(at, &x.direction.asset, cash, Side::Sell, "1", sum, &[]));
}

/// Сделка BingX → MEXC, куплено за USDT, продано за `sums`; ещё не закрыта.
async fn sold(core: &Core, id: &str, sums: &[(&str, &str, &str)]) -> Deal {
    let mut x = deal(id, way(Some(ETHEREUM.chain()), "bingx", "mexc"), vec![]);
    (x.step, x.at, x.invested) = (Step::Selling, v("mexc"), d("1"));
    for one in sums {
        sale(core, &mut x, *one).await;
    }
    x
}

fn swap(at: &str, give: &str, take: &str) -> SwapPlan {
    SwapPlan { at: v(at), give: give.into(), take: take.into(), base: "USDC".into(), buy: take == "USDC" }
}

/// План: домой едет сама USDC, а на BingX меняется на USDT.
fn swapped_at_home(core: &Core, x: &mut Deal) {
    let cash = x.cash.as_mut().unwrap();
    (cash.goes, cash.back) = (Some(Goes::Route), Some(Back { cur: "USDC".into(), asset: usdc(core), net: "ETH".into(), before: None, after: Some(swap("bingx", "USDC", "USDT")) }));
}

/// План: выручка в USDC меняется на MEXC, домой едет USDT.
fn planned(core: &Core, x: &mut Deal) {
    let main = arb::core::registry_chains::usdt_of(core, Some(&ETHEREUM.chain())).unwrap();
    let asset = Asset { ticker: "USDT".into(), chain: Some(ETHEREUM.chain()), contract: Some(main) };
    let cash = x.cash.as_mut().unwrap();
    (cash.goes, cash.back) = (Some(Goes::Route), Some(Back { cur: "USDT".into(), asset, net: "ETH".into(), before: Some(swap("mexc", "USDC", "USDT")), after: None }));
}

async fn close(core: &Core, mut x: Deal) {
    ledger::save(core, &x).await;
    ledger::finish(core, &mut x, Step::Closed, "продано").await;
}

fn state(core: &Core, id: &str, at: &str) -> UsdtReturn {
    part(&of(core, id), &Spot::from(&v(at))).unwrap_or_else(|| panic!("{id}: части на {at} нет")).clone()
}

fn back(core: &Core, id: &str, at: &str) -> bool {
    matches!(state(core, id, at), UsdtReturn::Done { .. })
}

async fn a_while() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

/// База не принимает записи сделки a1, в которых есть `body`; пусто — снова принимает.
async fn refuse(core: &Core, body: &str) {
    let mut sql = "DROP TRIGGER IF EXISTS stop_770;".to_string();
    if !body.is_empty() {
        sql += &format!("CREATE TRIGGER stop_770 BEFORE INSERT ON core_state WHEN NEW.id = 'a1' AND NEW.body LIKE '%{body}%' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END;");
    }
    core.inner.deps.db.ledger().write(move |c| c.execute_batch(&sql)).await.unwrap();
}

/// 100 USDC → 99,99 USDT на MEXC → вывод USDT: обмен один, вывод один и на полученное; часть вернулась с обменом и его затратами.
#[test]
fn revenue_is_swapped_and_goes_home() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-before").await;
        mexc.put("USDC", "100");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        close(&core, x).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!(mexc.sent(), [d("100")]);
        assert_eq!(tills.sent(), [("mexc".into(), "USDT".into(), "ETH".into(), d("99.99"))]);
        assert_eq!(tills.ids(), ["a1u"]);
        let UsdtReturn::Done { cur, credited, swaps, .. } = state(&core, "a1", "mexc") else { unreachable!() };
        assert_eq!((cur.as_deref(), credited, swaps.len(), swaps[0].given, swaps[0].got), (Some("USDT"), d("99.99"), 1, d("100"), d("99.99")));
        assert!(of(&core, "a1").timeline.iter().any(|(_, t)| t.contains("обмен выручки 100 USDC → USDT")));
        for cur in ["USDC", "USDT"] {
            assert_eq!(held(&core, &v("mexc"), None, cur).amount, d("0"), "{cur}");
        }
    });
}

/// Обмен идёт — обе суммы закреплены; вторая валюта той же биржи своего обмена не ждёт.
#[test]
fn other_currency_does_not_wait_for_the_swap() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-two").await;
        mexc.put("USDC", "100");
        mexc.put("USDT", "60");
        mexc.act(&[Act::Hang]);
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100"), ("mexc", "USDT", "60")]).await;
        planned(&core, &mut x);
        close(&core, x).await;
        let ends = || arb::core::cash_return_parts::all(&of(&core, "a1")).iter().filter(|p| matches!(p, UsdtReturn::Done { .. })).count();
        until("USDT дома", &core, || ends() == 1).await;
        assert_eq!(tills.sent().iter().map(|x| (x.1.as_str(), x.3)).collect::<Vec<_>>(), [("USDT", d("60"))]);
        assert_eq!(held(&core, &v("mexc"), None, "USDC").amount, d("100"));
        mexc.open();
        until("обе", &core, || ends() == 2).await;
        assert_eq!(tills.sent().len(), 2);
    });
}

/// Продано на бирже покупки за USDC, а куплено за USDT: обмен на месте, вывода нет. За USDT — уже дома, частей нет.
#[test]
fn money_at_home_is_swapped_in_place() {
    big(async {
        let (core, _, bingx, tills) = both("770-rs-home").await;
        bingx.put("USDC", "50");
        close(&core, sold(&core, "a1", &[("bingx", "USDC", "50")]).await).await;
        until("обменяна", &core, || back(&core, "a1", "bingx")).await;
        let UsdtReturn::Done { cur, credited, swaps, .. } = state(&core, "a1", "bingx") else { unreachable!() };
        assert_eq!((cur.as_deref(), credited, swaps.len()), (Some("USDT"), d("49.995"), 1));
        assert_eq!((bingx.sent(), tills.sent().len()), (vec![d("50")], 0));
        close(&core, sold(&core, "a2", &[("bingx", "USDT", "50")]).await).await;
        a_while().await;
        assert!(of(&core, "a2").usdt_return.is_none());
        assert_eq!(bingx.sent().len(), 1);
    });
}

/// Продано не там, где по плану, и в другой валюте: биржа покупки её держит — едет как есть, без обмена и плана.
#[test]
fn money_out_of_the_plan_goes_as_it_is() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-as-is").await;
        mexc.put("USDC", "40");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "40")]).await;
        planned(&core, &mut x);
        // План — про продажу на DEX, а монету перегнали и продали на MEXC.
        x.direction.sell_on = v("ethereum_dex");
        close(&core, x).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent().len(), tills.sent()[0].1.as_str(), tills.sent().len()), (0, "USDC", 1));
    });
}

/// Строки хронологии о том, чего ждёт возврат.
fn waits(core: &Core, id: &str) -> Vec<String> {
    let all = of(core, id).timeline.into_iter().map(|(_, t)| t);
    all.filter(|t| t.starts_with("Возврат стоит: ") || t.starts_with("Возврат ждёт вас: ")).collect()
}

/// Биржа покупки этой валюты не принимает: маршрут ищется от места, где лежат деньги, — обмен там же и вывод USDT. Стакана пары сейчас нет — деньги на месте и в резерве,
/// человека не зовут; кадр пришёл — возврат идёт сам.
#[test]
fn route_is_found_from_where_the_money_is() {
    big(async {
        for works in [true, false] {
            let (core, mexc, _, tills) = both(&format!("770-rs-find-{works}")).await;
            mexc.put("USDC", "40");
            network(&core, "bingx", "USDC", false, false);
            if works {
                book(&core, "mexc");
            }
            close(&core, sold(&core, "a1", &[("mexc", "USDC", "40")]).await).await;
            if !works {
                until("ждёт", &core, || !waits(&core, "a1").is_empty()).await;
                a_while().await;
                let told = waits(&core, "a1");
                assert!(told.len() == 1 && told[0].starts_with("Возврат стоит: ") && told[0].contains("выручку не вернуть") && told[0].contains("стакана"), "{told:?}");
                assert!(state(&core, "a1", "mexc").unasked().is_some(), "{:?}", state(&core, "a1", "mexc"));
                assert_eq!((held(&core, &v("mexc"), None, "USDC").amount, mexc.sent().len(), tills.sent().len()), (d("40"), 0, 0));
                book(&core, "mexc");
                core.inner.swaps.frame(&v("mexc"));
            }
            until("вернулась", &core, || back(&core, "a1", "mexc")).await;
            assert_eq!((mexc.sent(), tills.sent()[0].1.as_str(), tills.sent().len()), (vec![d("40")], "USDT", 1));
            assert_eq!(of(&core, "a1").cash.unwrap().ways.len(), 1, "маршрут записан за частью");
        }
    });
}

/// Сети закрыты или пары обмена у биржи нет: человеку сообщают один раз, сколько бы раз справочник ни пересобрали и после перезапуска тоже; появилось — возврат идёт сам.
#[test]
fn closed_networks_call_the_person_once() {
    big(async {
        for pairless in [false, true] {
            let (core, mexc, bingx, tills) = both(&format!("770-rs-nowhere-{pairless}")).await;
            mexc.put("USDC", "40");
            network(&core, "bingx", "USDC", false, false);
            network(&core, "mexc", "USDT", true, pairless);
            book(&core, "mexc");
            if pairless {
                multicur_swap_common::pairs(&core, "mexc", vec![]);
            }
            close(&core, sold(&core, "a1", &[("mexc", "USDC", "40")]).await).await;
            until("человеку", &core, || !waits(&core, "a1").is_empty()).await;
            let core = restart(core, [&mexc, &bingx], &tills).await;
            if pairless {
                multicur_swap_common::pairs(&core, "mexc", vec![]);
            }
            for _ in 0..3 {
                core.inner.swaps.pairs();
                a_while().await;
            }
            assert_eq!(called(&core).await, 1, "{pairless}");
            let why = if pairless { "пары у биржи нет" } else { "USDT — mexc: вывод USDT" };
            let told = waits(&core, "a1");
            assert!(told.iter().any(|t| t.starts_with("Возврат ждёт вас: ") && t.contains(why)), "{told:?}");
            assert_eq!((held(&core, &v("mexc"), None, "USDC").amount, mexc.sent().len(), tills.sent().len()), (d("40"), 0, 0));
            if pairless {
                book(&core, "mexc");
                multicur_swap_common::pairs(&core, "mexc", vec![multicur_swap_common::rules("0.1", "5")]);
            } else {
                network(&core, "bingx", "USDC", false, true);
            }
            until("вернулась", &core, || back(&core, "a1", "mexc")).await;
            let (swapped, cur) = if pairless { (1, "USDT") } else { (0, "USDC") };
            assert_eq!((mexc.sent().len(), tills.sent()[0].1.as_str(), tills.sent().len()), (swapped, cur, 1));
        }
    });
}

/// Сколько раз человеку сообщили, что возврат ждёт.
async fn called(core: &Core) -> usize {
    let log = core.inner.deps.journal.list(1000, None).await.unwrap();
    log.iter().filter(|r| r.message.contains("человеку сообщено, что возврат ждёт")).count()
}

/// Две части с одной суммой, валютой и путём: о каждой сказано отдельно.
#[test]
fn equal_parts_are_told_apart() {
    big(async {
        let (core, _, _, _) = both("770-rs-equal").await;
        network(&core, "bingx", "USDC", false, false);
        network(&core, "mexc", "USDT", true, false);
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "80")]).await;
        x.step = Step::Closed;
        let part = |no| UsdtReturn::later(d("40"), "USDC", &Spot { at: v("mexc"), no }, v("bingx"));
        (x.usdt_return, x.usdt_return_parts) = (Some(part(None)), vec![part(Some(2))]);
        ledger::save(&core, &x).await;
        cash_swap::resume(&core);
        until("обе", &core, || waits(&core, "a1").len() == 2).await;
        for _ in 0..3 {
            core.inner.swaps.pairs();
            a_while().await;
        }
        let told = waits(&core, "a1");
        assert!(told.len() == 2 && told.iter().filter(|t| t.contains("(часть 2)")).count() == 1, "{told:?}");
        assert_eq!(called(&core).await, 2);
    });
}

/// Срок справочника сетей не задан: свежим он сам не станет — человека зовут. Задали — возврат идёт.
#[test]
fn missing_setting_calls_the_person() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-unset").await;
        mexc.put("USDC", "40");
        network(&core, "bingx", "USDC", false, false);
        book(&core, "mexc");
        core.inner.deps.settings.set("venue.networks_stale_s", Scope::Venue("mexc".into()), None, "тест").await.unwrap();
        close(&core, sold(&core, "a1", &[("mexc", "USDC", "40")]).await).await;
        until("человеку", &core, || !waits(&core, "a1").is_empty()).await;
        let told = waits(&core, "a1");
        assert!(told[0].starts_with("Возврат ждёт вас: ") && told[0].contains("venue.networks_stale_s"), "{told:?}");
        assert_eq!(tills.sent(), []);
        set(&core, "venue.networks_stale_s", Scope::Venue("mexc".into()), json!(3600)).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent().len(), tills.sent()[0].1.as_str()), (1, "USDT"));
    });
}

/// Две причины сменяют друг друга: каждая названа один раз.
#[test]
fn changing_reasons_do_not_pile_up() {
    big(async {
        let (core, mexc, _, _) = both("770-rs-reasons").await;
        mexc.put("USDC", "40");
        network(&core, "bingx", "USDC", false, false);
        close(&core, sold(&core, "a1", &[("mexc", "USDC", "40")]).await).await;
        for _ in 0..5 {
            for open in [false, true] {
                network(&core, "mexc", "USDT", true, open);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        let told = waits(&core, "a1");
        let of = |what: &str| told.iter().filter(|t| t.contains(what)).count();
        assert_eq!((told.len(), of("не подтверждён; "), of("стакана")), (2, 2, 1), "{told:?}");
    });
}

/// K у биржи покупки пока нет, но пара для него есть: человека не зовут. Пара пропала, пока часть ждёт, — сам K не появится: зовут один раз. K задали — часть его узнаёт и едет.
#[test]
fn rate_without_a_pair_calls_the_person() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-no-rate").await;
        mexc.put("USDC", "40");
        multicur_swap_common::pairs(&core, "mexc", vec![]);
        set(&core, "venue.quote_k_manual", Scope::Venue("bingx".into()), json!(false)).await;
        let no_rate = |why: &str| core.inner.cash_rates.whys().get(&("bingx".to_string(), "USDC".to_string())).is_some_and(|x| x.contains(why));
        until("стакана нет", &core, || no_rate("стакана USDC/USDT")).await;
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "40")]).await;
        x.cash.as_mut().unwrap().k.retain(|k| k.venue != v("bingx") || k.cur != "USDC");
        close(&core, x).await;
        until("ждёт", &core, || !waits(&core, "a1").is_empty()).await;
        a_while().await;
        let told = waits(&core, "a1");
        assert!(told.len() == 1 && told[0].starts_with("Возврат стоит: ") && told[0].contains("нет K для USDC на BingX"), "{told:?}");
        assert_eq!(called(&core).await, 0);
        multicur_swap_common::pairs(&core, "bingx", vec![]);
        core.request_rebuild();
        until("пары нет", &core, || no_rate("задайте K вручную")).await;
        until("человеку", &core, || waits(&core, "a1").len() == 2).await;
        for _ in 0..3 {
            core.inner.swaps.pairs();
            a_while().await;
        }
        let told = waits(&core, "a1");
        assert!(told.len() == 2 && told[1].starts_with("Возврат ждёт вас: ") && told[1].contains("нет K для USDC на BingX"), "{told:?}");
        assert_eq!(called(&core).await, 1);
        assert_eq!(tills.sent(), []);
        set(&core, "venue.quote_k_manual", Scope::Venue("bingx".into()), json!(true)).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent().len(), tills.sent()[0].1.as_str(), tills.sent().len()), (0, "USDC", 1));
    });
}

/// Пауза опроса длиннее теста, пересборки нет: часть, которой не хватало K, будит само его появление.
#[test]
fn new_rate_wakes_the_waiting_part() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-rate-wakes").await;
        mexc.put("USDC", "40");
        multicur_swap_common::pairs(&core, "mexc", vec![]);
        set(&core, "venue.order_poll_ms", Scope::Venue("mexc".into()), json!(600_000)).await;
        core.inner.deps.settings.set("venue.quote_k", Scope::Venue("bingx".into()), None, "тест").await.unwrap();
        until("K нет", &core, || core.inner.cash_rates.whys().contains_key(&("bingx".to_string(), "USDC".to_string()))).await;
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "40")]).await;
        x.cash.as_mut().unwrap().k.retain(|k| k.venue != v("bingx") || k.cur != "USDC");
        close(&core, x).await;
        until("человеку", &core, || waits(&core, "a1").iter().any(|t| t.starts_with("Возврат ждёт вас: "))).await;
        a_while().await;
        assert_eq!((waits(&core, "a1").len(), tills.sent()), (1, vec![]));
        // Биржи стенда на подписку не отвечают, а при неудавшейся подписке любая настройка просит пересборку (rebuild_rule.rs retry_on): она разбудила бы часть вместо K.
        assert!(core.inner.subs.lock().unwrap().any_failed(), "факт стенда");
        *core.inner.subs.lock().unwrap() = Default::default();
        set(&core, "venue.quote_k", Scope::Venue("bingx".into()), json!(["USDC 0.5"])).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((tills.sent().len(), tills.sent()[0].1.as_str()), (1, "USDC"));
    });
}

/// Пока часть ждала, она уже меняется, а обмена никто не ведёт (так бывает после паники сразу за записью обмена): ожидание кончается и начинает его.
#[test]
fn recorded_swap_is_started_by_the_waiting_task() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-panic").await;
        mexc.put("USDC", "40");
        network(&core, "bingx", "USDC", false, false);
        close(&core, sold(&core, "a1", &[("mexc", "USDC", "40")]).await).await;
        until("ждёт", &core, || !waits(&core, "a1").is_empty()).await;
        let mut x = of(&core, "a1");
        x.usdt_return = Some(UsdtReturn::change(d("40"), ("USDC", "USDT"), &Spot::from(&v("mexc")), v("bingx")));
        ledger::save(&core, &x).await;
        core.inner.swaps.pairs();
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent(), tills.sent().len()), (vec![d("40")], 1));
    });
}

/// Продано за 40 USDT и 150 USDC, USDC обменяны на MEXC, оба вывода биржа отклонила. Повтор и «Перегнать» везут каждую часть целиком: обменянная больше выручки в USDT. То же
/// у носителя общего возврата группы: чужая выручка — не потолок.
#[test]
fn swapped_part_goes_whole_after_a_refusal() {
    big(async {
        for (retry, group) in [(true, false), (false, false), (false, true), (true, true)] {
            let (core, mexc, _, tills) = both(&format!("770-rs-whole-{retry}-{group}")).await;
            if retry {
                set(&core, "usdt.return_retry_s", Scope::Global, json!(1)).await;
                set(&core, "usdt.return_retries_max", Scope::Global, json!(3)).await;
            }
            let want = if group { vec![d("99.99")] } else { vec![d("40"), d("149.985")] };
            tills.say(&vec![Say::Poor; want.len()]);
            if group {
                mexc.put("USDT", "99.99");
                unasked(&core).await;
                let mut x = of(&core, "a1");
                let sum = GroupSum { deals: vec!["b1".into()], usdt: d("10"), ..GroupSum::default() };
                x.group = Some(Box::new(DealGroup { sum: Some(sum), ..DealGroup::new("a1") }));
                ledger::save(&core, &x).await;
                cash_swap::resume(&core);
            } else {
                mexc.put("USDC", "150");
                mexc.put("USDT", "40");
                let mut x = sold(&core, "a1", &[("mexc", "USDC", "150"), ("mexc", "USDT", "40")]).await;
                planned(&core, &mut x);
                close(&core, x).await;
            }
            let all = || parts::all(&of(&core, "a1")).into_iter().cloned().collect::<Vec<_>>();
            if !retry {
                until("отказ", &core, || all().len() == want.len() && all().iter().all(|p| matches!(p, UsdtReturn::NotReturned { .. }))).await;
                for p in all() {
                    let deal_id = parts::key(&of(&core, "a1"), p.spot());
                    manual_cash::command(&core, &ManualAction::UsdtRetry { deal_id, not_sent: None, small: false }, "тест").await.expect("своё действие").unwrap();
                }
            }
            until("вернулись", &core, || all().len() == want.len() && all().iter().all(|p| matches!(p, UsdtReturn::Done { .. }))).await;
            let mut went: Vec<Decimal> = tills.st().taken.values().map(|r| r.amount).collect();
            went.sort();
            assert_eq!(went, want, "повтор {retry}, группа {group}");
            let mut done: Vec<Decimal> = all().iter().map(UsdtReturn::amount).collect();
            done.sort();
            assert_eq!(done, want);
        }
    });
}

/// База не приняла итог обмена: вывода нет. Приняла — один вывод на всё полученное, затраты обмена не удвоены.
#[test]
fn received_money_leaves_after_the_record() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-base").await;
        mexc.put("USDC", "100");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        x.result_usd = Some(d("10"));
        let day = || core.inner.risk.lock().unwrap().day.final_usd;
        refuse(&core, "\"state\":\"pending\"").await;
        close(&core, x).await;
        let closed = day();
        until("обменяно", &core, || state(&core, "a1", "mexc").unasked().is_some()).await;
        a_while().await;
        assert_eq!(day(), closed, "итог обмена не записан — в итог дня затраты не идут");
        assert_eq!(tills.sent(), [], "итог ещё не записан");
        assert!(state(&core, "a1", "mexc").unasked().is_some(), "вывода не просили");
        let told = of(&core, "a1").timeline.iter().filter(|(_, t)| t.contains("Возврат стоит: база не приняла")).count();
        assert_eq!(told, 1, "человек видит причину, и один раз");
        refuse(&core, "").await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent().len(), tills.sent().len(), tills.sent()[0].3), (1, 1, d("99.99")));
        let cash = of(&core, "a1").cash.unwrap();
        assert!(cash.steps.is_empty(), "шаги обмена ушли в часть: {:?}", cash.steps);
        // K(USDC) стенда — 0,5: обмен отдал 50, получил 99,99; перевод ничего не стоил.
        until("итог дня", &core, || day() == closed + d("49.99")).await;
        a_while().await;
        assert_eq!(day(), closed + d("49.99"), "затраты — один раз");
    });
}

/// Вывод USDT на MEXC закрыли до обмена: домой едет сама USDC, обмена нет; смена маршрута с причиной и затратами — одной строкой.
#[test]
fn closed_withdrawal_changes_the_route() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-closed").await;
        mexc.put("USDC", "100");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        network(&core, "mexc", "USDT", true, false);
        close(&core, x).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent().len(), tills.sent().len(), tills.sent()[0].1.as_str(), tills.sent()[0].3), (0, 1, "USDC", d("100")));
        let told: Vec<String> = of(&core, "a1").timeline.into_iter().map(|(_, t)| t).filter(|t| t.starts_with("Маршрут возврата сменён")).collect();
        assert!(told.len() == 1 && told[0].contains("затраты по плану") && told[0].contains("вывод USDC без обмена"), "{told:?}");
    });
}

/// Биржа сама закрыла вывод до срока, а в справочнике сеть открыта: обмена нет, причина названа; срок вышел — обмен и вывод по плану.
#[test]
fn shut_exchange_is_waited_for_before_the_swap() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-shut").await;
        mexc.put("USDC", "100");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        tills.st().shut = Some(std::time::Instant::now() + Duration::from_millis(1500));
        close(&core, x).await;
        let step = || state(&core, "a1", "mexc").swap().map(|c| c.step.words()).unwrap_or_default();
        until("ждёт", &core, || step().contains("закрыла вывод по частоте")).await;
        a_while().await;
        assert_eq!(mexc.sent().len(), 0);
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent().len(), tills.sent().len(), tills.sent()[0].1.as_str()), (1, 1, "USDT"));
        assert!(of(&core, "a1").timeline.iter().all(|(_, t)| !t.contains("Маршрут возврата сменён")));
    });
}

/// Биржа сама закрыла вывод до срока, а в справочнике сеть открыта: обмена нет, причина названа; срок вышел — обмен и вывод по плану.
#[test]
fn shut_exchange_is_waited_for_before_the_swap() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-shut").await;
        mexc.put("USDC", "100");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        tills.st().shut = Some(std::time::Instant::now() + Duration::from_millis(1500));
        close(&core, x).await;
        let step = || state(&core, "a1", "mexc").swap().map(|c| c.step.words()).unwrap_or_default();
        until("ждёт", &core, || step().contains("закрыла вывод по частоте")).await;
        a_while().await;
        assert_eq!(mexc.sent().len(), 0);
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent().len(), tills.sent().len(), tills.sent()[0].1.as_str()), (1, 1, "USDT"));
        assert!(of(&core, "a1").timeline.iter().all(|(_, t)| !t.contains("Маршрут возврата сменён")));
    });
}

/// Не проедет ничего: обмен ждёт справочник с причиной, денег не меняет; вывод открыли — идёт по плану. Обмен уже начат — маршрут прежний.
#[test]
fn no_route_waits_and_started_swap_keeps_its_own() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-wait").await;
        mexc.put("USDC", "100");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        for cur in ["USDT", "USDC"] {
            network(&core, "mexc", cur, true, false);
        }
        close(&core, x).await;
        let step = || state(&core, "a1", "mexc").swap().map(|c| c.step.words()).unwrap_or_default();
        until("ждёт", &core, || step().contains("не проедет")).await;
        a_while().await;
        assert_eq!((mexc.sent().len(), tills.sent().len()), (0, 0));
        // Первый ордер исполнится на 40, и вывод снова закроют: остаток меняется по прежнему маршруту.
        mexc.act(&[Act::Part("40"), Act::Hang]);
        network(&core, "mexc", "USDT", true, true);
        until("второй ордер", &core, || mexc.sent().len() == 2).await;
        network(&core, "mexc", "USDT", true, false);
        mexc.open();
        until("обменяно всё", &core, || state(&core, "a1", "mexc").swap().is_none()).await;
        network(&core, "mexc", "USDT", true, true);
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((tills.sent().len(), tills.sent()[0].1.as_str(), tills.sent()[0].3), (1, "USDT", d("99.99")));
    });
}

/// Обмен идёт, отдано 40 из 100, и вывод USDT закрыли, а USDC ещё проезжает: маршрут посреди обмена не меняется — иначе домой поехала бы вся сумма, часть которой уже отдана.
#[test]
fn started_swap_keeps_the_route_when_another_currency_could_go() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-middle").await;
        set(&core, "usdt.return_retry_s", Scope::Global, json!(1)).await;
        set(&core, "usdt.return_retries_max", Scope::Global, json!(30)).await;
        mexc.put("USDC", "100");
        // Второй ордер биржа отклоняет: обмен ждёт денег, ордера нет.
        mexc.act(&[Act::Part("40"), Act::No { code: arb::gateway::errors::ErrorCode::InsufficientBalance, unsent: true }]);
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        close(&core, x).await;
        let change = || state(&core, "a1", "mexc").swap();
        until("ждёт денег", &core, || change().is_some_and(|c| c.given == d("40") && matches!(c.step, arb::core::cash_return_state::Swap::Refused { .. }))).await;
        network(&core, "mexc", "USDT", true, false);
        core.inner.swaps.money(&v("mexc"), "USDC");
        until("обменяно всё", &core, || change().is_none()).await;
        network(&core, "mexc", "USDT", true, true);
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((tills.sent().len(), tills.sent()[0].1.as_str(), tills.sent()[0].3), (1, "USDT", d("99.99")));
        assert!(of(&core, "a1").timeline.iter().all(|(_, t)| !t.contains("Маршрут возврата сменён")));
    });
}

/// База отказывает ровно на снятии пометки «вывода не просили» — после обмена и у части, которая дождалась маршрута и едет как есть: вывода нет, пометка на месте, причина
/// названа. Приняла — вывод один; бот перезапущен, пока она отказывала, — тоже один.
#[test]
fn unsaved_mark_sends_nothing() {
    big(async {
        for (swapped, again) in [(true, false), (true, true), (false, false), (false, true)] {
            let (mut core, mexc, bingx, tills) = both(&format!("770-rs-mark-{swapped}-{again}")).await;
            mexc.put("USDC", "100");
            let sql = "CREATE TRIGGER mark_770 BEFORE INSERT ON core_state WHEN NEW.id = 'a1' AND NEW.body LIKE '%\"state\":\"pending\"%' AND NEW.body NOT LIKE '%\"unasked\":true%' \
                       BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END;";
            core.inner.deps.db.ledger().write(move |c| c.execute_batch(sql)).await.unwrap();
            let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
            if swapped {
                planned(&core, &mut x);
            } else {
                network(&core, "bingx", "USDC", false, false);
            }
            close(&core, x).await;
            if !swapped {
                until("ждёт маршрута", &core, || !waits(&core, "a1").is_empty()).await;
                network(&core, "bingx", "USDC", false, true);
            }
            let refused = |core: &Core| of(core, "a1").timeline.iter().filter(|(_, t)| t.starts_with("Возврат стоит: база не приняла")).count();
            until("база отказала", &core, || refused(&core) == 1).await;
            a_while().await;
            assert_eq!((tills.sent(), refused(&core)), (vec![], 1), "{swapped} {again}");
            // Бот повторяет запись раз в паузу опроса, и на время самой записи пометка в памяти снята (cash_return_job.rs asking).
            until("пометка на месте", &core, || state(&core, "a1", "mexc").unasked().is_some()).await;
            if again {
                core = restart(core, [&mexc, &bingx], &tills).await;
                a_while().await;
                assert_eq!(tills.sent(), []);
            }
            core.inner.deps.db.ledger().write(|c| c.execute_batch("DROP TRIGGER mark_770;")).await.unwrap();
            until("вернулась", &core, || back(&core, "a1", "mexc")).await;
            a_while().await;
            let (cur, sum) = if swapped { ("USDT", "99.99") } else { ("USDC", "100") };
            assert_eq!((tills.sent().len(), tills.sent()[0].1.as_str(), tills.sent()[0].3), (1, cur, d(sum)), "{swapped} {again}");
        }
    });
}

/// «Перегнать»: база не приняла запись — вывода нет, человеку причина, часть снова «не вернулись». Приняла — вывод один.
#[test]
fn pressed_return_needs_the_record() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-press").await;
        mexc.put("USDC", "50");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "50")]).await;
        x.step = Step::Closed;
        x.usdt_return = Some(UsdtReturn::NotReturned { result_at_failure: None, amount: d("50"), at: v("mexc"), why: "составлено".into(), maybe_sent: Some(false), cur: Some("USDC".into()), no: None });
        ledger::save(&core, &x).await;
        let press = async || manual_cash::command(&core, &ManualAction::UsdtRetry { deal_id: "a1".into(), not_sent: None, small: false }, "тест").await.expect("своё действие");
        refuse(&core, "\"state\":\"pending\"").await;
        let e = press().await.unwrap_err();
        assert!(e.contains("база не приняла"), "{e}");
        a_while().await;
        assert_eq!(tills.sent(), []);
        assert!(matches!(state(&core, "a1", "mexc"), UsdtReturn::NotReturned { maybe_sent: Some(false), .. }), "{:?}", state(&core, "a1", "mexc"));
        refuse(&core, "").await;
        press().await.unwrap();
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!(tills.sent().len(), 1);
        assert_eq!(usdc(&core).contract, tills.st().sent[0].1.asset.contract);
    });
}

/// Непроверенный ввод «Продано вручную» останавливает часть основной валюты, в которой он лежит; выручка бота в USDC едет без него.
#[test]
fn unproven_input_stops_only_its_own_currency() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-input").await;
        mexc.put("USDC", "40");
        mexc.put("USDT", "500");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "40"), ("mexc", "USDT", "10")]).await;
        arb::core::proceeds_ledger::add(&core, &mut x, &v("mexc"), &Cash::Base, d("30")).await;
        x.human_sales.push(arb::core::manual_own::human_sale::HumanSale {
            venue: v("mexc"), qty: Decimal::ONE, amount: d("30"), share: d("1"), hold: false, seen: false, saved: true, by: "тест".into(), at: chrono::Utc::now(), cur: None });
        close(&core, x).await;
        let at = |cur: &str| arb::core::cash_return_parts::all(&of(&core, "a1")).into_iter().find(|p| p.cur() == Some(cur)).cloned().unwrap();
        until("USDC дома", &core, || matches!(at("USDC"), UsdtReturn::Done { .. })).await;
        assert!(matches!(at("USDT"), UsdtReturn::NotReturned { amount, .. } if amount == d("40")), "{:?}", at("USDT"));
        assert_eq!(tills.sent().iter().map(|x| x.1.clone()).collect::<Vec<_>>(), ["USDC"]);
    });
}

/// Домой приехала USDC, а куплено за USDT: часть не «вернулась», а меняется на BingX; вернулась — после обмена, с затратами перевода и обмена. Пока меняется, деньги закреплены.
#[test]
fn arrived_money_is_swapped_at_home() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-after").await;
        mexc.put("USDC", "100");
        bingx.act(&[Act::Hang]);
        tills.st().fee = d("1");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        swapped_at_home(&core, &mut x);
        close(&core, x).await;
        until("ордер", &core, || bingx.sent().len() == 1).await;
        let c = state(&core, "a1", "mexc").swap().unwrap();
        assert_eq!((c.at.0.as_str(), c.after, c.amount), ("bingx", true, d("99")));
        assert_eq!((held(&core, &v("bingx"), None, "USDC").amount, held(&core, &v("mexc"), None, "USDC").amount), (d("99"), d("0")));
        assert!(of(&core, "a1").usdt_accepted.is_empty(), "вывод закончен");
        bingx.open();
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        let UsdtReturn::Done { cur, credited, swaps, cost, .. } = state(&core, "a1", "mexc") else { unreachable!() };
        // K(USDC) стенда — 0,5: перевод стоил 0,5, обмен отдал 49,5 и получил 98,9901.
        assert_eq!((cur.as_deref(), credited, swaps.len(), cost), (Some("USDT"), d("98.9901"), 1, Some(d("-48.9901"))));
        assert_eq!((mexc.sent().len(), tills.sent().len(), tills.sent()[0].1.as_str()), (0, 1, "USDC"));
        assert!(of(&core, "a1").cash.unwrap().steps.is_empty());
    });
}

/// Два обмена: USDC → USDT на MEXC, вывод USDT, USDT → USDC на BingX — куплено было за USDC.
#[test]
fn both_ends_are_swapped() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-ends").await;
        mexc.put("USDC", "100");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        let cash = x.cash.as_mut().unwrap();
        cash.buy = "USDC".into();
        cash.back.as_mut().unwrap().after = Some(swap("bingx", "USDT", "USDC"));
        close(&core, x).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        let UsdtReturn::Done { cur, swaps, .. } = state(&core, "a1", "mexc") else { unreachable!() };
        assert_eq!((cur.as_deref(), swaps.iter().map(|x| x.at.0.as_str()).collect::<Vec<_>>()), (Some("USDC"), vec!["mexc", "bingx"]));
        assert_eq!((mexc.sent().len(), bingx.sent().len(), tills.sent().len()), (1, 1, 1));
    });
}

/// Общий возврат выше максимума вывода: каждый пришедший кусок — своя часть и меняется сам; вернулись все.
#[test]
fn every_piece_is_swapped_by_itself() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-pieces").await;
        mexc.put("USDC", "100");
        for i in core.inner.networks.write().unwrap().get_mut(&v("mexc")).map(std::sync::Arc::make_mut).unwrap().iter_mut().filter(|i| i.asset.ticker == "USDC") {
            i.withdraw_max = Some(d("60"));
        }
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        swapped_at_home(&core, &mut x);
        x.group = Some(Box::new(DealGroup::new("a1")));
        close(&core, x).await;
        let parts = || arb::core::cash_return_parts::all(&of(&core, "a1")).into_iter().cloned().collect::<Vec<_>>();
        until("обе части", &core, || parts().len() == 2 && arb::core::cash_return_parts::all_done(&of(&core, "a1"))).await;
        assert_eq!(tills.sent().iter().map(|x| (x.1.as_str(), x.3)).collect::<Vec<_>>(), [("USDC", d("50")), ("USDC", d("50"))]);
        assert_eq!(tills.ids(), ["a1up1", "a1up2"]);
        assert_eq!(bingx.sent(), [d("50"), d("50")]);
        let mut spots: Vec<_> = parts().iter().map(|p| (p.spot().no, p.cur().unwrap().to_string())).collect();
        spots.sort();
        assert_eq!(spots, [(None, "USDT".to_string()), (Some(2), "USDT".to_string())]);
        assert!(of(&core, "a1").group.unwrap().pieces.is_none());
    });
}

/// Пришедшее ложится на счёт зачисления (BingX — Fund): его перекладывают на торговый, и обмен идёт. То же, если бота перезапустили в пути: приход найден поиском.
#[test]
fn money_on_the_fund_account_is_moved_first() {
    big(async {
        for broken in [false, true] {
            let (mut core, mexc, bingx, tills) = both(&format!("770-rs-fund-{broken}")).await;
            set(&core, "risk.outcome_poll_s", Scope::Global, json!(1)).await;
            set(&core, "transfer.max_time_s", Scope::Venue("bingx".into()), json!(60)).await;
            mexc.put("USDC", "100");
            tills.st().fund = true;
            tills.st().hidden = broken;
            let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
            swapped_at_home(&core, &mut x);
            close(&core, x).await;
            if broken {
                until("вывод принят", &core, || of(&core, "a1").usdt_accepted.iter().any(|a| a.clue.known())).await;
                a_while().await;
                core = restart(core, [&mexc, &bingx], &tills).await;
                tills.st().hidden = false;
            }
            until("вернулась", &core, || back(&core, "a1", "mexc")).await;
            let moved = tills.st().moved;
            assert_eq!((tills.sent().len(), moved, bingx.sent()), (1, 1, vec![d("100")]), "{broken}");
            let UsdtReturn::Done { cur, credited, .. } = state(&core, "a1", "mexc") else { unreachable!() };
            assert_eq!((cur.as_deref(), credited), (Some("USDT"), d("99.99")));
        }
    });
}

/// Обмен закончен и записан, а вывода ещё не просили — и бот перезапущен: вывод уходит сам, один раз, хотя повторы не заданы, а справочник сетей прочитан позже.
#[test]
fn unasked_withdrawal_goes_after_the_restart() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-unasked").await;
        mexc.put("USDT", "99.99");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        planned(&core, &mut x);
        x.step = Step::Closed;
        x.usdt_return = Some(UsdtReturn::Pending { amount: d("99.99"), from: v("mexc"), to: v("bingx"), cur: Some("USDT".into()), no: None, unasked: true });
        ledger::save(&core, &x).await;
        assert_eq!(tills.sent(), []);
        let core = restart(core, [&mexc, &bingx], &tills).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((tills.ids(), tills.sent()[0].3), (vec!["a1u".to_string()], d("99.99")));
    });
}

/// Обменяно, вывода не просили, а сделка в базе: часть Pending с пометкой.
async fn unasked(core: &Core) {
    let mut x = sold(core, "a1", &[("mexc", "USDC", "100")]).await;
    planned(core, &mut x);
    x.step = Step::Closed;
    let cost = arb::core::deal_cash::ReturnStep {
        at: v("mexc"),
        no: None,
        cost: d("0.01"),
        swap: Some(arb::core::cash_return_state::SwapDone { at: v("mexc"), give: "USDC".into(), take: "USDT".into(), given: d("100"), got: d("99.99"), fee: d("0"), rest: None }),
    };
    x.cash.as_mut().unwrap().steps.push(cost);
    x.usdt_return = Some(UsdtReturn::Pending { amount: d("99.99"), from: v("mexc"), to: v("bingx"), cur: Some("USDT".into()), no: None, unasked: true });
    ledger::save(core, &x).await;
}

/// После перезапуска биржи покупки в реестре нет: ждать нечего — сразу «не вернулись, вывода не просили», причина и кнопка.
#[test]
fn unasked_part_of_a_switched_off_exchange_goes_to_the_person() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-off").await;
        mexc.put("USDT", "99.99");
        unasked(&core).await;
        core.inner.deps.settings.set("venue.enabled", Scope::Venue("bingx".into()), Some(json!(false)), "тест").await.unwrap();
        let core = restart(core, [&mexc, &bingx], &tills).await;
        until("отказ", &core, || matches!(state(&core, "a1", "mexc"), UsdtReturn::NotReturned { .. })).await;
        let UsdtReturn::NotReturned { why, maybe_sent, amount, .. } = state(&core, "a1", "mexc") else { unreachable!() };
        assert!(why.contains("BingX выключена") && maybe_sent == Some(false) && amount == d("99.99"), "{why}");
        assert!(state(&core, "a1", "mexc").can_press(arb::core::cash_return_state::Button::Return));
        assert_eq!(tills.sent(), []);
    });
}

/// Ответ человека «Перегнано вручную» по части a1.
fn by_hand(core: &Core, cur: &str, sum: &str) {
    let hand = UsdtReturn::Manual { amount: d(sum), at: v("mexc"), to: v("bingx"), by: "тест".into(), credited: Some(d(sum)), cur: Some(cur.into()), no: None };
    core.inner.deals.lock().unwrap().get_mut("a1").unwrap().usdt_return = Some(hand);
}

/// Часть a1, которая ждёт маршрута, а бот только что запущен: справочника сетей у него ещё нет.
async fn waiting(name: &str, (cur, sum, min): (&str, &str, &str), shut: bool) -> (Core, Core, multicur_swap_common::Bank, multicur_way_common::Tills) {
    let (old, mexc, bingx, tills) = both(name).await;
    mexc.put(cur, sum);
    unasked(&old).await;
    let mut x = of(&old, "a1");
    x.usdt_return = Some(UsdtReturn::Pending { amount: d(sum), from: v("mexc"), to: v("bingx"), cur: Some(cur.into()), no: None, unasked: true });
    // Обмена до вывода не было: маршрут ещё ищут.
    x.cash.as_mut().unwrap().steps.clear();
    ledger::save(&old, &x).await;
    deposit_from(&old, Some(min));
    if shut {
        network(&old, "bingx", cur, false, false);
    }
    let core = process(&old, [&mexc, &bingx], &tills).await;
    *core.inner.cash_addr.write().unwrap() = old.inner.cash_addr.read().unwrap().clone();
    *core.inner.usdt_other.write().unwrap() = old.inner.usdt_other.read().unwrap().clone();
    book(&core, "mexc");
    until("ждёт справочника", &core, || !waits(&core, "a1").is_empty()).await;
    (old, core, mexc, tills)
}

/// Бот считает маршрут: USDC домой не принимают, а после обмена дойдёт меньше минимума. Расчёт спросил у биржи цену обмена — и тут же, до её ответа, человек нажал «Перегнано вручную». Расчёт кончается записью «не
/// вернулись» — ответ человека остаётся, тревоги нет. Никто не нажал — «не вернулись», и причина — из расчёта маршрута.
#[test]
fn button_wins_over_a_late_route() {
    big(async {
        for pressed in [true, false] {
            let (old, core, mexc, tills) = waiting(&format!("770-late-{pressed}"), ("USDC", "10", "9.5"), true).await;
            let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            {
                let (core, asked) = (core.clone(), asked.clone());
                mexc.st().priced = Some(std::sync::Arc::new(move || {
                    asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if pressed {
                        by_hand(&core, "USDC", "10");
                    }
                }));
            }
            *core.inner.networks.write().unwrap() = old.inner.networks.read().unwrap().clone();
            until("спросил цену", &core, || asked.load(std::sync::atomic::Ordering::SeqCst) > 0).await;
            if !pressed {
                until("отказ", &core, || matches!(state(&core, "a1", "mexc"), UsdtReturn::NotReturned { .. })).await;
                let UsdtReturn::NotReturned { why, .. } = state(&core, "a1", "mexc") else { unreachable!() };
                assert!(why.contains("10 USDC после обмена") && why.contains("обмен не начат"), "{why}");
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!((matches!(state(&core, "a1", "mexc"), UsdtReturn::Manual { .. }), alarms(&core).await.len()), (pressed, usize::from(!pressed)), "{:?}", state(&core, "a1", "mexc"));
            assert_eq!((tills.sent(), mexc.sent().len()), (vec![], 0));
        }
    });
}

/// То же, когда маршрут есть — USDT едет сама, — а остановил её сам вывод: из 5,5 дойдёт 4,5 при минимуме 5 (cash_return_job.rs little). Проверка стоит на справочнике сетей, который держит тест, — в это время
/// человек и нажимает.
#[test]
fn button_wins_over_a_late_minimum() {
    let run = || {
        // Два потока: один стоит на замке.
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(32 << 20).enable_all().build().unwrap();
        rt.block_on(async {
            for pressed in [true, false] {
                let (old, core, _, tills) = waiting(&format!("770-small-{pressed}"), ("USDT", "5.5", "5"), false).await;
                {
                    let mut nets = core.inner.networks.write().unwrap();
                    *nets = old.inner.networks.read().unwrap().clone();
                    // Опрос — раз в 20 мс: задача уже взяла часть и стоит на замке.
                    std::thread::sleep(Duration::from_millis(500));
                    if pressed {
                        by_hand(&core, "USDT", "5.5");
                    }
                }
                if !pressed {
                    until("отказ", &core, || matches!(state(&core, "a1", "mexc"), UsdtReturn::NotReturned { .. })).await;
                    let UsdtReturn::NotReturned { why, .. } = state(&core, "a1", "mexc") else { unreachable!() };
                    assert!(why.contains("из 5.5 USDT дойдёт 4.5") && why.contains("вывод не запрошен"), "{why}");
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                assert_eq!((matches!(state(&core, "a1", "mexc"), UsdtReturn::Manual { .. }), alarms(&core).await.len()), (pressed, usize::from(!pressed)), "{:?}", state(&core, "a1", "mexc"));
                assert_eq!(tills.sent(), []);
            }
        });
    };
    std::thread::Builder::new().stack_size(32 << 20).spawn(run).unwrap().join().unwrap();
}

/// Вывода ещё не просили, повторы заданы. Бот дважды спрашивает, открыт ли вывод: не отложить ли часть на повтор (shut) и перед самой отправкой (opened). На каждом из этих вопросов биржа закрывает вывод по частоте,
/// и тут же человек отвечает «Перегнано вручную»: его ответ остаётся, вывода нет ни сейчас, ни повтором.
#[test]
fn answer_during_any_check_wins_over_a_shut_withdrawal() {
    big(async {
        let mut all = 1;
        let mut k = 0;
        while k <= all {
            let (old, mexc, bingx, tills) = both(&format!("770-rs-look-{k}")).await;
            for (key, x) in [("usdt.return_retry_s", json!(1)), ("usdt.return_retries_max", json!(3))] {
                set(&old, key, Scope::Global, x).await;
            }
            mexc.put("USDT", "99.99");
            unasked(&old).await;
            let core = process(&old, [&mexc, &bingx], &tills).await;
            until("ждёт справочника", &core, || !waits(&core, "a1").is_empty()).await;
            let pressed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            {
                let (core, pressed) = (core.clone(), pressed.clone());
                let mut s = tills.st();
                s.looks = 0;
                s.hook = Some(std::sync::Arc::new(move |n| {
                    if n != k {
                        return false;
                    }
                    let hand = UsdtReturn::Manual { amount: d("99.99"), at: v("mexc"), to: v("bingx"), by: "тест".into(), credited: Some(d("99")), cur: Some("USDT".into()), no: None };
                    // Замок держит сам спросивший — тест не встанет, а упадёт.
                    let free = (0..200).find_map(|_| core.inner.deals.try_lock().ok().or_else(|| {
                        std::thread::sleep(Duration::from_millis(1));
                        None
                    }));
                    free.expect("учёт свободен").get_mut("a1").unwrap().usdt_return = Some(hand);
                    pressed.store(true, std::sync::atomic::Ordering::SeqCst);
                    true
                }));
            }
            *core.inner.cash_addr.write().unwrap() = old.inner.cash_addr.read().unwrap().clone();
            *core.inner.usdt_other.write().unwrap() = old.inner.usdt_other.read().unwrap().clone();
            *core.inner.networks.write().unwrap() = old.inner.networks.read().unwrap().clone();
            core.inner.swaps.pairs();
            if k == 0 {
                until("вернулась", &core, || back(&core, "a1", "mexc")).await;
                all = tills.st().looks;
                assert_eq!(all, 2, "вопросов {all}");
            } else {
                until("нажато", &core, || pressed.load(std::sync::atomic::Ordering::SeqCst)).await;
                tokio::time::sleep(Duration::from_millis(1600)).await;
                assert!(matches!(state(&core, "a1", "mexc"), UsdtReturn::Manual { .. }), "вопрос {k} из {all}: {:?}", state(&core, "a1", "mexc"));
                assert_eq!((tills.sent(), alarms(&core).await.len()), (vec![], 0), "вопрос {k} из {all}");
            }
            k += 1;
        }
    });
}

/// После перезапуска биржи ещё не ответили, потом строки сетей пришли раньше адресов: вывод ждёт с причиной, человека не зовут; адреса есть — уходит один раз.
#[test]
fn unasked_withdrawal_waits_for_the_addresses() {
    big(async {
        let (old, mexc, bingx, tills) = both("770-rs-late").await;
        mexc.put("USDT", "99.99");
        unasked(&old).await;
        let core = process(&old, [&mexc, &bingx], &tills).await;
        until("ждёт", &core, || !waits(&core, "a1").is_empty()).await;
        assert!(waits(&core, "a1")[0].contains("справочник сетей") && waits(&core, "a1")[0].contains("ещё не прочитан"), "{:?}", waits(&core, "a1"));
        *core.inner.networks.write().unwrap() = old.inner.networks.read().unwrap().clone();
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((tills.ids(), tills.sent().len()), (vec!["a1u".to_string()], 1));
        assert!(waits(&core, "a1").iter().all(|t| t.starts_with("Возврат стоит: ")), "{:?}", waits(&core, "a1"));
    });
}

/// Страховка, а не проверка правки (прошёл бы и до неё): пометка снята, а запроса не было, бот перезапущен — для базы вывод мог уйти, второго нет, решает человек.
#[test]
fn restart_between_the_mark_and_the_request_sends_nothing() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-between").await;
        mexc.put("USDT", "99.99");
        unasked(&core).await;
        let mut x = of(&core, "a1");
        assert!(x.usdt_return.as_mut().unwrap().mark_unasked(false));
        ledger::save(&core, &x).await;
        let core = restart(core, [&mexc, &bingx], &tills).await;
        until("человеку", &core, || matches!(state(&core, "a1", "mexc"), UsdtReturn::NotReturned { maybe_sent: Some(true), .. })).await;
        a_while().await;
        assert_eq!(tills.sent(), []);
    });
}

/// Часть повели дважды: вывод один.
#[test]
fn one_part_has_one_task() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-once").await;
        mexc.put("USDT", "300");
        unasked(&core).await;
        tills.say(&[Say::Hold]);
        for _ in 0..3 {
            cash_swap::resume(&core);
        }
        until("вывод", &core, || !tills.sent().is_empty()).await;
        a_while().await;
        assert_eq!(tills.sent().len(), 1);
        tills.open();
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!(tills.ids(), ["a1u"]);
    });
}

/// Приход в памяти, а база записи не приняла, и бот перезапущен: приход найден снова, обмен один, затраты перевода — один раз.
#[test]
fn unsaved_arrival_is_counted_once() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-came").await;
        set(&core, "risk.outcome_poll_s", Scope::Global, json!(1)).await;
        set(&core, "transfer.max_time_s", Scope::Venue("bingx".into()), json!(60)).await;
        mexc.put("USDC", "100");
        tills.st().fee = d("1");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        swapped_at_home(&core, &mut x);
        refuse(&core, "\"after\":true").await;
        close(&core, x).await;
        until("пришло", &core, || state(&core, "a1", "mexc").swap().is_some()).await;
        a_while().await;
        assert_eq!(bingx.sent().len(), 0, "без записи ордера нет");
        // Процесс упал раньше, чем база снова пишет: живой записал бы приход сам.
        core.inner.deals.lock().unwrap().clear();
        refuse(&core, "").await;
        let core = restart(core, [&mexc, &bingx], &tills).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((bingx.sent(), tills.sent().len()), (vec![d("99")], 1));
        let UsdtReturn::Done { cost, .. } = state(&core, "a1", "mexc") else { unreachable!() };
        // K(USDC) стенда — 0,5: перевод стоил 0,5, обмен отдал 49,5 и получил 98,9901. Итог: выручка 50 − вложено 1 − затраты.
        assert_eq!((cost, of(&core, "a1").result_usd), (Some(d("-48.9901")), Some(d("97.9901"))));
    });
}

/// Процесс упал сразу после записи «вывод принят»: всё, что шло за ней, в базу не легло. След вывода лежит в ней самой — бот находит приход, обмен один, вывод один.
#[test]
fn accepted_withdrawal_is_found_by_its_first_record() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-first").await;
        set(&core, "risk.outcome_poll_s", Scope::Global, json!(1)).await;
        set(&core, "transfer.max_time_s", Scope::Venue("bingx".into()), json!(60)).await;
        mexc.put("USDC", "100");
        tills.st().fee = d("1");
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        swapped_at_home(&core, &mut x);
        let stop = "CREATE TRIGGER stop_770 BEFORE INSERT ON core_state WHEN NEW.id = 'a1' AND EXISTS (SELECT 1 FROM core_state WHERE id = 'a1' AND body LIKE '%\"usdt_accepted\":[{%') BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END;";
        core.inner.deps.db.ledger().write(move |c| c.execute_batch(stop)).await.unwrap();
        close(&core, x).await;
        until("пришло", &core, || state(&core, "a1", "mexc").swap().is_some()).await;
        a_while().await;
        assert_eq!(bingx.sent().len(), 0, "без записи ордера нет");
        core.inner.deals.lock().unwrap().clear();
        refuse(&core, "").await;
        let core = restart(core, [&mexc, &bingx], &tills).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((bingx.sent(), tills.sent().len()), (vec![d("99")], 1));
    });
}

/// «Вернуть боту», а K не было: новая сделка везёт то, что лежит на счёте, — выручку без своей доли комиссии, которую биржа удержала у прежней. Перенос дважды и остаток
/// прежней — вместе ровно то, что на счёте: 99.
#[test]
fn carried_revenue_is_what_lies_on_the_account() {
    big(async {
        let (core, _, _, _) = both("770-rs-carry").await;
        let mut old = sold(&core, "a1", &[]).await;
        arb::core::deal_cash::learn(&core, &mut old, &v("mexc"));
        old.sells.push(fill("mexc", &old.direction.asset, Cash::Named("USDC".into()), Side::Sell, "1", "100", &[("USDC", "1")]));
        old.cash_parts.push(CashPart { venue: v("mexc"), quote: "USDC".into(), raw: d("100"), ledger: Decimal::ZERO, unpriced: d("100"), gone: Decimal::ZERO });
        let lies = |x: &Deal| arb::core::cash_return_parts::money(x).unwrap().into_iter().map(|m| m.amount).sum::<Decimal>();
        assert_eq!(lies(&old), d("99"));
        for (share, new_sum, old_sum) in [("0.5", "49.5", "49.5"), ("0.5", "24.75", "24.75"), ("1", "24.75", "0")] {
            let mut new = sold(&core, "a2", &[]).await;
            new.cash = old.cash.clone();
            arb::core::proceeds_ledger::carry(&mut old, &mut new, d(share));
            assert_eq!((lies(&new), lies(&old)), (d(new_sum), d(old_sum)), "{share}");
        }
        assert!(!arb::core::proceeds_ledger::has_unpriced(&old));
    });
}

/// Оценка ручной продажи: выручка в USDC, валюта сети — USDT. Едет как есть — комиссия вывода по K; домой её не берут — цена обмена и вывода USDT; не проедет ничего — причина,
/// а не ноль. Продано на самой бирже покупки — цена обмена на месте. Основная валюта — валюта сети: оценка прежняя.
#[test]
fn estimate_of_a_manual_sale_knows_the_route() {
    use arb::core::cash_return_way::estimate;
    big(async {
        let (core, _, _, _) = both("770-rs-estimate").await;
        let fee = |cur: &str| {
            let all = core.inner.networks.read().unwrap();
            all[&v("mexc")].iter().find(|i| i.asset.ticker == cur && i.network == "ETH").unwrap().withdraw_fee.unwrap()
        };
        for i in core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()) {
            i.deposit_min = Some(d("1"));
        }
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "100")]).await;
        // У USDC здесь K = 1: видна цена самого обмена.
        x.cash.as_mut().unwrap().k.iter_mut().for_each(|k| k.k = Decimal::ONE);
        for at in ["mexc", "bingx"] {
            assert!(estimate(&core, &x, &v(at), (None, d("100")), None).await.is_none(), "{at}: основная валюта — валюта сети");
        }
        x.cash.as_mut().unwrap().main.iter_mut().for_each(|(_, m)| *m = "USDC".into());
        let mexc = async || estimate(&core, &x, &v("mexc"), (None, d("100")), None).await.unwrap();
        assert_eq!(mexc().await.unwrap(), fee("USDC"), "как есть");
        network(&core, "bingx", "USDC", false, false);
        let e = mexc().await.unwrap_err();
        assert!(e.contains("стакана"), "{e}");
        book(&core, "mexc");
        // 100 USDC по 0,9999 — потеря 0,01.
        assert_eq!(mexc().await.unwrap(), fee("USDT") + d("0.01"), "обмен и вывод");
        let bingx = async || estimate(&core, &x, &v("bingx"), (None, d("100")), None).await.unwrap();
        assert!(bingx().await.unwrap_err().contains("стакана"));
        book(&core, "bingx");
        assert_eq!(bingx().await.unwrap(), d("0.01"), "обмен на месте");
    });
}

/// Оценка продажи отдельной сделки: прежняя выручка в USDT и новая в USDC на одной бирже — два вывода, у каждого своя комиссия, у USDC — через K 0,5; та же валюта — один вывод.
#[test]
fn own_return_pays_for_each_currency() {
    big(async {
        let (core, _, _, _) = both("770-rs-own").await;
        let fee = |cur: &str| {
            let all = core.inner.networks.read().unwrap();
            all[&v("mexc")].iter().find(|i| i.asset.ticker == cur && i.network == "ETH").unwrap().withdraw_fee.unwrap()
        };
        for i in core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()) {
            i.deposit_min = Some(d("1"));
        }
        for (id, before, want) in [("o1", "USDT", fee("USDT") + fee("USDC") * d("0.5")), ("o2", "USDC", fee("USDC") * d("0.5"))] {
            let mut x = sold(&core, id, &[("mexc", before, "100")]).await;
            x.cash.as_mut().unwrap().k.iter_mut().filter(|k| k.cur == "USDC").for_each(|k| k.k = d("0.5"));
            let mut q: Quote = serde_json::from_value(json!({"venue": "mexc", "asset": x.direction.asset, "side": "Sell", "qty": "50", "fillable_qty": "50", "avg_price": "1", "costs": [], "route": null, "at": chrono::Utc::now()})).unwrap();
            q.raw = Some(Box::new(RawQuote { cash: Cash::Named("USDC".into()), avg_price: d("2"), cur: "USDC".into(), costs: vec![], unit: None, why: None, home: None }));
            let net = arb::core::manual_price::own_return(&core, &x, &q, d("50"), d("50")).await.unwrap();
            assert_eq!(d("50") - net, want, "{before}");
        }
    });
}

/// Правила вывода USDT и USDC: комиссия 1, минимум вывода 1; минимум депозита — `min`.
fn deposit_from(core: &Core, min: Option<&str>) {
    for i in core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()) {
        (i.withdraw_fee, i.withdraw_fee_pct, i.withdraw_min, i.deposit_min) = (Some(d("1")), None, Some(d("1")), min.map(d));
    }
}

/// Страховки «не вернулись» в журнале.
async fn alarms(core: &Core) -> Vec<String> {
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    all.into_iter().filter(|r| r.kind == "core.usdt_not_returned").map(|r| r.message).collect()
}

/// Извещение идёт за записью состояния: ждём его самого.
async fn told(core: &Core) -> Vec<String> {
    for _ in 0..1000 {
        let all = alarms(core).await;
        if !all.is_empty() {
            return all;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let all: Vec<_> = core.deals().into_iter().map(|x| (x.id, x.usdt_return, x.timeline)).collect();
    panic!("извещения нет: {all:#?}")
}

/// «Перегнать» этой части, как её рисует экран: команда и второе подтверждение.
fn button(core: &Core, id: &str) -> ManualButton {
    let all = core.manual_records();
    all.iter().find(|r| r.deal_id == id).unwrap_or_else(|| panic!("{id}: записи нет")).button("usdt_retry").unwrap().clone()
}

async fn press(core: &Core, a: &ManualAction) -> Result<String, String> {
    manual_cash::command(core, a, "тест").await.expect("своё действие")
}

/// Дойдёт меньше минимума депозита получателя — биржа вывод приняла бы, а зачислить могла бы и не зачислить: бот не шлёт, деньги на месте, человеку одно извещение и кнопка, и после
/// перезапуска тоже. Извещение не советует перевести эту сумму вручную, а кнопка шлёт её только со вторым подтверждением, где названы обе суммы. Дойдёт ровно минимум, минимум не
/// известен или 0 — уходит, как раньше. Снимок валют у сделки ни при чём.
#[test]
fn money_below_the_deposit_minimum_is_not_sent() {
    big(async {
        for (n, listed, sum, min, goes) in [("m1", true, "5.5", Some("5"), false), ("m2", false, "5.5", Some("5"), false), ("m3", true, "6", Some("5"), true), ("m4", true, "5.5", None, true), ("m5", true, "5.5", Some("0"), true)] {
            let (core, mexc, bingx, tills) = both(&format!("770-rs-{n}")).await;
            deposit_from(&core, min);
            mexc.put("USDT", sum);
            let mut x = sold(&core, n, &[("mexc", "USDT", sum)]).await;
            if !listed {
                (x.cash, x.cash_parts) = (None, vec![]);
            }
            close(&core, x).await;
            if goes {
                until("вернулась", &core, || back(&core, n, "mexc")).await;
                assert_eq!((tills.sent().len(), alarms(&core).await.len()), (1, 0), "{n}");
                continue;
            }
            let lost = |core: &Core| matches!(state(core, n, "mexc"), UsdtReturn::NotReturned { maybe_sent: Some(false), .. });
            until("не ушла", &core, || lost(&core)).await;
            let words = "из 5.5 USDT дойдёт 4.5, а BingX зачисляет от 5";
            let heard = told(&core).await;
            assert!(heard.len() == 1 && heard[0].contains(words) && heard[0].contains("вывод не запрошен, деньги на MEXC"), "{heard:?}");
            assert!(heard[0].contains("отправьте её вместе с другими деньгами") && !heard[0].contains("Перегоните на площадку покупки вручную"), "{heard:?}");
            let core = restart(core, [&mexc, &bingx], &tills).await;
            a_while().await;
            assert_eq!((tills.sent().len(), alarms(&core).await.len(), lost(&core)), (0, 1, true), "{n}: после перезапуска");
            let log = core.inner.deps.journal.list(1000, None).await.unwrap();
            assert!(!log.iter().any(|r| r.message.contains("не состоялся")), "перевод не начинали — одно извещение, а не два");
            let b = button(&core, n);
            let second = b.second.expect("второе подтверждение");
            assert!(second.question.contains(words) && second.question.contains("сумма может пропасть"), "{}", second.question);
            let e = press(&core, &b.action).await.unwrap_err();
            assert!(e.contains(words) && e.contains("подтвердите второй раз"), "{e}");
            assert_eq!((tills.sent().len(), lost(&core)), (0, true), "{n}: без второго подтверждения");
            press(&core, &second.action).await.unwrap();
            until("кнопка шлёт", &core, || back(&core, n, "mexc")).await;
            assert_eq!(tills.sent().len(), 1);
        }
    });
}

/// Минимум сейчас не известен или уже прошлый: часть, которую бот не отправил из-за него, кнопка всё равно переспросит. У прочих «не вернулись» вопрос один, как раньше.
#[test]
fn button_asks_twice_only_for_small_money() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-twice").await;
        deposit_from(&core, Some("5"));
        mexc.put("USDT", "205.5");
        close(&core, sold(&core, "a1", &[("mexc", "USDT", "5.5")]).await).await;
        told(&core).await;
        deposit_from(&core, None);
        let second = button(&core, "a1").second.expect("переспросит");
        assert!(second.question.contains("из-за минимума депозита BingX"), "{}", second.question);
        deposit_from(&core, Some("5"));
        let mut x = sold(&core, "b1", &[("mexc", "USDT", "200")]).await;
        (x.step, x.usdt_return) = (Step::Closed, Some(arb::core::cash_return_state::Why::unsent("составлено").state(d("200"), &v("mexc"))));
        ledger::save(&core, &x).await;
        let b = button(&core, "b1");
        assert!(b.second.is_none());
        press(&core, &b.action).await.unwrap();
        until("кнопка шлёт", &core, || back(&core, "b1", "mexc")).await;
        assert_eq!(tills.sent().len(), 1);
    });
}

/// «Мог уйти» и «сумма мала» — разные согласия: метка прошлого перевода не отвечает за малую сумму. Кнопку нарисовали, пока минимум был не известен, — нажатие получает отказ с
/// суммами; кнопка, нарисованная теперь, называет оба риска и шлёт.
#[test]
fn doubt_does_not_agree_to_a_small_sum() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-consent").await;
        deposit_from(&core, None);
        mexc.put("USDT", "5.5");
        let mut x = sold(&core, "a1", &[("mexc", "USDT", "5.5")]).await;
        x.step = Step::Closed;
        parts::put(&mut x, arb::core::cash_return_state::Why::maybe("составлено").state(d("5.5"), &v("mexc")));
        ledger::save(&core, &x).await;
        let old = button(&core, "a1").second.expect("мог уйти").action;
        deposit_from(&core, Some("5"));
        let e = press(&core, &old).await.unwrap_err();
        assert!(e.contains("из 5.5 USDT дойдёт 4.5, а BingX зачисляет от 5"), "{e}");
        // Запись команды прежней сборки: признака в ней нет — согласия нет.
        let was: ManualAction = serde_json::from_value(serde_json::to_value(&old).unwrap()).unwrap();
        assert!(matches!(&was, ManualAction::UsdtRetry { small: false, .. }) && !serde_json::to_string(&old).unwrap().contains("small"));
        let ManualAction::UsdtRetry { deal_id, .. } = &old else { unreachable!() };
        let e = press(&core, &ManualAction::UsdtRetry { deal_id: deal_id.clone(), not_sent: None, small: true }).await.unwrap_err();
        assert!(e.contains("мог уйти"), "{e}");
        assert_eq!(tills.sent().len(), 0);
        let second = button(&core, "a1").second.unwrap();
        assert!(second.question.contains("уйдут второй раз") && second.question.contains("из 5.5 USDT дойдёт 4.5"), "{}", second.question);
        press(&core, &second.action).await.unwrap();
        until("кнопка шлёт", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!(tills.sent().len(), 1);
    });
}

/// Повтор бота судит так же и второго повтора не ждёт; попытка человека — уходит.
#[test]
fn retry_does_not_send_it_either() {
    use arb::core::cash_return::Who;
    big(async {
        let (core, mexc, _, tills) = both("770-rs-again").await;
        deposit_from(&core, Some("5"));
        for (key, x) in [("usdt.return_retry_s", json!(1)), ("usdt.return_retries_max", json!(3))] {
            set(&core, key, Scope::Venue("mexc".into()), x).await;
        }
        mexc.put("USDT", "5.5");
        let mut x = sold(&core, "a1", &[("mexc", "USDT", "5.5")]).await;
        (x.step, x.usdt_return) = (Step::Closed, Some(UsdtReturn::Pending { amount: d("5.5"), from: v("mexc"), to: v("bingx"), cur: Some("USDT".into()), no: None, unasked: false }));
        ledger::save(&core, &x).await;
        let (from, to) = (v("mexc"), v("bingx"));
        let ask = async |who: Who| arb::core::cash_return_attempt::attempt(&core, "a1", d("5.5"), (&from, &to), "u1", who).await;
        let e = ask(Who::Bot).await.unwrap_err();
        assert!(e.message.starts_with("меньше минимума депозита: из 5.5 USDT дойдёт 4.5"), "{}", e.message);
        assert!(!arb::core::cash_return_retry::fail(&core, "a1", d("5.5"), (&from, &to), 1, &e).await, "повтора не будет");
        assert!(matches!(state(&core, "a1", "mexc"), UsdtReturn::NotReturned { .. }));
        assert_eq!((tills.sent().len(), alarms(&core).await.len()), (0, 1));
        assert!(ask(Who::Human).await.is_ok());
        assert_eq!(tills.sent().len(), 1);
    });
}

/// Сколько дойдёт, считают по правилам отправителя: комиссия сверх суммы (HTX) — 5,5 − 1 = 4,5. Комиссия неизвестна или справочник отправителя устарел — дойти больше отправленного
/// не может: 4 при минимуме 5 не уходит, 5,5 уходит. Строка получателя устарела — минимум не известен, уходит, как раньше.
#[test]
fn arrival_is_judged_by_what_is_known() {
    big(async {
        let old = || chrono::Utc::now() - chrono::Duration::hours(2);
        type Edit = Box<dyn Fn(&mut CoinNetworkInfo) + Send + Sync>;
        let cases: [(&str, &str, Edit, Option<&str>); 6] = [
            ("h1", "5.5", Box::new(|i| i.use_net_withdrawal_budget = true), Some("из 5.5 USDT дойдёт 4.5, а BingX зачисляет от 5")),
            ("f1", "4", Box::new(|i| i.withdraw_fee = None), Some("из 4 USDT дойдёт не больше 4 (комиссия вывода неизвестна), а BingX зачисляет от 5")),
            ("f2", "5.5", Box::new(|i| i.withdraw_fee = None), None),
            ("o1", "4", Box::new(move |i| if i.venue == v("mexc") { i.updated_at = old() }), Some("дойдёт не больше 4 (комиссия вывода неизвестна)")),
            ("o2", "5.5", Box::new(move |i| if i.venue == v("mexc") { i.updated_at = old() }), None),
            ("o3", "4", Box::new(move |i| if i.venue == v("bingx") { i.updated_at = old() }), None),
        ];
        for (n, sum, edit, no) in cases {
            let (core, mexc, _, tills) = both(&format!("770-rs-known-{n}")).await;
            deposit_from(&core, Some("5"));
            core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).for_each(edit);
            mexc.put("USDT", sum);
            close(&core, sold(&core, n, &[("mexc", "USDT", sum)]).await).await;
            match no {
                Some(words) => {
                    let heard = told(&core).await;
                    assert!(heard.len() == 1 && heard[0].contains(words), "{n}: {heard:?}");
                    assert_eq!(tills.sent().len(), 0, "{n}");
                }
                None => {
                    until("ушла", &core, || tills.sent().len() == 1).await;
                    assert!(alarms(&core).await.is_empty(), "{n}");
                }
            }
        }
    });
}

/// Общий возврат кусками судят по куску, а не по всей сумме: 12 по 6, дойдёт 5 при минимуме 5,5 — ни один кусок не начат.
#[test]
fn pieces_are_judged_by_one_piece() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-piece").await;
        deposit_from(&core, Some("5.5"));
        core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).for_each(|i| i.withdraw_max = Some(d("6")));
        mexc.put("USDT", "12");
        let mut x = sold(&core, "a1", &[("mexc", "USDT", "12")]).await;
        x.step = Step::Closed;
        x.group = Some(Box::new(DealGroup::new("a1")));
        x.usdt_return = Some(UsdtReturn::later(d("12"), "USDT", &Spot::from(&v("mexc")), v("bingx")));
        ledger::save(&core, &x).await;
        cash_swap::resume(&core);
        let heard = told(&core).await;
        assert!(heard.len() == 1 && heard[0].contains("меньше минимума депозита: из 6 USDT дойдёт 5, а BingX зачисляет от 5.5") && !heard[0].contains("кусок"), "{heard:?}");
        assert_eq!(tills.sent().len(), 0);
        let second = button(&core, "a1").second.expect("второе подтверждение");
        assert!(second.question.contains("из 6 USDT дойдёт 5"), "{}", second.question);
    });
}

/// Обмен до вывода не начинают, если после него дойдёт меньше минимума депозита: 10 USDC станут 9,999 USDT, дойдёт 8,999 при минимуме 9,5. Деньги остаются в USDC, причина та же. И по плану
/// сделки, и когда маршрут ищут заново. Биржа покупки принимает саму USDC — судят её: дойдёт 9. Цены обмена нет — как раньше: маршрут первый, судит вывод.
#[test]
fn swap_is_not_started_for_money_that_would_not_arrive() {
    big(async {
        for (n, plan, usdc, price, sum, want) in [
            ("p1", true, false, true, "10", Some("10 USDC после обмена — возврат 8.9990 USDT на BingX меньше минимального депозита 9.5")),
            ("p2", false, false, true, "10", Some("10 USDC после обмена — возврат 8.9990 USDT на BingX меньше минимального депозита 9.5")),
            ("p3", true, true, true, "10", Some("из 10 USDC дойдёт 9, а BingX зачисляет от 9.5")),
            ("p4", true, false, true, "11", None),
            ("p5", true, false, false, "10", Some("из 9.999 USDT дойдёт 8.999, а BingX зачисляет от 9.5")),
        ] {
            let (core, mexc, _, tills) = both(&format!("770-rs-swapped-{n}")).await;
            deposit_from(&core, Some("9.5"));
            network(&core, "bingx", "USDC", false, usdc);
            if price {
                book(&core, "mexc");
            }
            mexc.put("USDC", sum);
            let mut x = sold(&core, n, &[("mexc", "USDC", sum)]).await;
            if plan {
                planned(&core, &mut x);
            }
            close(&core, x).await;
            let Some(words) = want else {
                until("обмен и вывод", &core, || back(&core, n, "mexc")).await;
                assert_eq!((mexc.sent().len(), tills.sent().len()), (1, 1), "{n}");
                continue;
            };
            let heard = told(&core).await;
            assert!(heard.len() == 1 && heard[0].contains("меньше минимума депозита: ") && heard[0].contains(words), "{n}: {heard:?}");
            assert!(heard[0].contains("отправьте её вместе с другими деньгами"), "{n}: {heard:?}");
            assert_eq!((mexc.sent().len(), tills.sent().len()), (usize::from(!price), 0), "{n}");
            let cur = if price { "USDC" } else { "USDT" };
            assert_eq!(state(&core, n, "mexc").cur(), Some(cur), "{n}");
        }
    });
}

/// Стакан обмена в памяти ядра есть — маршрут плана находится, — а на вопрос о цене биржа отвечает «устарел». Саму USDC биржа покупки принимает, но план остаётся планом: обмен и вывод USDT.
#[test]
fn plan_without_a_price_stays_the_plan() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-dark").await;
        deposit_from(&core, Some("9.5"));
        book(&core, "mexc");
        mexc.put("USDC", "11");
        mexc.st().stream = multicur_swap_common::Stream::Stale;
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "11")]).await;
        planned(&core, &mut x);
        close(&core, x).await;
        until("решение", &core, || of(&core, "a1").timeline.iter().any(|(_, t)| t.starts_with("Сделка a1: ") && (t.contains("начат") || t.contains("ждёт маршрута")))).await;
        assert!(of(&core, "a1").timeline.iter().any(|(_, t)| t.contains("обмен выручки 11 USDC → USDT на mexc начат")), "{:?}", of(&core, "a1").timeline);
        mexc.st().stream = multicur_swap_common::Stream::Live;
        until("обмен и вывод", &core, || back(&core, "a1", "mexc")).await;
        assert_eq!((mexc.sent().len(), tills.sent().len(), tills.sent()[0].1.as_str()), (1, 1, "USDT"));
    });
}

/// Третья валюта FDUSD у обеих бирж: адрес, сети как у USDT, K = 1, на MEXC за неё продают USDC, на BingX её саму — за USDT.
async fn third_currency(core: &Core, x: &mut Deal) {
    let token = alloy_primitives::Address::repeat_byte(0xfd);
    core.inner.cash_addr.write().unwrap().insert((Some(ETHEREUM.chain()), "FDUSD".into()), token);
    for rows in core.inner.networks.write().unwrap().values_mut() {
        let rows = std::sync::Arc::make_mut(rows);
        let mut new: Vec<CoinNetworkInfo> = rows.iter().filter(|i| i.asset.ticker == "USDT" && i.asset.chain == Some(ETHEREUM.chain())).cloned().collect();
        assert!(!new.is_empty(), "сеть USDT есть у обеих бирж");
        new.iter_mut().for_each(|i| (i.asset.ticker, i.asset.contract) = ("FDUSD".into(), Some(token)));
        rows.extend(new);
    }
    for id in ["mexc", "bingx"] {
        set(core, "venue.quote_list", Scope::Venue(id.into()), json!(["USDT", "USDC", "FDUSD"])).await;
    }
    let k = &mut x.cash.as_mut().unwrap().k;
    let more: Vec<_> = k.iter().filter(|r| r.cur == "USDC").cloned().map(|r| arb::core::deal_cash::Rate { cur: "FDUSD".into(), k: Decimal::ONE, ..r }).collect();
    k.extend(more);
    let named = Cash::Named("FDUSD".into());
    multicur_swap_common::pairs(core, "mexc", vec![multicur_swap_common::rules("0.1", "5"), SpotPairState { cash: named.clone(), ..multicur_swap_common::rules("0.1", "5") }]);
    let coin = |t: &str| Asset { ticker: t.into(), chain: None, contract: None };
    let mut m = core.inner.market.write().unwrap();
    let pairs = vec![SpotPairState { ticker: "FDUSD".into(), ..multicur_swap_common::rules("0.1", "5") }];
    m.apply(MarketEvent::SpotPairs { venue: v("bingx"), tickers: vec!["FDUSD".into()], pairs, loaded_at: chrono::Utc::now(), cut: vec![] });
    for (id, asset, cash) in [("mexc", coin("USDC"), named), ("bingx", coin("FDUSD"), Cash::Base)] {
        let level = |p: &str| vec![PriceLevel { price: d(p), qty: d("1000000") }];
        m.apply(MarketEvent::Book(OrderBook { venue: v(id), asset, bids: level("0.9999"), asks: level("1.0001"), exchange_time: None, received_at: chrono::Utc::now(), cash }));
    }
}

/// Вывод валюты плана закрылся до первого ордера, а по другому маршруту — через FDUSD — 10 USDC станут 9,999 и дойдёт 8,999 при минимуме 9,5: обмен снят, деньги в USDC, одно
/// извещение. Хватает — маршрут меняется, как раньше.
#[test]
fn swap_is_dropped_when_every_other_route_is_small() {
    big(async {
        for (n, sum, goes) in [("d1", "10", false), ("d2", "11", true)] {
            let (core, mexc, _, tills) = both(&format!("770-rs-drop-{n}")).await;
            deposit_from(&core, Some("9.5"));
            mexc.put("USDC", sum);
            let mut x = sold(&core, n, &[("mexc", "USDC", sum)]).await;
            planned(&core, &mut x);
            third_currency(&core, &mut x).await;
            for cur in ["USDC", "USDT"] {
                network(&core, "bingx", cur, false, false);
            }
            x.step = Step::Closed;
            x.usdt_return = Some(UsdtReturn::change(d(sum), ("USDC", "USDT"), &Spot::from(&v("mexc")), v("bingx")));
            ledger::save(&core, &x).await;
            cash_swap::resume(&core);
            if goes {
                until("через FDUSD", &core, || tills.sent().len() == 1).await;
                assert_eq!((tills.sent()[0].1.as_str(), mexc.sent().len()), ("FDUSD", 1));
                continue;
            }
            let heard = told(&core).await;
            assert!(heard.len() == 1 && heard[0].contains("10 USDC после обмена — возврат 8.9990 FDUSD на BingX меньше минимального депозита 9.5"), "{heard:?}");
            assert_eq!((state(&core, n, "mexc").cur(), mexc.sent().len(), tills.sent().len()), (Some("USDC"), 0, 0));
            assert_eq!(held(&core, &v("mexc"), None, "USDC").amount, d("10"));
            assert!(of(&core, n).timeline.iter().any(|(_, t)| t.contains("Обмен USDC → USDT на MEXC снят")), "{:?}", of(&core, n).timeline);
        }
    });
}

/// Прежняя выручка — 8 USDC — мала по первому маршруту (обмен на MEXC, дойдёт 6,9992 при минимуме 10), а по второму (своим ходом, обмен на BingX) цены нет: стакан устарел. Причина — «мала»:
/// продажа не встаёт. 90,8 − 1 = 89,8: единица — комиссия вывода самой продажи (100 USDT), а прежние 8 USDC не уедут и ничего не стоят.
#[test]
fn second_route_without_a_price_does_not_block_the_sale() {
    big(async {
        let (core, _, bingx, _) = both("770-rs-second").await;
        deposit_from(&core, Some("10"));
        // Второй маршрут минимум депозита проходит: у него нет только цены.
        for i in core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).filter(|i| i.asset.ticker == "USDC") {
            i.deposit_min = None;
        }
        book(&core, "mexc");
        book(&core, "bingx");
        bingx.st().stream = multicur_swap_common::Stream::Stale;
        let mut x = sold(&core, "a1", &[("mexc", "USDC", "8")]).await;
        // K биржи покупки в снимке нет, а сейчас он есть: сама по себе USDC не едет, но маршрут с обменом дома считается.
        x.cash.as_mut().unwrap().k.retain(|r| r.venue != v("bingx"));
        let q: Quote = serde_json::from_value(json!({"venue": "mexc", "asset": x.direction.asset, "side": "Sell", "qty": "50", "fillable_qty": "50", "avg_price": "2", "costs": [], "route": null, "at": chrono::Utc::now()})).unwrap();
        assert_eq!(arb::core::manual_price::own_return(&core, &x, &q, d("50"), d("90.8")).await, Ok(d("89.8")));
    });
}

/// С кошелька DEX доходит вся сумма: 4 при минимуме 5 — не уходит, при минимуме 4 — отказ не наш (денег на кошельке стенда нет).
#[test]
fn wallet_money_is_judged_by_the_whole_sum() {
    big(async {
        for (id, min, ours) in [("b1", "5", true), ("b2", "4", false)] {
            let (core, _, _, _) = both(&format!("770-rs-wallet-{id}")).await;
            deposit_from(&core, Some(min));
            let mut x = deal(id, way(Some(ETHEREUM.chain()), "bingx", "ethereum_dex"), vec![]);
            (x.step, x.at, x.invested) = (Step::Selling, v("ethereum_dex"), d("1"));
            sale(&core, &mut x, ("ethereum_dex", "USDT", "4")).await;
            close(&core, x).await;
            until("не ушла", &core, || matches!(state(&core, id, "ethereum_dex"), UsdtReturn::NotReturned { .. })).await;
            let UsdtReturn::NotReturned { why, .. } = state(&core, id, "ethereum_dex") else { unreachable!() };
            assert_eq!(why.contains("меньше минимума депозита: из 4 USDT дойдёт 4, а BingX зачисляет от 5"), ours, "{why}");
        }
    });
}

/// «Отдельно»: та же сумма не уходит, и сказано об этом один раз, а не каждой сверкой. Перевод человека судит прежняя проверка.
#[test]
fn separate_mode_does_not_send_it_and_a_person_can() {
    big(async {
        let (core, mexc, _, tills) = both("770-rs-separate").await;
        deposit_from(&core, Some("5"));
        mexc.put("USDT", "1000");
        set(&core, "usdt_return.mode", Scope::Global, json!("separate")).await;
        for (id, key, x) in [("mexc", "usdt_return.low_balance_usd", json!("10")), ("bingx", "usdt_return.low_balance_usd", json!("50")), ("bingx", "usdt_return.amount_usd", json!("5.5")),
            ("mexc", "venue.cex_cex", json!(true)), ("bingx", "venue.cex_cex", json!(true))]
        {
            set(&core, key, Scope::Venue(id.into()), x).await;
        }
        let free = std::collections::HashMap::from([((v("mexc"), None), d("1000")), ((v("bingx"), None), d("1"))]);
        for _ in 0..3 {
            arb::core::cash_return::separate(&core, &free).await;
        }
        let all = core.inner.deps.journal.list(1000, None).await.unwrap();
        let told: Vec<_> = all.into_iter().filter(|r| r.message.contains("меньше минимума депозита")).map(|r| r.message).collect();
        assert_eq!(told.len(), 1, "{told:#?}");
        assert_eq!(tills.sent().len(), 0);
        // Известный минимум перевод человека сверяет сам, до запроса, — прежними словами.
        let person = async |amount: &str| {
            let a = ManualAction::TransferUsdt { from: "mexc".into(), from_wallet: None, to: "bingx".into(), to_wallet: None, amount: amount.into() };
            arb::core::cash_transfer::command(&core, &a, "тест").await.expect("своё действие")
        };
        assert!(person("5.5").await.unwrap_err().starts_with("дойдёт 4.5 USDT — меньше минимума депозита"));
        person("6").await.unwrap();
        assert_eq!(tills.sent().len(), 1);
    });
}

/// Куски общего возврата равны, поэтому мелкого хвоста нарезка не даёт: последний кусок — не меньше половины максимума вывода.
#[test]
fn pieces_have_no_small_tail() {
    for total in ["100.00000001", "101", "199.99", "200.5", "250", "1000.1", "12345.678"] {
        let all = arb::core::coin_group::pieces(&v("mexc"), d(total), Some(d("100")));
        assert_eq!(all.iter().map(|x| x.1).sum::<Decimal>(), d(total));
        assert!(all.len() > 1 && all.iter().all(|x| x.1 >= d("50") && x.1 <= d("100")), "{total}: {all:?}");
    }
}

/// Прежняя выручка этой же биржи в другой валюте мала для возврата: биржа её не выпустит, затрат у неё нет — продажа не встаёт. Продаётся 100 USDC (K 0,5), комиссия вывода 1:
/// 90,8 − 0,5 = 90,3. Мала — по минимуму вывода 5, по минимуму депозита 10, по комиссии, по сумме после комиссии, как у HTX, и по минимуму ордера обмена. Ноль — только прежней
/// части здесь: сама эта продажа и деньги на другой бирже судятся, как раньше.
#[test]
fn small_earlier_money_does_not_block_the_sale() {
    big(async {
        let (core, _, _, _) = both("770-rs-small").await;
        let all = |f: &dyn Fn(&mut CoinNetworkInfo)| core.inner.networks.write().unwrap().values_mut().flat_map(|rows| std::sync::Arc::make_mut(rows).iter_mut()).for_each(f);
        // Правила USDT: минимум вывода, минимум депозита у получателя, комиссия сверх суммы.
        let usdt = |min: Option<&str>, deposit: &str, over: bool| {
            all(&|i| {
                (i.withdraw_fee, i.withdraw_fee_pct, i.withdraw_min, i.deposit_min, i.use_net_withdrawal_budget) = (Some(d("1")), None, Some(d("5")), Some(d("1")), false);
                if i.asset.ticker == "USDT" {
                    (i.withdraw_min, i.deposit_min, i.use_net_withdrawal_budget) = (min.map(d), Some(d(deposit)), over);
                }
            });
        };
        // Сделка с прежней выручкой, продаёт на `at` монеты на `sum` валюты `cur`.
        let value = async |id: &str, before: (&str, &str, &str), (at, cur, sum): (&str, &str, &str)| {
            let mut x = sold(&core, id, &[before]).await;
            x.at = v(at);
            let cash = x.cash.as_mut().unwrap();
            cash.k.iter_mut().filter(|k| k.cur == "USDC").for_each(|k| k.k = d("0.5"));
            let mut q: Quote = serde_json::from_value(json!({"venue": at, "asset": x.direction.asset, "side": "Sell", "qty": "50", "fillable_qty": "50", "avg_price": "1", "costs": [], "route": null, "at": chrono::Utc::now()})).unwrap();
            if cur == "USDC" {
                q.raw = Some(Box::new(RawQuote { cash: Cash::Named("USDC".into()), avg_price: d(sum) / d("50"), cur: "USDC".into(), costs: vec![], unit: None, why: None, home: None }));
            }
            arb::core::manual_price::own_return(&core, &x, &q, d("50"), d("90.8")).await
        };
        let hundred = ("mexc", "USDC", "100");
        usdt(Some("5"), "1", false);
        assert_eq!(value("s1", ("mexc", "USDT", "3"), hundred).await, Ok(d("90.3")), "меньше минимума вывода");
        assert_eq!(value("s1", ("mexc", "USDT", "3"), hundred).await, Ok(d("90.3")));
        assert_eq!(value("s2", ("mexc", "USDT", "5"), hundred).await, Ok(d("89.3")), "ровно минимум — обычный вывод");
        let own = value("s3", ("mexc", "USDT", "100"), ("mexc", "USDC", "2")).await.unwrap_err();
        assert!(own.contains("меньше минимума вывода"), "эта продажа мала: {own}");
        usdt(Some("5"), "10", false);
        assert_eq!(value("s4", ("mexc", "USDT", "8"), hundred).await, Ok(d("90.3")), "дойдёт 7 при минимуме депозита 10");
        usdt(None, "1", false);
        assert_eq!(value("s5", ("mexc", "USDT", "0.8"), hundred).await, Ok(d("90.3")), "меньше комиссии");
        usdt(Some("5"), "1", true);
        assert_eq!(value("s6", ("mexc", "USDT", "5.5"), hundred).await, Ok(d("90.3")), "уйдёт 4,5: комиссия сверх суммы");
        // Та же комиссия сверх суммы и шаг 0,1: уйдёт не 5,5 − 0,33 = 5,17, а 5,1 — по шагу; это меньше минимума депозита 5,15.
        usdt(Some("5"), "5.15", true);
        all(&|i| if i.asset.ticker == "USDT" { (i.withdraw_fee, i.withdraw_step, i.withdraw_precision) = (Some(d("0.33")), Some(d("0.1")), None) });
        assert_eq!(value("s10", ("mexc", "USDT", "5.5"), hundred).await, Ok(d("90.3")), "дойдёт 5,1");
        all(&|i| i.withdraw_step = None);
        usdt(Some("5"), "1", false);
        book(&core, "bingx");
        assert_eq!(value("s7", ("bingx", "USDC", "3"), ("bingx", "USDT", "50")).await, Ok(d("90.8")), "дома: 3 USDC меньше минимума ордера обмена, 5");
        // Другая биржа: правила те же, что у MEXC.
        core.inner.kinds.write().unwrap().push((v("kucoin"), arb::gateway::contract::VenueKind::Cex));
        for (key, x) in [("venue.quote_asset", json!("USDT")), ("venue.quote_list", json!(["USDT"])), ("venue.networks_stale_s", json!(3600))] {
            set(&core, key, Scope::Venue("kucoin".into()), x).await;
        }
        let mut rows = core.inner.networks.read().unwrap()[&v("mexc")].to_vec();
        rows.iter_mut().for_each(|i| i.venue = v("kucoin"));
        core.inner.networks.write().unwrap().insert(v("kucoin"), std::sync::Arc::new(rows));
        let far = value("s8", ("kucoin", "USDT", "3"), hundred).await.unwrap_err();
        assert!(far.contains("меньше минимума вывода"), "деньги на другой бирже: {far}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        let log = core.inner.deps.journal.list(1000, None).await.unwrap();
        let told: Vec<_> = log.into_iter().filter(|r| r.message.contains("останется на") && r.message.starts_with("s1:")).map(|r| r.message).collect();
        assert!(told.len() == 1 && told[0].contains("s1: прежняя выручка 3 USDT останется на MEXC"), "{told:?}");
        for rows in core.inner.networks.write().unwrap().values_mut() {
            std::sync::Arc::make_mut(rows).retain(|i| i.asset.ticker != "USDT");
        }
        assert!(value("s9", ("mexc", "USDT", "3"), hundred).await.unwrap_err().starts_with("стоимость отдельного возврата выручки неизвестна"), "правил нет");
    });
}

/// Продано за USDT, а домой едет USDC: пока сделка шла, USDC убрали из списков обеих бирж, справочник пересобран. Маршрут её держит: оба обмена и вывод прошли, деньги дома.
#[test]
fn removed_return_currency_is_kept_by_the_route() {
    big(async {
        let (core, mexc, bingx, tills) = both("770-rs-removed").await;
        mexc.put("USDT", "100");
        let mut x = sold(&core, "a1", &[("mexc", "USDT", "100")]).await;
        swapped_at_home(&core, &mut x);
        x.cash.as_mut().unwrap().back.as_mut().unwrap().before = Some(swap("mexc", "USDT", "USDC"));
        ledger::save(&core, &x).await;
        for id in ["bingx", "mexc"] {
            set(&core, "venue.quote_list", Scope::Venue(id.into()), json!(["USDT"])).await;
        }
        arb::core::rebuild::rebuild(&core).await;
        assert!(usdc(&core).contract.is_some(), "адрес USDC после пересборки");
        close(&core, x).await;
        until("вернулась", &core, || back(&core, "a1", "mexc")).await;
        let UsdtReturn::Done { cur, swaps, .. } = state(&core, "a1", "mexc") else { unreachable!() };
        assert_eq!((cur.as_deref(), swaps.len()), (Some("USDT"), 2));
        assert_eq!((mexc.sent().len(), bingx.sent().len(), tills.sent().len(), tills.sent()[0].1.clone()), (1, 1, 1, "USDC".to_string()));
        arb::core::rebuild::rebuild(&core).await;
        assert!(usdc(&core).contract.is_none(), "сделка кончилась — валюта отпущена");
    });
}
