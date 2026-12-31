//! Файл: tests/multicur_sell_770.rs
//! Что проверяет: решение 770, П7.2, часть 1 — сделка продаёт на бирже за валюту СВОЕЙ пары: котировка, ордер, его цена и отметка ордера — одной пары, итог —
//! в валюте сети по курсам входа; после своей продажи ждут стакан этой же пары, а не любой; коридор кнопки человека — той же пары.
//! Проверка механизма, не запись: цены и K составлены, снимок валют ставит тест (tests/multicur_sell_common). Ожидаемые числа посчитаны от руки.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,multicur_sell}_common, arb::core.

mod deod_661_common;
mod multicur_sell_common;

use std::time::Duration;

use arb::core::deal::Deal;
use arb::core::op_error::OpError;
use arb::core::remeasure::{self, Guard};
use arb::core::types::*;
use arb::core::sell::sell_or_stuck;
use arb::core::{coin_account, credit_lock, ledger, sale_marks, sell_band, sell_band_cmd, sell_turn, trade_ops};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::sell_band::SellBand;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use multicur_sell_common::*;
use rust_decimal::Decimal;
use serde_json::json;

const QTY: &str = "9000";

fn levels(rows: &[(&str, &str)]) -> shop::Bids {
    rows.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect()
}

/// USDT 0,0100; USDC 0,0202 при K 0,5 — это 0,0101 в валюте сети.
async fn desk(name: &str, coin: &str) -> Two {
    two(name, level("0.0100", "500000"), level("0.0202", "500000"), "0.5", coin).await
}

/// Сделка в плюсе в любой паре: вложено 70, потрачено 18, продаётся 9000.
fn gain(id: &str, sell: Cash) -> Deal {
    listed(deal(id, QTY, "70"), sell, "USDT", "0.5")
}

/// Ордер — в пару сделки, цена заявки — уровень её стакана; выручка и комиссия — в валюте сети.
#[test]
fn order_goes_to_own_pair() {
    big(async {
        let t = desk("own-pair", QTY).await;
        t.sell(&gain("O1", usdc())).await;
        let lines = t.s.lines("O1");
        assert_eq!(t.sent(&usdc()), [(false, d(QTY), d("0.0202"), usdc())], "{lines:#?}");
        assert!(t.sent(&BASE).is_empty());
        // 9000 × 0,0202 = 181,8 USDC × 0,5 = 90,9; комиссия 0,1 % = 0,0909 к прежним 18.
        let x = t.s.saved("O1");
        assert_eq!((x.proceeds, x.sells.len()), (d("90.9"), 1), "{lines:#?}");
        assert_eq!(x.spent, d("18.0909"), "{lines:#?}");
        // Без снимка валют — основная пара.
        let t = desk("own-pair-old", QTY).await;
        t.sell(&deal("O2", QTY, "70")).await;
        assert_eq!(t.sent(&BASE), [(false, d(QTY), d("0.0100"), BASE)]);
        assert!(t.sent(&usdc()).is_empty());
    });
}

/// Случай Д6: сеть считает в USDC, биржа продаёт за USDT по 1,0100, K USDC 0,9990. Заявка — 1,0100, а не 1,0100 / 0,9990 = 1,01101; у сделки со снимком в
/// основной паре котировка — в валюте сети.
#[test]
fn d06_limit_is_1_0100() {
    big(async {
        let t = two("d06", level("1.0100", "500000"), level("1.0100", "500000"), "0.9990", "1000").await;
        let x = listed(deal("D6", "1000", "900"), BASE, "USDC", "0.9990");
        ledger::save(&t.s.core, &x).await;
        // (1010 − 1,01) / 0,999 = 1010 USDC чистыми.
        let (net, q, book) = trade_ops::deal_quote(&t.s.core, &x).await.unwrap();
        assert_eq!((net.round_dp(8), q.avg_price.round_dp(5), q.own_price().get()), (d("1010"), d("1.01101"), d("1.01")));
        assert_eq!(book.unwrap().snap.own().unwrap().deepest(Side::Sell, d("1000")).unwrap().get(), d("1.01"));
        t.sell(&x).await;
        assert_eq!(t.sent(&BASE), [(false, d("1000"), d("1.0100"), BASE)], "{:#?}", t.s.lines("D6"));
        assert_eq!(t.s.saved("D6").proceeds.round_dp(8), (d("1010") / d("0.999")).round_dp(8));
    });
}

/// Часть сделки: нижняя цена заявки — уровень стакана своей пары, хвост — пыль.
#[test]
fn split_order_price_is_own_level() {
    big(async {
        let t = two("split", level("0.0122", "500000"), levels(&[("0.0244", "113485.35"), ("0.000252", "500000")]), "0.5", Q).await;
        t.sell(&listed(deal("S1", Q, "960"), usdc(), "USDT", "0.5")).await;
        assert_eq!(t.sent(&usdc()), [(false, d("113485.35"), d("0.0244"), usdc())], "{:#?}", t.s.lines("S1"));
        assert!(t.sent(&BASE).is_empty());
    });
}

/// Биржа отклонила заявку на всё по 0,0242 USDC, на новом стакане верх — 0,0244: он дороже отклонённой, и часть уходит. Сравнение цены части в валюте сети
/// (0,0122) с отклонённой в USDC сказало бы «дороже нечего».
#[test]
fn part_after_refusal_compares_own_prices() {
    big(async {
        let t = two("refused", level("0.0122", "500000"), level("0.0242", "200000"), "0.5", Q).await;
        t.at.second.0.replies.lock().unwrap().push_back(Reply::Refuse("price"));
        t.at.second.0.after_order.lock().unwrap().push_back(levels(&[("0.0244", "82216.39"), ("0.000252", "500000")]));
        t.sell(&listed(deal("R1", Q, "960"), usdc(), "USDT", "0.5")).await;
        let want = [(false, d(Q), d("0.0242"), usdc()), (false, d("82216.39"), d("0.0244"), usdc())];
        assert_eq!(t.sent(&usdc()), want, "{:#?}", t.s.lines("R1"));
        assert!(t.sent(&BASE).is_empty());
    });
}

/// Отказ по цене, стакан прежний, хвоста нет: рыночный ордер — в той же паре.
#[test]
fn market_order_stays_in_own_pair() {
    big(async {
        let t = desk("market", QTY).await;
        t.at.second.0.replies.lock().unwrap().push_back(Reply::Refuse("price"));
        t.sell(&gain("M1", usdc())).await;
        assert_eq!(t.sent(&usdc()), [(false, d(QTY), d("0.0202"), usdc()), (true, d(QTY), d("0.0202"), usdc())], "{:#?}", t.s.lines("M1"));
        assert!(t.sent(&BASE).is_empty());
    });
}

/// Нижняя цена повтора по самому полному стакану — в валюте пары. Продаётся 1000 по 0,011 чистыми 10,989 при вложенных 10: запас 0,989, на монету 0,000989;
/// предел 0,010011 в валюте сети — 0,020022 USDC.
#[test]
fn deep_floor_is_own_price() {
    big(async {
        let t = desk("deep", QTY).await;
        for (x, want) in [(deal("F1", "1000", "10"), "0.010011"), (listed(deal("F2", "1000", "10"), usdc(), "USDT", "0.5"), "0.020022")] {
            let mut x = x;
            x.spent = Decimal::ZERO;
            let r = remeasure::of_at(&t.s.core, &x, d("10.989"), d("11"), Guard::Open(Decimal::ZERO)).await.unwrap();
            assert_eq!(r.limit, Some(d(want)));
        }
    });
}

// ---------------------------------------------------------------- стакан после своей продажи

/// Продажа за USDT не задерживает продажу за USDC: стаканы у пар разные. Следующая за USDT ждёт кадр USDT; за USDC — кадр USDC, хотя кадр USDT уже новый.
#[test]
fn sale_waits_for_its_own_pair() {
    big(async {
        let t = desk("turns", "36000").await;
        let all: Vec<Deal> = [("T1", BASE), ("T2", usdc()), ("T3", BASE), ("T4", usdc())].into_iter().map(|(id, c)| gain(id, c)).collect();
        for x in &all {
            ledger::save(&t.s.core, x).await;
        }
        t.stop(&BASE);
        t.stop(&usdc());
        t.sell(&all[0]).await;
        assert!(t.ended(&BASE).is_some() && t.ended(&usdc()).is_none());
        assert_eq!(t.quoted(&all[1]).await, None, "USDC не ждёт");
        t.sell(&all[1]).await;
        assert_eq!(t.sent(&usdc()).len(), 1);
        let told = t.quoted(&all[2]).await.expect("кадра USDT после T1 не было");
        assert!(told.contains("DEOD к USDT на bingx не доказуемо новее прошлой продажи этой пары"), "{told}");
        // Кадр USDT новый — а USDC прежний.
        t.stop(&BASE);
        let told = t.quoted(&all[3]).await.expect("кадра USDC после T2 не было");
        assert!(told.contains("DEOD к USDC на bingx не доказуемо новее прошлой продажи этой пары"), "{told}");
        assert_eq!(t.warned().await.len(), 2);
    });
}

/// Свежий кадр своей пары приходит во время ожидания — продажа идёт по нему, без предупреждения, и время снято.
#[test]
fn fresh_frame_ends_the_wait() {
    big(async {
        let t = desk("fresh", "18000").await;
        let (a, b) = (gain("W1", usdc()), gain("W2", usdc()));
        ledger::save(&t.s.core, &a).await;
        ledger::save(&t.s.core, &b).await;
        t.stop(&usdc());
        t.sell(&a).await;
        let (frame, core) = (t.at.frame.clone(), t.s.core.clone());
        let was = *t.at.second.0.quotes.lock().unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            frame.lock().unwrap().insert("USDC".into(), chrono::Utc::now());
            let _ = core.inner.coin_ticks.send(asset());
        });
        assert_eq!(t.quoted(&b).await, None);
        assert_eq!(*t.at.second.0.quotes.lock().unwrap() - was, 2, "старый кадр и новый");
        assert_eq!(t.ended(&usdc()), None);
    });
}

/// Тихая пара: кадра нет, срок вышел — первая продажа идёт по последней котировке, следующая попытка второй раз не ждёт.
#[test]
fn quiet_pair_is_waited_once() {
    big(async {
        let t = desk("quiet", "18000").await;
        let (a, b) = (gain("Q1", usdc()), gain("Q2", usdc()));
        ledger::save(&t.s.core, &a).await;
        ledger::save(&t.s.core, &b).await;
        t.stop(&usdc());
        t.sell(&a).await;
        assert!(t.quoted(&b).await.is_some());
        assert_eq!(t.quoted(&b).await, None);
    });
}

/// Одна монета в двух сетях: на бирже остаток и стакан одни, поэтому и ждёт сделка другой сети.
#[test]
fn coin_of_another_network_waits_too() {
    big(async {
        let t = desk("nets", "18000").await;
        let on = |id: &str, chain: &str, n: u8| {
            let mut x = gain(id, usdc());
            let a = Asset { chain: Some(ChainId(chain.into())), ticker: COIN.into(), contract: Some(alloy_primitives::Address::repeat_byte(n)) };
            coin_account::remember(&v("bingx"), a.chain.as_ref().unwrap(), a.contract.unwrap(), COIN);
            x.direction.asset = a;
            x
        };
        let (a, b) = (on("N1", "bsc", 0x71), on("N2", "base", 0x72));
        ledger::save(&t.s.core, &a).await;
        ledger::save(&t.s.core, &b).await;
        t.stop(&usdc());
        t.ends(&a, Err(unknown())).await;
        assert!(t.quoted(&b).await.is_some());
    });
}

fn unknown() -> OpError {
    OpError::from(&GatewayError::new(ErrorCode::OutcomeUnknown, Some(v("bingx")), "составлено: ответа нет"))
}

/// Время пишут исполнение, неизвестный исход и обрыв посреди ордера; отказ и ноль исполнения — нет.
#[test]
fn only_a_possible_sale_leaves_the_time() {
    big(async {
        let t = desk("ends", "18000").await;
        let (a, b) = (gain("E1", usdc()), gain("E2", usdc()));
        ledger::save(&t.s.core, &b).await;
        t.stop(&usdc());
        t.ends(&a, Err(OpError::from("составлено: отказ до отправки".to_string()))).await;
        assert_eq!(t.ended(&usdc()), None, "отказ");
        let mut none = a.buy.clone().unwrap();
        none.filled_qty = Decimal::ZERO;
        t.ends(&a, Ok(none.clone())).await;
        assert_eq!(t.ended(&usdc()), None, "исполнено 0");
        // Исполнение — по ответу площадки, а не по часам записи.
        let at = chrono::Utc::now() - chrono::Duration::milliseconds(700);
        t.ends(&a, Ok(TradeResult { filled_qty: d("1"), finished_at: at, ..none })).await;
        assert_eq!(t.ended(&usdc()), Some(at));
        t.ends(&a, Err(unknown())).await;
        assert!(t.ended(&usdc()).is_some_and(|x| x > at), "исход неизвестен");
        assert!(t.quoted(&b).await.is_some());
        assert_eq!(t.ended(&usdc()), None);
        // Обрыв: задачу с ордером сняли.
        t.stop(&usdc());
        let cut = tokio::time::timeout(Duration::from_millis(20), credit_lock::selling(&t.s.core, &a, std::future::pending())).await;
        assert!(cut.is_err());
        assert!(t.quoted(&b).await.is_some(), "после обрыва ждёт");
        assert_eq!(t.ended(&BASE), None);
    });
}

/// След очереди принадлежит сделкам без снимка: сделка со снимком его не ждёт и не снимает, а свою продажу в него пишет.
#[test]
fn queue_mark_of_others_is_left_alone() {
    big(async {
        let t = desk("others", "36000").await;
        let old = [deal("L1", QTY, "70"), deal("L2", QTY, "70")];
        let new = [gain("L3", usdc()), gain("L4", usdc())];
        for x in old.iter().chain(&new) {
            ledger::save(&t.s.core, x).await;
        }
        let kept = async || sell_turn::take(&v("bingx"), &asset()).await.last().map(|l| l.deal.clone());
        t.stop(&BASE);
        t.stop(&usdc());
        t.sell(&old[0]).await;
        assert_eq!(t.quoted(&new[0]).await, None, "чужого не ждёт");
        assert_eq!(kept().await.as_deref(), Some("L1"), "и не снимает");
        let told = t.quoted(&old[1]).await.expect("сделка без снимка ждёт, как раньше");
        assert!(told.contains("котировка продажи DEOD на bingx не доказуемо новее продажи сделки L1 ("), "{told}");
        assert_eq!(kept().await, None);
        t.sell(&new[0]).await;
        assert_eq!(kept().await.as_deref(), Some("L3"), "своя продажа — в след");
    });
}

/// DEX — по прежнему следу очереди и у сделки со снимком: время пары там не пишется и не читается.
#[test]
fn dex_sale_keeps_the_queue_mark() {
    big(async {
        let t = desk("dex", QTY).await;
        let on_dex = |id: &str| {
            let mut x = gain(id, BASE);
            (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bingx"), v("bsc_dex"), v("bsc_dex"));
            x
        };
        let (a, b) = (on_dex("X1"), on_dex("X2"));
        ledger::save(&t.s.core, &b).await;
        let mut sold = a.buy.clone().unwrap();
        (sold.request.deal_id, sold.request.venue) = (a.id.clone(), v("bsc_dex"));
        let turn = sell_turn::take(&a.at, a.held_asset()).await;
        t.ends(&a, Ok(sold.clone())).await;
        turn.done(&t.s.core, &a, None, &Ok(sold));
        assert_eq!(sale_marks::ended(&t.s.core, &v("bsc_dex"), &asset(), &BASE), None);
        let told = t.quoted(&b).await.expect("новее ли котировка, по ней не видно");
        assert!(told.contains("котировка продажи DEOD на bsc_dex не доказуемо новее продажи сделки X1 ("), "{told}");
        assert!(sell_turn::take(&b.at, b.held_asset()).await.last().is_none(), "след снят");
    });
}

/// Бот без списка валют времени пар не пишет.
#[test]
fn bot_without_a_list_keeps_no_times() {
    big(async {
        let s = stand("770-no-list", level("0.0100", "500000")).await;
        sell_or_stuck(&s.core, deal("Z1", QTY, "70")).await;
        assert_eq!(s.orders().len(), 1);
        assert!(s.core.inner.cash_rates.all().is_empty());
        assert_eq!(sale_marks::ended(&s.core, &v("bingx"), &asset(), &BASE), None);
    });
}

/// K входа нет: предела цены повтора не посчитать, но и ордера не будет — продажу останавливает котировка.
#[test]
fn no_rate_no_order() {
    big(async {
        let t = desk("no-rate", QTY).await;
        let mut x = gain("K2", usdc());
        x.cash.as_mut().unwrap().k.clear();
        x.spent = Decimal::ZERO;
        let r = remeasure::of_at(&t.s.core, &x, d("90"), d("90"), Guard::Open(Decimal::ZERO)).await;
        assert_eq!(r.unwrap().limit, None);
        t.sell(&x).await;
        assert!(t.sent(&usdc()).is_empty() && t.sent(&BASE).is_empty());
        let lines = t.s.lines("K2");
        assert!(lines.iter().any(|l| l.contains("курсы сделки не записаны (USDC на BingX)")), "{lines:#?}");
    });
}

// ---------------------------------------------------------------- коридор цены у кнопок человека

fn band(min: &str) -> SellBand {
    SellBand { limit_min: Some(d(min)), note: "составлено".into(), ..SellBand::default() }
}

async fn press(t: &Two, x: &Deal) -> Result<(), String> {
    let origin = ManualAction::SellHalted { deal_id: x.id.clone() };
    sell_band::check(&t.s.core, &x.id, (&x.at, x.held_asset(), x.qty), &origin, Some(x)).await
}

/// Коридор и нужная цена — пары, за которую продаст сделка.
#[test]
fn button_checks_the_band_of_own_pair() {
    big(async {
        let t = desk("band", QTY).await;
        let (old, new) = (deal("B1", QTY, "70"), gain("B2", usdc()));
        t.at.floor.lock().unwrap().insert("USDT".into(), band("0.0105"));
        assert_eq!(press(&t, &new).await, Ok(()), "коридор USDT ордеру за USDC не помеха");
        assert!(press(&t, &old).await.unwrap_err().contains("по цене до 0.01 не пройдёт — граница продажи 0.0105"));
        *t.at.floor.lock().unwrap() = [("USDC".to_string(), band("0.0205"))].into();
        assert_eq!(press(&t, &deal("B3", QTY, "70")).await, Ok(()));
        let told = press(&t, &gain("B4", usdc())).await.unwrap_err();
        assert!(told.contains("по цене до 0.0202 не пройдёт — граница продажи 0.0205"), "{told}");
    });
}

async fn told(t: &Two, a: ManualAction) -> Result<String, String> {
    sell_band_cmd::command(&t.s.core, &a, "тест").await.unwrap()
}

fn shown(id: &str) -> Option<Decimal> {
    sell_band_cmd::tickets().into_iter().find(|x| x.key == id).map(|x| x.loss_pct)
}

/// «Продать по рынку»: сумма и цена — в валюте пары, убыток — в валюте сети. Пара сменилась между показом и «Да» — новый показ, ордера нет.
#[test]
fn market_button_counts_loss_in_net_currency() {
    big(async {
        let t = desk("cmd", QTY).await;
        t.s.set("notify.dialog_ttl_s", None, json!(600)).await;
        t.s.set("manual.market_loss_slack_pp", None, json!("1")).await;
        *t.at.floor.lock().unwrap() = [("USDC".to_string(), band("0.0205")), ("USDT".to_string(), band("0.0105"))].into();
        let x = listed(deal("C1", QTY, "100"), usdc(), "USDT", "0.5");
        ledger::save(&t.s.core, &x).await;
        press(&t, &x).await.unwrap_err();
        let key = || x.id.clone();
        // 9000 × 0,0202 = 181,8 USDC — 90,9 в валюте сети: вложено 100 и потрачено 18, убыток 27,1 %.
        let ask = told(&t, ManualAction::SellBandMarket { key: key() }).await.unwrap();
        assert!(ask.contains("около 181.8000 USDC до комиссии (средняя 0.0202), убыток сделки 27.1"), "{ask}");
        assert_eq!(shown("C1"), Some(d("27.1")));
        // Нынешняя запись сделки — уже в основной паре: 9000 × 0,0100 = 90, убыток 28 %, в пределах допуска 1 — но это другой показ.
        {
            let mut all = t.s.core.inner.deals.lock().unwrap();
            let now = all.get_mut("C1").unwrap();
            now.direction.sell_cash = BASE;
            now.cash.as_mut().unwrap().sell = "USDT".into();
        }
        let again = told(&t, ManualAction::SellBandConfirm { key: key() }).await.unwrap_err();
        assert!(again.starts_with("Валюта продажи сменилась — показ заново.") && again.contains("около 90.0000 USDT"), "{again}");
        assert_eq!(shown("C1"), Some(d("28")));
        assert!(t.sent(&BASE).is_empty() && t.sent(&usdc()).is_empty());
    });
}

/// Курсов у сделки нет: процента не посчитать — причина и ни одного показа; «Лучшая цена» — цена пары, ей курс не нужен.
#[test]
fn market_button_without_rate_says_why() {
    big(async {
        let t = desk("cmd-rate", QTY).await;
        t.s.set("notify.dialog_ttl_s", None, json!(600)).await;
        *t.at.floor.lock().unwrap() = [("USDC".to_string(), band("0.0205"))].into();
        let mut x = gain("K1", usdc());
        x.cash.as_mut().unwrap().k.clear();
        ledger::save(&t.s.core, &x).await;
        press(&t, &x).await.unwrap_err();
        let no = told(&t, ManualAction::SellBandMarket { key: "K1".into() }).await.unwrap_err();
        assert_eq!(no, "курсы сделки не записаны (USDC на BingX) — продайте вручную или заберите сделку");
        assert_eq!(trade_ops::deal_quote(&t.s.core, &x).await.err().unwrap().message, no, "те же слова, что у котировки продажи");
        assert_eq!(shown("K1"), None);
        let best = told(&t, ManualAction::SellBandBest { key: "K1".into() }).await.unwrap();
        assert!(best.contains("лучший покупатель 0.0202; граница лимитной продажи 0.0205"), "{best}");
    });
}
