//! Файл: tests/multicur_manual_770.rs
//! Что проверяет: решение 770, П7.3, часть 1 — суммы, которые человек видит и вводит у сделки в двух валютах: предпросмотр продажи — в валюте сети, с валютой цены; «Продано вручную» — вопрос называет
//! валюту, сумма идёт в учёт один раз через K сделки и едет домой своей валютой; найденная продажа — в валюте своего ордера; «Вернуть боту» помнит валюты; деньги биржи кнопкой не продать.
//! Проверка механизма, не запись: цены и K составлены (tests/multicur_sell_common). Валюта сети — USDT, K USDC — 0,5: 1 USDC = 0,5 USDT. Бот без списка валют — multicur_manual_single_770.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,multicur_sell}_common, arb::core.

mod deod_661_common;
mod multicur_sell_common;

use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::{Deal, Step};
use arb::core::manual_own::late_sale::Query;
use arb::core::manual_own::{human_sale, left, sold_text::Ask};
use arb::core::types::*;
use arb::core::{balance_sell_check, ledger, sell_band, sell_band_cmd};
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::gateway::pending::PendingRef;
use arb::gateway::sell_band::SellBand;
use chrono::Utc;
use deod_661_common::*;
use multicur_sell_common::*;
use serde_json::json;

const QTY: &str = "9000";

fn rows(x: &[(&str, &str)]) -> Vec<PriceLevel> {
    x.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect()
}

/// bingx: стаканы к USDT и к USDC; K USDC — 0,5; возврат выручки — как задаст тест.
async fn desk(name: &str, usdt: &[(&str, &str)], usdc: &[(&str, &str)], more: &[(&'static str, &str, serde_json::Value)]) -> Two {
    let t = two(&format!("manual-{name}"), rows(usdt), rows(usdc), "0.5", QTY).await;
    for (key, at, val) in more {
        t.s.set(key, Some(*at).filter(|at| !at.is_empty()), val.clone()).await;
    }
    t.s.settled().await;
    t
}

/// Куплено 9000 за 90, продаётся на bingx за USDC; остановлена и ждёт человека.
async fn halted(t: &Two, id: &str) -> Deal {
    let mut x = listed(deal(id, QTY, "90"), usdc(), "USDT", "0.5");
    x.step = Step::Halted;
    ledger::save(&t.s.core, &x).await;
    x
}

async fn press(t: &Two, action: ManualAction) -> Result<String, String> {
    let cmd = ManualCommand { action, source: CommandSource::Ui, by: Some("тест".into()), at: Utc::now() };
    t.s.core.command(cmd).await
}

fn sold(id: &str, sum: &str, cur: Option<&str>) -> ManualAction {
    ManualAction::SoldManually { deal_id: id.into(), usdt: sum.into(), at: Some(v("bingx")), cur: cur.map(Into::into) }
}

/// Предпросмотр: 4000 по 0,0240 и 5000 по 0,0140 USDC — это 0,0120 и 0,0070 USDT при цене покупки 0,01. Чистыми (48 + 35) × 0,999 = 82,917, дешевле покупки — 5000 монет за 34,965. Без курсов
/// предупреждение пропало бы. Основная валюта не та, что у сети: цены 0,0060 и 0,0035 USDT — те же 0,0120 и 0,0070 USDC.
#[test]
fn preview_sums_in_unit() {
    alone(async {
        let (usdt, usdc): (&[_], &[_]) = (&[("0.0060", "4000"), ("0.0035", "500000")], &[("0.0240", "4000"), ("0.0140", "500000")]);
        let t = desk("look", usdt, usdc, &[]).await;
        halted(&t, "P1").await;
        let text = t.s.core.manual_sale_preview("d.P1", false).await.unwrap();
        for part in ["(bingx) за USDC до возможного", "+82.92 USDT", " (из них 5000 DEOD ниже цены покупки (0.01), выручка за них 34.96 USDT).", "Последняя нужная цена 0.014 USDC"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        let t = desk("look-net", usdt, usdc, &[]).await;
        let mut x = listed(deal("P2", QTY, "90"), BASE, "USDC", "0.5");
        x.step = Step::Halted;
        ledger::save(&t.s.core, &x).await;
        let text = t.s.core.manual_sale_preview("d.P2", false).await.unwrap();
        for part in ["(bingx) за USDT до возможного", "+82.92 USDC", " (из них 5000 DEOD ниже цены покупки (0.01), выручка за них 34.96 USDC).", "Последняя нужная цена 0.0035 USDT"] {
            assert!(text.contains(part), "{part}: {text}");
        }
    });
}

/// Вопрос — о USDC, за них сделка и продаёт; вторая кнопка — о USDT. Введено 180 USDC: в учёте 90 USDT, один раз; деньги — часть USDC, 180. По второй кнопке 90 — это 90 USDT.
#[test]
fn sold_by_hand_in_other_pair() {
    alone(async {
        let t = desk("sold", &[("0.0100", "500000")], &[("0.0200", "500000")], &[]).await;
        let x = halted(&t, "S1").await;
        let all = Ask::of(&t.s.core, &x).buttons();
        let told: Vec<_> = all.iter().map(|b| (b.code.as_str(), b.title.as_str())).collect();
        assert_eq!(told, [("sold_man", "Продано вручную за USDC"), ("sold_man.USDT", "Продано вручную за USDT")]);
        for (b, cur) in all.iter().zip(["USDC", "USDT"]) {
            assert!(b.input.as_ref().unwrap().contains(&format!("Введите, сколько {cur} вы получили")), "{b:?}");
            assert!(b.confirm_with(Some("180")).contains(&format!("за 180 {cur}.")), "{b:?}");
            assert!(matches!(b.action_with(Some("180")), ManualAction::SoldManually { cur: Some(c), .. } if c == cur));
        }
        // Запись экрана и сообщение в Telegram — с обеими.
        let rec = t.s.core.manual_records().into_iter().find(|r| r.key == "d.S1").unwrap();
        assert!(rec.button("sold_man").is_some() && rec.button("sold_man.USDT").is_some());

        let text = press(&t, sold("S1", "180", Some("USDC"))).await.unwrap();
        assert!(text.contains("ваша выручка 180 USDC (по K сделки — 90 USDT) + выручка бота 0 USDT"), "{text}");
        let y = t.s.saved("S1");
        assert_eq!((y.step, y.proceeds, y.human_sales[0].cur.as_deref()), (Step::Closed, d("90.0"), Some("USDC")));
        assert_eq!(y.cash_parts.iter().map(|p| (p.quote.as_str(), p.raw, p.ledger)).collect::<Vec<_>>(), [("USDC", d("180"), d("90.0"))]);
        let money = arb::core::cash_return_parts::money(&y).unwrap();
        assert_eq!(money.iter().map(|m| (m.cur.as_str(), m.amount)).collect::<Vec<_>>(), [("USDC", d("180"))]);

        halted(&t, "S2").await;
        press(&t, sold("S2", "90", Some("USDT"))).await.unwrap();
        let y = t.s.saved("S2");
        assert_eq!((y.proceeds, y.human_sales[0].cur.as_deref(), y.cash_parts[0].quote.as_str()), (d("90"), Some("USDT"), "USDT"));
        // Чужую валюту не принимаем. И без валюты — тоже: какую из двух ввёл человек, не угадать.
        halted(&t, "S3").await;
        let e = press(&t, sold("S3", "90", Some("FDUSD"))).await.unwrap_err();
        assert!(e.contains("валюты FDUSD у сделки S3 на BingX нет"), "{e}");
        let e = press(&t, sold("S3", "180", None)).await.unwrap_err();
        assert!(e.contains("не названо, в какой валюте выручка") && e.contains("сумма не записана"), "{e}");
        let y = t.s.saved("S3");
        assert_eq!((y.step, y.proceeds, y.human_sales.len()), (Step::Halted, d("0"), 0));
    });
}

/// У сделки записаны K трёх валют, а монетой на бирже торгуют только за USDT и USDC: о FDUSD не спрашивают. Появилась такая пара — спрашивают и о ней.
#[test]
fn only_currencies_of_the_coin_are_asked() {
    alone(async {
        let t = desk("pairs", &[("0.0100", "500000")], &[("0.0200", "500000")], &[]).await;
        let mut x = halted(&t, "S4").await;
        let cash = x.cash.as_mut().unwrap();
        let fdusd = arb::core::deal_cash::Rate { cur: "FDUSD".into(), ..cash.k.iter().find(|r| r.venue == v("bingx")).unwrap().clone() };
        cash.k.push(fdusd);
        for (pairs, want) in [(vec!["USDC"], vec!["sold_man", "sold_man.USDT"]), (vec!["USDC", "FDUSD"], vec!["sold_man", "sold_man.FDUSD", "sold_man.USDT"])] {
            {
                let mut coins = t.s.core.inner.coins.write().unwrap();
                let mut all = coins.live.as_ref().clone();
                for p in all.iter_mut().flat_map(|c| c.presence.iter_mut()).filter(|p| p.venue == v("bingx")) {
                    p.more = pairs.iter().map(|c| arb::core::registry::PairSide { cash: Cash::Named((*c).into()), can_buy: true, can_sell: true, excluded: vec![] }).collect();
                }
                coins.live = std::sync::Arc::new(all);
            }
            let codes: Vec<_> = Ask::of(&t.s.core, &x).buttons().into_iter().map(|b| b.code).collect();
            assert_eq!(codes, want);
        }
    });
}

/// Ждали монету с кнопкой «за USDT», и бот перезапустился: сообщение о потере даёт её же, а не первую — «за USDC».
#[test]
fn lost_wait_gives_the_same_button() {
    alone(async {
        let t = desk("lost", &[("0.0100", "500000")], &[("0.0200", "500000")], &[]).await;
        for (id, cur, code) in [("W1", "USDT", "sold_man.USDT"), ("W2", "USDC", "sold_man")] {
            halted(&t, id).await;
            let cmd = ManualCommand { action: sold(id, "90", Some(cur)), source: CommandSource::Ui, by: Some("тест".into()), at: Utc::now() };
            let (title, data) = arb::core::manual_wait_mark::button(&t.s.core, &cmd).unwrap();
            assert_eq!((title, data), (format!("Продано вручную за {cur}"), format!("{code}:d.{id}")));
        }
    });
}

/// Сверка с рынком — в валюте ввода: 9000 монет по 0,0200 USDC — это 180 USDC или 90 USDT. Предел 20 %: 200 USDC — в пределах, 217 — нет; 108 USDT — в пределах, 109 — нет.
#[test]
fn input_is_checked_in_its_currency() {
    alone(async {
        let t = desk("check", &[("0.0100", "500000")], &[("0.0200", "500000")], &[("manual.sold_max_over_pct", "", json!("20"))]).await;
        for (i, (sum, cur, ok)) in [("217", "USDC", false), ("200", "USDC", true), ("109", "USDT", false), ("108", "USDT", true)].into_iter().enumerate() {
            let id = format!("C{i}");
            halted(&t, &id).await;
            let r = press(&t, sold(&id, sum, Some(cur))).await;
            let worth = if cur == "USDC" { "180" } else { "90" };
            match ok {
                true => assert!(r.as_ref().is_ok_and(|x| x.contains(&format!("остаток по рынку {worth}")) && x.contains(&format!("ввод {sum} {cur} — в пределах"))), "{r:?}"),
                false => assert!(r.as_ref().is_err_and(|x| x.contains(&format!("введено {sum} {cur}")) && x.contains(&format!("остаток стоит {worth}"))), "{r:?}"),
            }
        }
    });
}

/// Проверить ввод по рынку нечем: сам он едет, только если не больше вложенного в остаток, 90 в валюте сети, — по K сделки. Сеть USDT, K USDC 0,5: 180 USDC — ровно 90, едет, хотя числом больше 90; 181 —
/// 90,5, ждёт кнопки. Сеть USDC, где USDT стоит 2: 45 USDT — ровно 90, едет; 46 — это 92, ждёт, хотя числом меньше 90. Числа подписаны каждое своей валютой.
#[test]
fn unproven_input_is_compared_with_invested_by_rate() {
    alone(async {
        for (sum, cur, unit, goes) in [("180", "USDC", "USDT", true), ("181", "USDC", "USDT", false), ("45", "USDT", "USDC", true), ("46", "USDT", "USDC", false)] {
            let t = desk(&format!("hold-{sum}"), &[("0.0100", "500000")], &[("0.0200", "500000")], &[("usdt_return.mode", "", json!("per_trade"))]).await;
            let mut x = listed(deal("H1", QTY, "90"), if cur == "USDC" { usdc() } else { BASE }, unit, "0.5");
            x.step = Step::Halted;
            ledger::save(&t.s.core, &x).await;
            press(&t, sold("H1", sum, Some(cur))).await.unwrap();
            let y = t.s.saved("H1");
            let part = y.usdt_return.clone().expect("часть возврата");
            assert_eq!((part.cur(), part.amount()), (Some(cur), d(sum)), "{part:?}");
            let why = format!("ввод {sum}.00 {cur}; вложено в остаток 90.00 {unit}; вся сумма {sum}.00 {cur}");
            let held = matches!(&part, UsdtReturn::NotReturned { why: no, .. } if no.contains(&why));
            assert_eq!((held, y.human_sales[0].hold), (!goes, !goes), "{sum} {cur}: {part:?}");
            assert_eq!(matches!(&part, UsdtReturn::NotReturned { why, .. } if why.contains("вложено в остаток")), !goes, "{sum} {cur}: {part:?}");
            assert_eq!(human_sale::cur_of(&t.s.core, &y, &v("bingx")), cur);
        }
    });
}

/// Перед закрытием бот нашёл свою продажу, исход которой не знал: 4000 по 0,0200 USDC — в учёт 40 USDT, а не 80; остаток 5000 вводит человек.
#[test]
fn late_sale_unit() {
    alone(async {
        let t = desk("late", &[("0.0100", "500000")], &[("0.0200", "500000")], &[("risk.outcome_poll_s", "", json!(1)), ("risk.outcome_max_s", "", json!(2))]).await;
        let mut x = halted(&t, "L1").await;
        let mut r = x.buy.clone().unwrap();
        (r.request.venue, r.request.side, r.request.cash, r.request.qty) = (v("bingx"), Side::Sell, usdc(), d(QTY));
        (r.filled_qty, r.avg_price, r.fees, r.venue_ref) = (d("4000"), d("0.0200"), vec![], "найдена".into());
        let pending = PendingRef::order("DEOD-USDC", "s770", d(QTY), &usdc());
        (x.sale_unsure, x.unsure_ask) = (true, Some(Box::new(Query { req: r.request.clone(), pending, gas_counted: false })));
        ledger::save(&t.s.core, &x).await;
        t.s.core.inner.deals.lock().unwrap().insert("L1".into(), x);
        *t.at.found.lock().unwrap() = Some(r);
        let e = press(&t, sold("L1", "100", Some("USDC"))).await.unwrap_err();
        assert!(e.contains("Бот продал 4000 DEOD на 80.00 USDC") && e.contains("Ваш остаток 5000"), "{e}");
        let y = t.s.saved("L1");
        assert_eq!((y.proceeds, y.qty, y.cash_parts[0].raw), (d("40.0"), d("5000"), d("80.0")));
        // Её выручку вопрос называет в валюте сети, а ввод просит в USDC.
        let b = Ask::of(&t.s.core, &y).button();
        let ask = b.input.unwrap();
        assert!(ask.contains("Бот продал 4000 DEOD на 40.00 USDT") && ask.contains("сколько USDC"), "{ask}");
    });
}

/// «Вернуть боту»: сделка с остатком помнит валюты, K и за что продавать — ордер уходит за USDC, выручка — по K прежнего входа, хотя K биржи с тех пор другой.
#[test]
fn return_to_bot_restores_currency() {
    alone(async {
        let t = desk("back", &[("0.0100", "500000")], &[("0.0300", "500000")], &[]).await;
        let mut x = halted(&t, "B1").await;
        x.step = Step::TakenOver;
        ledger::save(&t.s.core, &x).await;
        let h = ManualHolding { id: "h1".into(), deal_id: "B1".into(), venue: v("bingx"), asset: x.direction.asset.clone(), qty: d(QTY), reason: "тест".into(), taken_at: Utc::now() };
        t.s.core.inner.holdings.lock().unwrap().insert("h1".into(), (h, x.clone()));
        t.k("0.9").await;
        press(&t, ManualAction::ReturnToBot { holding_id: "h1".into() }).await.unwrap();
        for _ in 0..1000 {
            if t.s.core.deals().iter().any(|y| y.id == "B1r" && matches!(y.step, Step::Closed | Step::Halted)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let y = t.s.saved("B1r");
        assert_eq!((y.step, t.sent(&usdc()).len(), t.sent(&BASE).len()), (Step::Closed, 1, 0), "{:#?}", t.s.lines("B1r"));
        assert_eq!((y.proceeds, &y.cash.as_ref().unwrap().k), (d("135.0"), &x.cash.as_ref().unwrap().k));
    });
}

/// Деньги биржи кнопкой «Продать» в «Балансах» не продают: у USDT и USDC её нет, а команда отказывает. Монету — можно.
#[test]
fn cannot_sell_list_currency() {
    alone(async {
        let t = desk("money", &[("0.0100", "500000")], &[("0.0200", "500000")], &[]).await;
        let core = &t.s.core;
        let gw = core.inner.deps.gw.get(&v("bingx")).await.unwrap();
        for ticker in ["USDT", "USDC"] {
            assert_eq!(balance_sell_check::state(core, gw.as_ref(), "Спот", ticker, d("100")).await, None, "{ticker}");
        }
        assert!(balance_sell_check::state(core, gw.as_ref(), "Спот", COIN, d("100")).await.is_some());
        let e = press(&t, ManualAction::SellBalance { venue: "bingx".into(), account: "Спот".into(), asset: "USDC".into() }).await.unwrap_err();
        assert!(e.contains("USDC — валюта торговли bingx, продавать нечего"), "{e}");
    });
}

/// «Лучшая цена» — с валютой пары: продаём за USDC, и границы в ней.
#[test]
fn best_price_names_its_currency() {
    alone(async {
        let t = desk("best", &[("0.0100", "500000")], &[("0.0200", "500000")], &[]).await;
        let x = halted(&t, "G1").await;
        t.at.floor.lock().unwrap().insert("USDC".into(), SellBand { limit_min: Some(d("0.0210")), market_min: Some(d("0.0190")), note: "составлено".into(), ..Default::default() });
        let origin = ManualAction::SellHalted { deal_id: "G1".into(), net: None };
        let _ = sell_band::check(&t.s.core, "G1", (&x.at, x.held_asset(), x.qty), &origin, Some(&x)).await;
        let text = sell_band_cmd::command(&t.s.core, &ManualAction::SellBandBest { key: "G1".into() }, "тест").await.unwrap().unwrap();
        assert!(text.contains("лучший покупатель 0.02 USDC"), "{text}");
    });
}

/// Монеты остались после закрытия — по правилам пары, в которой человек продал: шаг пары USDC — 100, и 50 монет ей не продать; пары USDT — 0,01.
#[test]
fn coins_left_are_measured_by_the_pair_of_the_input() {
    alone(async {
        let t = desk("left", &[("0.0100", "500000")], &[("0.0200", "500000")], &[]).await;
        let rules = vec![pair(None), SpotPairState { cash: usdc(), step_size: d("100"), ..pair(None) }];
        let ev = MarketEvent::SpotPairs { venue: v("bingx"), tickers: vec![COIN.into()], pairs: rules, loaded_at: Utc::now(), cut: vec![] };
        t.s.core.inner.market.write().unwrap().apply(ev);
        *t.at.main.0.coin.lock().unwrap() = d("50");
        for (cur, told) in [("USDC", false), ("USDT", true)] {
            let id = format!("K{cur}");
            halted(&t, &id).await;
            press(&t, sold(&id, "10", Some(cur))).await.unwrap();
            let line = left::line(&t.s.core, &t.s.saved(&id)).await;
            assert_eq!(line.as_ref().is_some_and(|x| x.contains("ещё 50")), told, "{cur}: {line:?}");
        }
    });
}
