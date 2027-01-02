//! Файл: tests/multicur_return_cash_770.rs
//! Что проверяет: решение 770, П6.2, часть 3 — возврат выручки по валютам: комиссия вычитается из той валюты, которой взята; две валюты одной биржи — две подписанные
//! части с извещением о каждой, и держатся обе; выручка, перешедшая от прежней сделки, едет со своей биржи; потолок повтора — деньги этой валюты; ожидание общего
//! возврата группы держит ту валюту, в которой продано.
//! Проверка механизма, не запись: суммы составлены. Обмена ещё нет (П6.4): не основную валюту бот сам не везёт — «не вернулись» с причиной.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_ledger,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod t533_common;

use arb::core::cash_return_deal::{amount_of, own_cap};
use arb::core::cash_return_hold::held;
use arb::core::cash_return_parts::{Spot, all, amount_at, money};
use arb::core::cash_return_state::UsdtReturn;
use arb::core::coin_key::CoinKey;
use arb::core::coin_ride::Ride;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::manual_own::human_sale::HumanSale;
use arb::core::proceeds_ledger::CashPart;
use arb::core::types::*;
use arb::core::{Core, ledger};
use arb::settings::scope::Scope;
use multicur_ledger_common::fill;
use multicur_money_common::{d, deal, two, way};
use multicur_net_common::{ETHEREUM, big};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

/// Продажа: биржа, валюта пары, сумма, комиссии (монета, сколько).
type Sale<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str)]);

/// Сделка стенда: куплено на `buy`, последняя продажа будет на `last`.
fn bought(id: &str, buy: &str, last: &str) -> Deal {
    let mut x = deal(id, way(Some(ETHEREUM.chain()), buy, last), vec![]);
    (x.step, x.at, x.invested) = (Step::Selling, v(last), d("1"));
    x
}

/// Продажа записана в сделку, как это делает бот: исполнение и учёт выручки.
async fn sale(core: &Core, x: &mut Deal, (at, cur, sum, fees): Sale<'_>) {
    let cash = if cur == "USDT" { Cash::Base } else { Cash::Named(cur.into()) };
    let r = fill(at, &x.direction.asset, cash.clone(), Side::Sell, "1", sum, fees);
    arb::core::proceeds_ledger::add(core, x, &v(at), &cash, d(sum)).await;
    x.sells.push(r);
}

/// «Продано вручную»: человек получил столько в основной валюте биржи.
async fn by_hand(core: &Core, x: &mut Deal, at: &str, sum: &str) {
    arb::core::proceeds_ledger::add(core, x, &v(at), &Cash::Base, d(sum)).await;
    x.human_sales.push(HumanSale {
        venue: v(at), qty: d("1"), amount: d(sum), share: d(sum), hold: true, seen: false, saved: false, by: "тест".into(), at: chrono::Utc::now(), cur: None });
}

/// Закрывается, как после последней продажи.
async fn over(core: &Core, mut x: Deal) -> Deal {
    ledger::save(core, &x).await;
    ledger::finish(core, &mut x, Step::Closed, "продано").await;
    x
}

/// Продано за `sums` (площадка, валюта пары, сумма, комиссия этой валютой) и закрыто.
async fn close(core: &Core, id: &str, buy: &str, sums: &[(&str, &str, &str, &str)], change: impl FnOnce(&mut Deal)) -> Deal {
    let mut x = bought(id, buy, sums.last().unwrap().0);
    for &(at, cur, sum, fee) in sums {
        let fees = [(cur, fee)];
        sale(core, &mut x, (at, cur, sum, if fee == "0" { &[] } else { &fees })).await;
    }
    change(&mut x);
    over(core, x).await
}

/// В группе G ещё одна сделка этой монеты — в пути.
async fn neighbour(core: &Core, buy: &str, last: &str) {
    let mut y = bought("b2", buy, last);
    (y.step, y.group) = (Step::Transfer, Some(Box::new(DealGroup::new("G"))));
    ledger::save(core, &y).await;
    let ride = Ride { deal_id: y.id.clone(), buy_on: v(buy), sell_on: v(last), buy_cash: Default::default(), sell_cash: Default::default(), group: Some("G".into()) };
    core.inner.rides.lock().unwrap().insert(CoinKey::of(&y.direction.asset), vec![ride]);
}

/// Части сделки: (биржа, номер, валюта, сумма).
fn rows(core: &Core, id: &str) -> Vec<(String, Option<u32>, String, Decimal)> {
    let x = core.deals().into_iter().find(|x| x.id == id).unwrap();
    all(&x).iter().map(|p| (p.spot().at.0, p.spot().no, p.cur().unwrap_or("-").to_string(), p.amount())).collect()
}

/// Ждёт, пока каждая часть не станет «не вернулись»: вывода на стенде нет.
async fn stopped(core: &Core, id: &str) {
    for _ in 0..400 {
        let x = core.deals().into_iter().find(|x| x.id == id).unwrap();
        if all(&x).iter().all(|p| matches!(p, UsdtReturn::NotReturned { .. })) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("{:?}", rows(core, id));
}

async fn stand(name: &str) -> Core {
    let (core, _) = two(name).await;
    set(&core, "usdt_return.mode", Scope::Global, json!("per_trade")).await;
    core
}

fn row(at: &str, no: Option<u32>, cur: &str, sum: &str) -> (String, Option<u32>, String, Decimal) {
    (at.into(), no, cur.into(), d(sum))
}

/// Продано X/USDC: возвращается выручка за вычетом комиссии в USDC, подписанная USDC; держится USDC, а не USDT.
#[test]
fn fee_is_taken_from_the_currency_of_the_sale() {
    big(async {
        let core = stand("770-cash-fee").await;
        let mut x = bought("a1", "bingx", "mexc");
        sale(&core, &mut x, ("mexc", "USDC", "100", &[("USDC", "0.1")])).await;
        // Основная валюта биржи — USDT, а выручка одна, в USDC: сумма площадки — она, хотя часть ещё не подписана.
        assert_eq!(amount_of(&core, &x, &v("mexc")), d("99.9"));
        over(&core, x).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDC", "99.9")]);
        for (cur, sum) in [("USDC", "99.9"), ("USDT", "0")] {
            assert_eq!(held(&core, &v("mexc"), None, cur).amount, d(sum), "{cur}");
        }
    });
}

/// Две валюты одной биржи — две части, обе держатся; человеку сказано о каждой с её суммой и валютой.
#[test]
fn two_currencies_are_two_parts() {
    big(async {
        let core = stand("770-cash-two").await;
        close(&core, "a1", "bingx", &[("mexc", "USDC", "40", "0.04"), ("mexc", "USDT", "60", "0.06")], |_| {}).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDT", "59.94"), row("mexc", Some(2), "USDC", "39.96")]);
        for (cur, sum) in [("USDC", "39.96"), ("USDT", "59.94")] {
            assert_eq!(held(&core, &v("mexc"), None, cur).amount, d(sum), "{cur}");
        }
        let x = core.deals().into_iter().find(|x| x.id == "a1").unwrap();
        for text in ["39.96 USDC", "59.94 USDT"] {
            assert!(x.timeline.iter().any(|(_, t)| t.contains("не вернулись") && t.contains(text)), "{text}: {:?}", x.timeline);
        }
        // Сумма площадки — в одной валюте: названной, а без имени — в основной; обе вместе не складываются.
        let at = |cur: &str| amount_at(&x, &v("mexc"), Some(cur));
        assert_eq!((at("USDC"), at("USDT"), amount_of(&core, &x, &v("mexc"))), (d("39.96"), d("59.94"), d("59.94")));
        // Потолка у повтора и «Перегнать» нет: после обмена сумма части больше выручки в её валюте.
        let two = Spot { at: v("mexc"), no: Some(2) };
        assert_eq!((own_cap(&core, &x, &two, d("500")), own_cap(&core, &x, &v("mexc"), d("500"))), (d("500"), d("500")));
    });
}

/// 100 USDC лежат на MEXC от прежней сделки («Вернуть боту»), новая продала на BingX за 50: части — 50 на BingX и 100 на MEXC. Кошелёк Ethereum обменять USDC не может (её нет в
/// промежуточных монетах) — обе ждут маршрута с деньгами на месте.
#[test]
fn carried_money_goes_from_its_own_exchange() {
    big(async {
        let core = stand("770-cash-carry").await;
        for id in ["bingx", "mexc"] {
            set(&core, "venue.networks_stale_s", Scope::Venue(id.into()), json!(60_000)).await;
        }
        let carry = |x: &mut Deal| {
            x.cash_parts.push(CashPart { venue: v("mexc"), quote: "USDC".into(), raw: d("100"), ledger: d("50"), unpriced: Decimal::ZERO, gone: Decimal::ZERO });
            x.proceeds += d("50");
        };
        close(&core, "a1", "ethereum_dex", &[("bingx", "USDC", "50", "0")], carry).await;
        let told = || core.deals().into_iter().find(|x| x.id == "a1").unwrap().timeline.iter().filter(|(_, t)| t.starts_with("Возврат ждёт вас: ") && t.contains("dex.intermediate_tokens")).count();
        for _ in 0..400 {
            if told() == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let x = core.deals().into_iter().find(|x| x.id == "a1").unwrap();
        assert!(told() == 2 && all(&x).iter().all(|p| p.unasked().is_some()), "{:?}", x.timeline);
        for (at, sum) in [("bingx", "50"), ("mexc", "100")] {
            assert_eq!(held(&core, &v(at), None, "USDC").amount, d(sum), "{at}");
        }
        // Сколько бы раз части ни просыпались, строк больше не становится: причина у каждой своя и уже названа.
        let lines = || core.deals().into_iter().find(|x| x.id == "a1").unwrap().timeline.len();
        let was = lines();
        for _ in 0..20 {
            core.inner.swaps.pairs();
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
        assert_eq!(lines(), was);
        assert_eq!(rows(&core, "a1"), [row("bingx", None, "USDC", "50"), row("mexc", None, "USDC", "100")]);
    });
}

/// Проданное на площадке покупки уже дома; деньги той же валюты, которых в учёте выручки больше, чем продаж, не теряются и не удваиваются.
#[test]
fn money_is_counted_once() {
    big(async {
        let core = stand("770-cash-once").await;
        let x = close(&core, "a1", "bingx", &[("bingx", "USDT", "30", "0"), ("mexc", "USDC", "40", "0"), ("mexc", "USDC", "20", "1")], |_| {}).await;
        let got: Vec<_> = money(&x).unwrap().into_iter().map(|m| (m.at.0, m.cur, m.amount)).collect();
        assert_eq!(got, [("mexc".to_string(), "USDC".to_string(), d("59")), ("bingx".into(), "USDT".into(), d("30"))]);
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDC", "59")]);
    });
}

/// Другая сделка группы ещё в пути: выручка ждёт общего возврата, подписана и держится в той валюте, в которой продано.
#[test]
fn waiting_group_holds_the_currency_of_the_sale() {
    big(async {
        let core = stand("770-cash-group").await;
        neighbour(&core, "bingx", "mexc").await;
        close(&core, "a1", "bingx", &[("mexc", "USDC", "100", "0")], |x| x.group = Some(Box::new(DealGroup::new("G")))).await;
        let x = core.deals().into_iter().find(|x| x.id == "a1").unwrap();
        let g = x.group.as_ref().unwrap();
        assert_eq!((g.wait.clone(), g.cur.as_deref(), rows(&core, "a1").len()), (Some((v("mexc"), d("100"))), Some("USDC"), 0));
        for (cur, sum) in [("USDC", "100"), ("USDT", "0")] {
            assert_eq!(held(&core, &v("mexc"), None, cur).amount, d(sum), "{cur}");
        }
    });
}

/// Продано до того, как у биржи задали список валют: в учёте по валютам этой продажи нет, а выручка едет вся и один раз.
#[test]
fn sales_before_the_snapshot_are_not_lost() {
    big(async {
        let core = plain("770-cash-late").await;
        let mut x = bought("a1", "bingx", "mexc");
        sale(&core, &mut x, ("mexc", "USDT", "40", &[("USDT", "0.04")])).await;
        assert!(x.cash.is_none());
        list_of_one(&core).await;
        sale(&core, &mut x, ("mexc", "USDT", "60", &[("USDT", "0.06")])).await;
        assert_eq!(x.cash_parts.iter().map(|p| p.raw).collect::<Vec<_>>(), [d("60")]);
        over(&core, x).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDT", "99.9")]);
    });
}

/// То же с вводом человека: он записан до списка валют, в учёте по валютам его нет — деньги не потеряны и не удвоены.
#[test]
fn money_of_the_person_before_the_snapshot_is_not_lost() {
    big(async {
        let core = plain("770-cash-late-person").await;
        let mut x = bought("a1", "bingx", "mexc");
        by_hand(&core, &mut x, "mexc", "60").await;
        list_of_one(&core).await;
        sale(&core, &mut x, ("mexc", "USDT", "40", &[])).await;
        assert_eq!(x.cash_parts.iter().map(|p| p.raw).collect::<Vec<_>>(), [d("40")]);
        over(&core, x).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDT", "100")]);
    });
}

/// Остаток продал человек, а бот до того продал за USDC: его ввод — основная валюта, своя часть; ни одна сумма не удвоена.
#[test]
fn money_of_the_person_is_its_own_currency() {
    big(async {
        let core = stand("770-cash-person").await;
        let mut x = bought("a1", "bingx", "mexc");
        sale(&core, &mut x, ("mexc", "USDC", "40", &[])).await;
        by_hand(&core, &mut x, "mexc", "60").await;
        over(&core, x).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDT", "60"), row("mexc", Some(2), "USDC", "40")]);
    });
}

/// Комиссию биржа взяла другой валютой списка — она вычтена из той выручки; монетой, которой в выручке нет (BNB), — ни из какой.
#[test]
fn fee_in_another_coin_leaves_its_own_money() {
    big(async {
        let core = stand("770-cash-other-fee").await;
        let mut x = bought("a1", "bingx", "mexc");
        sale(&core, &mut x, ("mexc", "USDC", "40", &[("USDT", "1")])).await;
        sale(&core, &mut x, ("mexc", "USDT", "60", &[("BNB", "0.01")])).await;
        over(&core, x).await;
        stopped(&core, "a1").await;
        assert_eq!(rows(&core, "a1"), [row("mexc", None, "USDT", "59"), row("mexc", Some(2), "USDC", "40")]);
    });
}

/// Бот Ethereum без списков валют: биржи к USDT.
async fn plain(name: &str) -> Core {
    let (core, _) = multicur_money_common::core(&ETHEREUM, name, true).await;
    set(&core, "usdt_return.mode", Scope::Global, json!("per_trade")).await;
    core
}

/// Список обеих бирж — одна основная валюта.
async fn list_of_one(core: &Core) {
    for id in ["bingx", "mexc"] {
        set(core, "venue.quote_list", Scope::Venue(id.into()), json!(["USDT"])).await;
    }
    assert!(arb::core::cash_rate::unit(core, "USDT", false).is_some(), "список виден ядру");
}

/// Одна и та же сделка без списка валют и со списком из одной основной: одинаковы суммы, порядок, комиссии, куда едет, резерв и итог. Разница одна — часть подписана.
#[test]
fn list_of_one_currency_changes_nothing() {
    big(async {
        for (i, case) in ["обычная", "комиссия другой монетой", "с перегоном", "докупка: ждёт", "докупка: последняя", "с вводом человека", "ввод человека после перегона"].into_iter().enumerate() {
            let mut seen = vec![];
            for listed in [false, true] {
                let core = plain(&format!("770-cash-same-{i}-{listed}")).await;
                if listed {
                    list_of_one(&core).await;
                }
                let relayed = case.contains("перегон");
                let buy = if relayed { "ethereum_dex" } else { "bingx" };
                let mut x = bought("a1", buy, "mexc");
                if relayed {
                    x.relays = 1;
                    sale(&core, &mut x, ("bingx", "USDT", "30", &[("USDT", "0.03")])).await;
                }
                match case {
                    "комиссия другой монетой" => sale(&core, &mut x, ("mexc", "USDT", "100", &[("BNB", "0.01"), ("USDT", "0.02")])).await,
                    _ => sale(&core, &mut x, ("mexc", "USDT", "100", &[("USDT", "0.1")])).await,
                }
                if case.contains("человека") {
                    by_hand(&core, &mut x, "mexc", "7").await;
                }
                if case.contains("докупка") {
                    x.group = Some(Box::new(DealGroup::new("G")));
                }
                if case.contains("ждёт") {
                    neighbour(&core, buy, "mexc").await;
                }
                assert_eq!(x.cash.is_some(), listed, "{case}");
                over(&core, x).await;
                stopped(&core, "a1").await;
                let x = core.deals().into_iter().find(|x| x.id == "a1").unwrap();
                let parts: Vec<_> = rows(&core, "a1").into_iter().map(|(at, no, _, sum)| (at, no, sum)).collect();
                // Без списка строка ожидания группы валюту не называет — так было и до решения 770 (proceeds_ledger.rs unit_of).
                let told: Vec<_> = x.timeline.iter().map(|(_, t)| t.replace("(валюта сети не задана)", "USDT")).filter(|t| t.contains('→') || t.contains("озврат")).collect();
                let hold: Vec<_> = ["bingx", "mexc"].map(|at| held(&core, &v(at), None, "USDT").amount).into();
                let wait = x.group.as_ref().and_then(|g| g.wait.clone());
                assert!(!told.is_empty() && (wait.is_some() || !parts.is_empty()), "{case}: {parts:?}");
                assert_eq!(wait.is_some(), case.contains("ждёт"), "{case}");
                seen.push((parts, told, hold, wait, x.result_usd));
            }
            assert_eq!(seen[0], seen[1], "{case}");
        }
    });
}
