//! Файл: tests/multicur_relay_770.rs
//! Что проверяет: решение 770, П7.2, часть 5 — перегон застрявшей монеты в двух валютах: цель считается в той паре, за которую монету там продадут, по K сделки; сравнение, соседи, глубина и
//! возврат — той же пары; выбранная пара и K записываются вместе с «переводом», держат подписку и переживают перезапуск; ордер на цели идёт в неё.
//! Проверка механизма, не запись: цены и K составлены (tests/multicur_relay_common), ожидаемые числа посчитаны от руки: уезжает 9000, комиссия вывода 33 — приходит 8967; комиссия пары 0,1 %.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_relay}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_relay_common;

use arb::core::deal::{Deal, Step};
use arb::core::credit_split::Split;
use arb::core::deal_cash::Goes;
use arb::core::deal_group::DealGroup;
use arb::core::relay_target::{self, Back, Priced};
use arb::core::stuck_reason::StuckReason;
use arb::core::types::*;
use arb::gateway::sell_probe::SellProbe;
use arb::core::{deal_cash, feed_hold, ledger, manual_relay, return_depth, stuck};
use deod_661_common::{asset, d, deal, v};
use exec_range_common::alone;
use multicur_relay_common::*;
use serde_json::json;

/// Здесь 0,0080 USDT; там 0,0100 USDT и 0,0202 USDC — при K 0,5 это 0,0101.
async fn usual(name: &str) -> Trip {
    usual_of(name, Kind::default()).await
}

async fn usual_of(name: &str, kind: Kind) -> Trip {
    trip_of(name, (bids(&[("0.0080", "500000")]), bids(&[("0.0140", "500000")])), (bids(&[("0.0100", "500000")]), bids(&[("0.0202", "500000")])), "0.5", kind).await
}

/// Куплено 9000 за 70, затраты 18; план — продать на bingx за USDT: poloniex для неё — третья биржа.
fn third(id: &str) -> Deal {
    listed(deal(id, QTY, "70"), ("bingx", BASE), "USDT", "0.5")
}

/// Та же сделка, но по плану её продают на poloniex за USDC, а монеты лежат на bingx.
fn planned(id: &str) -> Deal {
    listed(deal(id, QTY, "70"), ("poloniex", usdc()), "USDT", "0.5")
}

/// Poloniex в снимке сделки ещё нет: её K узнаётся при оценке.
fn unmet(mut x: Deal) -> Deal {
    let cash = x.cash.as_mut().unwrap();
    cash.k.retain(|r| r.venue.0 != "poloniex");
    cash.main.retain(|(at, _)| at.0 != "poloniex");
    x
}

/// Оценка poloniex; `locked` — стоит ли замок обменов.
async fn price(t: &Trip, x: &Deal, locked: bool) -> Priced {
    relay_target::price_as(t.core(), x, &v("poloniex"), &asset(), None, (None, back(t, x), Some(d("71.928"))), locked).await
}

/// Спрашивают ли у этой сделки путь домой, когда цель — poloniex.
fn back(t: &Trip, x: &Deal) -> Back {
    Back::of(t.core(), x, [(&v("poloniex"), &asset())].into_iter(), Some(&BASE.into()))
}

fn moved(x: &Deal) -> Option<(String, String)> {
    x.cash.as_ref()?.moved.as_ref().map(|(at, cur)| (at.0.clone(), cur.clone()))
}

/// Застрявшая сделка — до конца.
async fn relay(t: &Trip, x: &Deal) -> Vec<String> {
    let mut x = x.clone();
    x.step = Step::Stuck;
    ledger::save(t.core(), &x).await;
    stuck::handle_as_is(t.core(), x.clone(), StuckReason::Unprofitable).await;
    t.r.s.lines(&x.id)
}

/// Сколько выводов самой монеты. Возврат выручки — тоже вывод: он идёт своей задачей и мог начаться до проверки.
fn coins_sent(t: &Trip) -> usize {
    t.r.way.what.lock().unwrap().iter().filter(|x| **x == asset().ticker).count()
}

fn has(t: &[String], what: &str) -> bool {
    t.iter().any(|x| x.contains(what))
}

/// На третьей бирже берётся пара, где больше чистыми: 8967 × 0,0202 × 0,5 = 90,5667 − 0,0905667. Пока стоит замок — только основная: 89,67 − 0,08967. Деньги возврата — в USDC и за вычетом
/// комиссии, взятой ими же: 181,1334 − 0,1811334. С оценкой едет снимок сделки: биржа, её K и пара.
#[test]
fn best_pair_of_the_third_exchange() {
    alone(async {
        let (t, x) = (usual("best").await, third("B1"));
        let (r, at, went) = price(&t, &x, false).await;
        let p = r.unwrap();
        assert_eq!((p.net, p.cash, at), (d("90.4761333"), d("180.9522666"), None));
        assert_eq!((went.leg.cash.clone(), went.leg.cur(&x, &v("poloniex"))), (usdc(), Some("USDC".into())));
        let then = went.leg.then.unwrap();
        assert_eq!(moved(&then), Some(("poloniex".into(), "USDC".into())));
        assert_eq!(deal_cash::value(&then, &v("poloniex"), &usdc(), d("10")), Ok(d("5")));
        assert!(moved(&x).is_none(), "сама сделка не меняется");

        let (r, _, went) = price(&t, &x, true).await;
        let p = r.unwrap();
        assert_eq!((p.net, p.cash, went.leg.cash), (d("89.58033"), d("89.58033"), BASE));
        assert_eq!(moved(&went.leg.then.unwrap()), None);
    });
}

/// У третьей биржи K для USDC нет: пары нет, и журнал говорит почему; берётся основная. Пара по плану — USDC, и K её нет: цель не оценена, а не посчитана один к одному.
#[test]
fn pair_without_a_rate_is_not_a_pair() {
    alone(async {
        let t = trip("no-k", (bids(&[("0.0080", "500000")]), vec![]), (bids(&[("0.0100", "500000")]), bids(&[("0.0202", "500000")])), "").await;
        let (r, _, went) = price(&t, &third("K1"), false).await;
        assert_eq!((r.unwrap().net, went.leg.cash), (d("89.58033"), BASE));
        let told = t.r.journal().await;
        assert!(told.iter().any(|(k, l)| k == "core.relay" && l.contains("K1: перегон на poloniex за USDC не оценён: курсы сделки не записаны")), "{told:#?}");
        let mut x = planned("K2");
        let cash = x.cash.as_mut().unwrap();
        cash.k.retain(|r| r.venue.0 != "poloniex");
        let (r, ..) = price(&t, &x, true).await;
        assert!(r.as_ref().is_err_and(|e| e.contains("курсы сделки не записаны")), "{r:?}");
        let lines = relay(&t, &x).await;
        assert!(t.sold(&usdc()).is_empty() && t.sold(&BASE).is_empty() && coins_sent(&t) == 0, "{lines:#?}");
    });
}

/// Сеть считает в USDC, обе биржи продают за USDT по одному K 0,999: 8967 × 0,0080 за вычетом комиссии меньше, чем 9000 × 0,0080 здесь, — перегона нет, хотя 1:1 цель не стала бы больше тоже;
/// числа обеих сторон — в USDC.
#[test]
fn both_sides_are_counted_in_money_of_the_network() {
    alone(async {
        let t = trip("usdc-net", (bids(&[("0.0080", "500000")]), vec![]), (bids(&[("0.0080", "500000")]), vec![]), "0.999").await;
        let x = listed(deal("U1", QTY, "60"), ("bingx", BASE), "USDC", "0.999");
        let (r, ..) = price(&t, &x, true).await;
        // 8967 × 0,008 = 71,736 − 0,071736 = 71,664264 USDT.
        assert_eq!(r.unwrap().net.round_dp(10), (d("71.664264") / d("0.999")).round_dp(10));
        let lines = relay(&t, &x).await;
        assert!(coins_sent(&t) == 0 && t.sold_here(&BASE) == [(d(QTY), d("0.0080"))], "{lines:#?}");
        // 72 − 0,072 = 71,928.
        let told = t.r.journal().await;
        assert!(told.iter().any(|(_, l)| l.contains("продажа здесь +72.00 USDT")), "{told:#?}");
    });
}

/// Глубины пары USDC на цели — 5000, у пары USDT хватает на всё: продаём там за USDC — и S = 5000, а не 9000. 5000 × 0,0202 × 0,5 = 50,5 − 0,0505; здесь 5000 × 0,0080 = 40 − 0,04.
#[test]
fn depth_of_the_target_is_of_its_pair() {
    alone(async {
        let t = trip("depth", (bids(&[("0.0080", "500000")]), vec![]), (bids(&[("0.0100", "500000")]), bids(&[("0.0202", "5000")])), "0.5").await;
        let (r, at, _) = price(&t, &planned("S1"), true).await;
        assert_eq!((r.unwrap().net, at), (d("50.4495"), Some((d("5000"), d("39.96")))));
    });
}

/// На цели раньше нас продадут 3000 монет. В той же паре — верх стакана их: 8967 × 0,0200 × 0,5 = 89,67 − 0,08967. В другой — верх наш: (3000 × 0,0202 + 5967 × 0,0200) × 0,5 = 89,97 − 0,08997.
#[test]
fn only_neighbours_of_the_same_pair_are_ahead() {
    alone(async {
        for (pair, want) in [(usdc(), "89.58033"), (BASE, "89.88003")] {
            let t = trip(&format!("near-{}", pair.is_base()), (bids(&[("0.0080", "500000")]), vec![]), (bids(&[("0.0100", "500000")]), bids(&[("0.0202", "3000"), ("0.0200", "500000")])), "0.5").await;
            let mut n = listed(deal("N1", "3000", "20"), ("poloniex", pair.clone()), "USDT", "0.5");
            (n.step, n.transit_to) = (Step::Transfer, Some(v("poloniex")));
            ledger::save(t.core(), &n).await;
            let x = planned("N2");
            assert_eq!(return_depth::near(t.core(), &x, &v("poloniex"), &asset()).is_some(), !pair.is_base());
            let (r, ..) = price(&t, &x, true).await;
            assert_eq!(r.unwrap().net.round_dp(10), d(want), "{pair:?}");
        }
    });
}

/// Приход на цель — вопрос узлу о цене перевода с кошелька: один на цель, а не на каждую её пару.
#[test]
fn wallet_is_asked_once_for_both_pairs() {
    alone(async {
        let t = usual("once").await;
        let mut x = third("W1");
        x.at = v("bsc_dex");
        t.asked();
        let (r, _, went) = price(&t, &x, false).await;
        assert!(r.is_ok() && went.leg.cash == usdc(), "{r:?}");
        assert_eq!(t.asked(), 1);
    });
}

/// Перегон до конца: ордер на цели — в паре плана, по цене её стакана; выручка — по K, с которым цель посчитали, хотя K человека сменился, пока шла котировка.
#[test]
fn order_and_rate_are_those_of_the_estimate() {
    alone(async {
        let t = usual("end").await;
        let mut x = unmet(planned("E1"));
        let (came, go) = t.hold();
        let core = t.core().clone();
        x.step = Step::Stuck;
        ledger::save(&core, &x).await;
        let y = x.clone();
        let job = tokio::spawn(async move { stuck::handle_as_is(&core, y, StuckReason::Unprofitable).await });
        came.await.unwrap();
        t.k("poloniex", "0.4").await;
        t.calm().await;
        go.send(()).unwrap();
        job.await.unwrap();
        let (x, lines) = (t.r.s.saved("E1"), t.r.s.lines("E1"));
        assert_eq!((t.sold(&usdc()), t.sold(&BASE), x.step), (vec![(d("8967"), d("0.0202"))], vec![], Step::Closed), "{lines:#?}");
        assert_eq!((x.proceeds, moved(&x)), (d("90.5667"), None), "{lines:#?}");
        assert!(has(&lines, "ожидается +90.48 USDT"), "{lines:#?}");
    });
}

/// Вывод отклонён уже после записи «перевод»: монеты здесь, и продаются они в паре этой биржи, а не цели.
#[test]
fn refused_withdrawal_sells_here_in_own_pair() {
    alone(async {
        let t = usual("refused").await;
        *t.r.way.refuse.lock().unwrap() = true;
        // Вложено 60: убыток здесь — в пределах порога.
        let mut x = listed(deal("R1", QTY, "60"), ("bingx", BASE), "USDT", "0.5");
        // Прежний перегон был на poloniex в USDC.
        x.cash.as_mut().unwrap().moved = Some((v("poloniex"), "USDC".into()));
        let lines = relay(&t, &x).await;
        assert!(has(&lines, "Перегон на Poloniex"), "{lines:#?}");
        assert_eq!((t.sold_here(&BASE), t.sold_here(&usdc()), t.sold(&BASE).len() + t.sold(&usdc()).len()), (vec![(d(QTY), d("0.0080"))], vec![], 0), "{lines:#?}");
    });
}

/// Второй перегон на ту же третью биржу — уже в USDT: прежняя запись «USDC» ордер за собой не тянет. То же после другой третьей биржи.
#[test]
fn every_relay_writes_its_own_pair() {
    alone(async {
        for was in ["poloniex", "mexc"] {
            let t = usual(&format!("again-{was}")).await;
            let mut x = third("A1");
            x.cash.as_mut().unwrap().moved = Some((v(was), "USDC".into()));
            let lines = relay(&t, &x).await;
            assert_eq!((t.sold(&BASE), t.sold(&usdc())), (vec![(d("8967"), d("0.0100"))], vec![]), "{was}: {lines:#?}");
            assert_eq!(moved(&t.r.s.saved("A1")), None, "{was}");
        }
    });
}

/// Монета, перегнанная на третью биржу в USDC, там за USDC и продаётся — и после перезапуска; без записи — за USDT. Записи прежней сборки читаются, у сделки без перегона нового поля нет.
#[test]
fn moved_pair_survives_a_restart() {
    alone(async {
        let t = usual("restart").await;
        let mut x = third("M1");
        assert!(!serde_json::to_string(&x).unwrap().contains("moved"));
        x.at = v("poloniex");
        assert_eq!(deal_cash::sold_at(&x), BASE);
        (x.cash, x.step) = (relay_cash(&t, &third("M1")).await, Step::Selling);
        ledger::save(t.core(), &x).await;
        let again = arb::core::Core::start(t.core().inner.deps.clone()).await;
        let x = again.deals().into_iter().find(|x| x.id == "M1").unwrap();
        assert_eq!((deal_cash::sold_at(&x), deal_cash::pair_at(&x, &v("bingx")), deal_cash::pair_at(&x, &v("mexc"))), (usdc(), BASE, BASE));
        *t.r.s.polo.0.coin.lock().unwrap() = d(QTY);
        arb::core::sell::sell_or_stuck(t.core(), x).await;
        assert_eq!((t.sold(&usdc()), t.sold(&BASE)), (vec![(d(QTY), d("0.0202"))], vec![]), "{:#?}", t.r.s.lines("M1"));
    });
}

/// Снимок валют, с которым поедет сделка, если цель возьмут в USDC.
async fn relay_cash(t: &Trip, x: &Deal) -> Option<Box<deal_cash::DealCash>> {
    price(t, x, false).await.2.leg.then.unwrap().cash
}

/// Монета едет на третью биржу, чтобы продаться за USDC: биржа и её пара держатся с самого перевода. Едет в основной паре — как раньше: биржа до прихода монет не держится.
#[test]
fn pair_of_the_target_is_held_on_the_way() {
    alone(async {
        let t = usual("held").await;
        let mut x = third("H1");
        (x.step, x.transit_to) = (Step::Transfer, Some(v("poloniex")));
        ledger::save(t.core(), &x).await;
        assert!(feed_hold::holders(t.core(), &v("poloniex")).is_empty());
        x.cash = relay_cash(&t, &x).await;
        ledger::save(t.core(), &x).await;
        assert_eq!(feed_hold::holders(t.core(), &v("poloniex")), [("H1".into(), asset(), usdc())]);
        assert_eq!(feed_hold::currencies(t.core(), &v("poloniex")), ["USDC"]);
        assert_eq!(feed_hold::holders(t.core(), &v("bingx")), [("H1".into(), asset(), BASE)]);
        // Не уехала — пара отпущена.
        (x.step, x.transit_to) = (Step::Stuck, None);
        ledger::save(t.core(), &x).await;
        assert!(feed_hold::holders(t.core(), &v("poloniex")).is_empty());
    });
}

/// Сеть считает в USDC, возврат включён, вывод валют — по 1. План — продать на poloniex за USDC: выручка оттуда едет домой прямо. Основная валюта poloniex — USDT.
async fn straight(name: &str, id: &str) -> (Trip, Deal) {
    let t = usual_of(name, Kind { net_usdc: true, ..Kind::default() }).await;
    t.r.s.set("usdt_return.mode", None, json!("per_trade")).await;
    t.r.s.set("notify.dialog_ttl_s", None, json!(600)).await;
    t.calm().await;
    t.cash_nets();
    (t, goes(listed(deal(id, QTY, "140"), ("poloniex", usdc()), "USDC", "0.5")))
}

/// То же, но план — продать на bingx за USDT, где монеты и лежат, а у poloniex, третьей биржи, основная валюта — USDC: выручка оттуда едет домой прямо, а здешнюю надо менять.
async fn to_usdc(name: &str, id: &str) -> (Trip, Deal) {
    let t = usual_of(name, Kind { net_usdc: true, there_usdc: true, fourth: false }).await;
    t.r.s.set("usdt_return.mode", None, json!("per_trade")).await;
    t.calm().await;
    t.cash_nets();
    (t, goes(listed(deal(id, QTY, "140"), ("bingx", BASE), "USDC", "0.5")))
}

/// Возврат — в каждой сделке, прямо.
fn goes(mut x: Deal) -> Deal {
    x.cash.as_mut().unwrap().goes = Some(Goes::Straight);
    x
}

/// Биржа bingx покупает монету за USDT по этой цене.
fn here_at(t: &Trip, rows: &[(&str, &str)]) {
    *t.r.s.bingx.0.bids.lock().unwrap() = bids(rows);
}

/// Отдельная сделка группы платит за возврат каждой выручки: прежние 100 USDC лежат на bingx — 1 USDC; новая, на цели, — ещё 1: 180,9522666 − 2 = 178,9522666.
#[test]
fn separate_deal_pays_for_every_currency() {
    alone(async {
        let (t, mut x) = straight("own", "O1").await;
        let mut g = DealGroup::new("O1");
        g.left = true;
        x.group = Some(Box::new(g));
        let cash = x.cash.as_mut().unwrap();
        cash.main.push((v("bingx"), "USDT".into()));
        cash.k.push(deal_cash::Rate { venue: v("bingx"), ..cash.k[0].clone() });
        let mut r = x.buy.clone().unwrap();
        (r.request.side, r.request.venue, r.request.cash, r.filled_qty, r.avg_price) = (Side::Sell, v("bingx"), usdc(), d("1000"), d("0.1"));
        x.sells.push(r);
        let lines = relay(&t, &x).await;
        assert!(has(&lines, "Перегон на Poloniex (ожидается +178.95 USDT"), "{lines:#?}\n{:#?}", t.r.journal().await);
    });
}

/// Кнопка «Продать и перегнать» и запрос цены: ордер на цели — в той паре, в которой её посчитали.
#[test]
fn button_and_price_request_sell_in_the_pair_they_show() {
    alone(async {
        let t = usual("button").await;
        let x = unmet(planned("P1"));
        ledger::save(t.core(), &x).await;
        let (came, go) = t.hold();
        let core = t.core().clone();
        let job = tokio::spawn(async move { manual_relay::run(&core, x).await });
        came.await.unwrap();
        t.k("poloniex", "0.4").await;
        t.calm().await;
        go.send(()).unwrap();
        job.await.unwrap();
        let lines = t.r.s.lines("P1");
        // K сменился, пока считали: выручка — по тому, с которым цель выбрали, 8967 × 0,0202 × 0,5.
        assert_eq!(t.r.s.saved("P1").proceeds, d("90.5667"), "{lines:#?}");
        assert!(has(&lines, "poloniex: 90.48 USDT после затрат перевода"), "{lines:#?}");
        assert_eq!((t.sold(&usdc()), t.sold(&BASE)), (vec![(d("8967"), d("0.0202"))], vec![]), "{lines:#?}");

        // 180,9522666 − 1 за вывод.
        let (t, mut x) = straight("asked", "P2").await;
        x.step = Step::Halted;
        ledger::save(t.core(), &x).await;
        let asked = t.core().sale_price_query("d.P2").await.unwrap();
        assert_eq!(asked.best_venue.as_deref(), Some("Poloniex"), "{}", asked.text);
        assert!(asked.text.contains("179.95"), "{}", asked.text);
        let pressed = ManualCommand { action: asked.away.unwrap_or_else(|| panic!("{}", asked.text)), source: CommandSource::Ui, by: None, at: chrono::Utc::now() };
        t.core().command(pressed).await.unwrap();
        for _ in 0..500 {
            if t.r.s.saved("P2").step == Step::Closed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!((t.sold(&usdc()), t.sold(&BASE)), (vec![(d("8967"), d("0.0202"))], vec![]), "{:#?}", t.r.s.lines("P2"));
    });
}

/// Бот со списком, но всё в валюте сети: числа цели те же, что у бота без списка.
#[test]
fn straight_money_is_counted_as_without_a_list() {
    alone(async {
        let t = usual("same").await;
        let old = deal("Q1", QTY, "70");
        let (a, _, one) = relay_target::price_as(t.core(), &old, &v("poloniex"), &asset(), None, (None, Back::default(), None), true).await;
        let (b, _, two) = price(&t, &third("Q1"), true).await;
        assert_eq!(a, b);
        // У сделки без снимка он появится: у цели задан список.
        assert!(one.leg.then.is_some() && two.leg.then.is_some());
    });
}

/// Сеть считает в USDC, обе биржи продают за USDT, и выручку у обеих меняют: 0,5 за USDC, комиссия 0,1 %, вывод 1 USDC. Здесь 143,856: куплено 143,712, домой придёт 142,712. Там 143,328528 —
/// больше 142,712, но после своего пути меньше: перегона нет. Пока стоит замок обменов, такая цель не годится вовсе. Путь считают на ту сумму, которую продают: половина — 70,856.
#[test]
fn way_home_is_taken_from_both_sides() {
    alone(async {
        let (t, x) = straight("both", "W2").await;
        let x = goes(listed(x, ("bingx", BASE), "USDC", "0.5"));
        *t.r.s.polo.0.bids.lock().unwrap() = bids(&[("0.0080", "500000")]);
        t.there.second.0.bids.lock().unwrap().clear();
        t.swap("bingx", "0.5");
        t.swap("poloniex", "0.5");
        let back = back(&t, &x);
        let here = back.here(t.core(), &x, Some(d("143.856")), Some(&BASE.into())).await.unwrap();
        assert!((here - d("142.712")).abs() < d("0.001"), "{here}");
        let half = back.here(t.core(), &x, Some(d("71.928")), Some(&BASE.into())).await.unwrap();
        assert!((half - d("70.856")).abs() < d("0.001"), "{half}");
        // Снимка у сделки нет или в нём нет биржи, где лежит монета: путь отсюда — тот же.
        let mut bare = x.clone();
        bare.cash = None;
        for y in [&bare, &goes(listed(x.clone(), ("poloniex", BASE), "USDC", "0.5"))] {
            assert_eq!(back.here(t.core(), y, Some(d("143.856")), Some(&BASE.into())).await, Some(here));
        }
        // А что за деньги даст цель, у которой списка нет, сделка без снимка не знает: не «путь 0», а не цель.
        let (_, _, went) = relay_target::price_as(t.core(), &bare, &v("bsc_dex"), &asset(), None, (None, back, Some(here)), true).await;
        assert!(went.way.as_ref().is_err_and(|e| e.contains("не известна")), "{:?}", went.way);
        let there = async |locked| {
            let (to, a) = (v("poloniex"), asset());
            let (r, _, went) = relay_target::price_as(t.core(), &x, &to, &a, None, (None, back, Some(here)), locked).await;
            (r.unwrap().net, went.way)
        };
        let (net, way) = there(false).await;
        assert_eq!(net, d("143.328528"));
        let way = way.unwrap();
        assert!(way > d("1.14") && way < d("1.15") && net > here && net - way < here, "{net} {way} {here}");
        assert!(there(true).await.1.unwrap_err().contains("обмены ещё не включены"));
    });
}

/// Перевод с кошелька стоит 2 USDT, сделка считает в USDT: 9000 × 0,0100 = 90 − 0,09 − 2. Основную валюту площадки DEX посреди сделки сменили на USDC — счёт тот же: затраты меряют валютой сделки, а не
/// нынешней настройкой, по которой эти USDT пришлось бы покупать.
#[test]
fn cost_of_the_way_is_in_the_currency_of_the_deal() {
    alone(async {
        for cur in ["USDT", "USDC"] {
            let t = usual(&format!("toll-{cur}")).await;
            t.r.s.set("venue.quote_asset", Some("bsc_dex"), json!(cur)).await;
            t.calm().await;
            *t.dex.toll.lock().unwrap() = Some((deod_661_common::COIN, "USDT", d("2")));
            let mut x = listed(deal("T1", QTY, "70"), ("poloniex", BASE), "USDT", "0.5");
            x.at = v("bsc_dex");
            let (r, ..) = price(&t, &x, true).await;
            assert_eq!(r.map(|p| p.net), Ok(d("87.91")), "{cur}");
        }
    });
}

/// Деньги уже дома — на площадке покупки и в валюте покупки: пути у них нет, хотя валюта и не сети.
#[test]
fn money_at_home_has_no_way() {
    alone(async {
        let (t, mut x) = straight("at-home", "W3").await;
        t.swap("bingx", "0.5");
        (x.direction.buy_on, x.direction.sell_on) = (v("bingx"), v("bsc_dex"));
        x.cash.as_mut().unwrap().buy = "USDT".into();
        let back = back(&t, &x);
        assert_ne!(back, Back::default(), "путь с цели спрашивают");
        assert_eq!(back.here(t.core(), &x, Some(d("143.856")), Some(&BASE.into())).await, Some(d("143.856")));
    });
}

/// Обмена здесь нет, и путь домой отсюда не посчитать: цель — за вычетом своего вывода — против полной выручки здесь. Здесь 9000 × 0,010038 × 2 = 180,684 − 0,180684 = 180,503316; там 180,9522666, но
/// после вывода 179,9522666: остаёмся. Здесь 178,0218 — перегон.
#[test]
fn unknown_way_from_here_does_not_help_the_target() {
    alone(async {
        for (price, goes) in [("0.010038", false), ("0.0099", true)] {
            let (t, mut x) = to_usdc(&format!("unknown-{goes}"), "W4").await;
            x.invested = d("170");
            here_at(&t, &[(price, "500000")]);
            // Причина — обмен: сама валюта и её курс известны.
            let named = deal_cash::name(&x, &v("bingx"), &BASE);
            let back = back(&t, &x);
            assert!(named.as_deref() == Some("USDT") && back != Back::default());
            assert_eq!(back.here(t.core(), &x, Some(d("100")), Some(&BASE.into())).await, Some(d("100")));
            let lines = relay(&t, &x).await;
            assert_eq!((t.sold(&BASE).len(), t.sold_here(&BASE).len()), if goes { (1, 0) } else { (0, 1) }, "{price}: {lines:#?}");
        }
    });
}

/// Порог убытка меряют по выручке до пути домой, как и у продажи здесь: вложено 170 и 18, на цели 180,9522666 — убыток 4,15 %, а после вывода — 4,73 %. Порог 4,5 — цель годится.
#[test]
fn threshold_is_measured_before_the_way_home() {
    alone(async {
        let (t, mut x) = to_usdc("limit", "W6").await;
        t.r.s.set("stuck.relay_max_loss_pct", None, json!("4.5")).await;
        t.calm().await;
        t.cash_nets();
        x.invested = d("170");
        let lines = relay(&t, &x).await;
        assert_eq!(t.sold(&BASE), [(d("8967"), d("0.0202"))], "{lines:#?}");
    });
}

/// Основная валюта третьей биржи — не та, что нужна дома, а обмены под замком: не цель, и человеку сказано почему. Возврат выключен — выручка там и останется: цель годится, число — по K.
#[test]
fn target_without_a_way_home_is_not_a_target() {
    alone(async {
        for off in [false, true] {
            let (t, x) = straight(&format!("no-way-{off}"), "W7").await;
            let mut x = goes(listed(x, ("bingx", BASE), "USDC", "0.5"));
            if off {
                x.cash.as_mut().unwrap().goes = Some(Goes::Off);
            }
            let lines = relay(&t, &x).await;
            assert_eq!(t.sold(&BASE), if off { vec![(d("8967"), d("0.0100"))] } else { vec![] }, "{lines:#?}");
            assert_eq!(has(&lines, "Перегон на poloniex: возврат выручки USDT с poloniex на bsc_dex (USDC) невозможен"), !off, "{lines:#?}");
        }
    });
}

/// Остаток сравнили со всеми: цель 8967 × 0,0199 = 178,4433 − 0,1784433 − вывод 1 = 177,2649 хуже, чем здесь 179,82 − 0,18 (обмен; вывод у остатка общий с уже проданной тысячей, он её и без того ждёт). Под
/// ходом здесь должно быть не меньше 177,2649 + 0,18 = 177,4447: путь домой в той выручке не вычтен. Пока оценивали, цена здесь упала. До 0,0099 — 178,0218: продано; со своим выводом у остатка порог был
/// бы 178,4447. До 0,00986 — 177,3025: условие не подтвердилось, и продают
/// здесь уже по порогу убытка.
#[test]
fn rest_is_compared_with_its_own_way_home() {
    alone(async {
        for (now, holds) in [("0.0099", true), ("0.00986", false)] {
            let (t, mut x) = to_usdc(&format!("rest-{holds}"), "W8").await;
            t.swap("bingx", "0.5");
            here_at(&t, &[("0.0100", "500000")]);
            *t.r.s.polo.0.bids.lock().unwrap() = bids(&[("0.0199", "500000")]);
            let shop = t.r.s.bingx.clone();
            t.r.way.on("quote poloniex", Box::new(move || *shop.0.bids.lock().unwrap() = bids(&[(now, "500000")])));
            x.sells.push(thousand(&x, "bingx"));
            (x.invested, x.proceeds) = (d("220"), d("20"));
            let b = x.buy.as_mut().unwrap();
            (b.filled_qty, b.avg_price) = (d("10000"), d("0.022"));
            let lines = relay(&t, &x).await;
            assert_eq!((t.sold(&BASE).len(), t.sold_here(&BASE)), (0, vec![(d(QTY), d(now))]), "{now}: {lines:#?}");
            assert_ne!(holds, has(&lines, "условие не подтвердилось"), "{now}: {lines:#?}");
        }
    });
}

/// Тысяча монет, уже проданная на этой бирже за её основную валюту.
fn thousand(x: &Deal, at: &str) -> TradeResult {
    let mut r = x.buy.clone().unwrap();
    (r.request.side, r.request.venue, r.filled_qty, r.avg_price) = (Side::Sell, v(at), d("1000"), d("0.01"));
    r
}

/// На цели уже лежит прежняя выручка в той же валюте: вывод у неё и у новой общий, 1, и новая его не платит. 8967 × 0,01997 = 179,07099 − 0,17907099 = 178,89191901 против 178,64 здесь (179,82 − 0,18 − 1).
/// Со своим выводом цель дала бы 177,89 — остались бы.
#[test]
fn target_shares_the_way_home_with_the_earlier_money() {
    alone(async {
        let (t, mut x) = to_usdc("shared", "W7").await;
        t.swap("bingx", "0.5");
        here_at(&t, &[("0.0100", "500000")]);
        *t.r.s.polo.0.bids.lock().unwrap() = bids(&[("0.01997", "500000")]);
        let (_, _, went) = price(&t, &x, true).await;
        assert_eq!(went.way, Ok(d("1")));
        x.sells.push(thousand(&x, "poloniex"));
        let (r, _, went) = price(&t, &x, true).await;
        let there = r.unwrap().net - went.way.unwrap();
        let here = back(&t, &x).here(t.core(), &x, Some(d("179.82")), Some(&BASE.into())).await.unwrap();
        assert_eq!((there, here.round_dp(2)), (d("178.89191901"), d("178.64")));
    });
}

/// Вывод отсюда закрыт биржей на 2 с. Там 179,9522666 после вывода, здесь 9000 × 0,0100 × 2 − 0,18 = 179,82, а с обменом и выводом — 178,64: цель лучше на 1,31, обычный ход цены за это время — около 0,25: ждём и
/// едем. Без пути домой отсюда выигрыш был бы 0,13 — не ждали бы.
#[test]
fn closed_withdrawal_is_judged_after_the_way_home() {
    alone(async {
        let (t, mut x) = to_usdc("gate", "W9").await;
        t.swap("bingx", "0.5");
        x.invested = d("170");
        here_at(&t, &[("0.0100", "500000")]);
        t.shut(std::time::Duration::from_secs(2));
        let lines = relay(&t, &x).await;
        assert_eq!((t.sold(&BASE), t.sold_here(&BASE)), (vec![(d("8967"), d("0.0202"))], vec![]), "{lines:#?}");
    });
}

/// Кнопка: там 180,9522666 и вывод 1 — 179,95. Здесь больше, пока не вычесть обмен и вывод, 1,18 — откуда бы ни взялось число здесь:
/// - котировка на всё: 9000 × 0,01006 × 2 = 181,08 − 0,18108 = 180,90, останется 179,72;
/// - видна часть, 8990: 180,70, останется 179,52;
/// - хвост в 10 монет почти ничего не стоит, он — по оценке: те же 180,70 и до 0,16 за хвост;
/// - цена 0,0101: 181,80 − 0,18 = 181,62, останется 180,44 — больше, чем там: продаём здесь;
/// - проба продажи показала на 0,2 % меньше модели: 9000 × 0,01008 × 2 = 181,44 − 0,18144 − 0,36288 = 180,90, останется 179,72.
#[test]
fn button_compares_after_the_way_home() {
    alone(async {
        let whole: &[(&str, &str)] = &[("0.010060", "500000")];
        for (name, rows, probe, seen, goes) in [
            ("whole", whole, false, "здесь (bingx): 180.90 USDT", true),
            ("better", &[("0.010100", "500000")], false, "здесь (bingx): 181.62 USDT", false),
            ("part", &[("0.010060", "8990")], false, "здесь доступная часть 8990", true),
            ("lot", &[("0.010060", "8990"), ("0.000001", "500000")], false, "здесь по частям: 8990", true),
            ("probe", &[("0.010080", "500000")], true, "здесь по пробе: реально 99.8", true),
        ] {
            let (t, mut x) = to_usdc(&format!("press-{name}"), "W10").await;
            t.swap("bingx", "0.5");
            x.return_usdt = true;
            if probe {
                let p = SellProbe { min_out: true, real_out: Some(d("99.8")), model: d("100"), unit: "USDC".into(), block: 1, ts: 1 };
                let alert = json!({"id": "1", "deal_id": "W10", "venue": "bingx", "asset": asset(), "qty": QTY, "loss_pct": null, "at": chrono::Utc::now(), "error": p.text(&[])});
                x.alert_was = Some(serde_json::from_value(alert).unwrap());
            }
            here_at(&t, rows);
            ledger::save(t.core(), &x).await;
            manual_relay::run(t.core(), x).await;
            let lines = t.r.s.lines("W10");
            assert!(has(&lines, seen) && has(&lines, "выбор — перегон на poloniex") == goes, "{name}: {lines:#?}");
            assert_eq!(t.sold(&BASE), if goes { vec![(d("8967"), d("0.0202"))] } else { vec![] }, "{name}: {lines:#?}");
        }
    });
}

/// Вся выручка едет в валюте сети прямо: путь домой не спрашивают ни у кого — и решение то же, что до решения 770. Биржа, которую под замком не возьмут (основная валюта — USDC), ничего не меняет;
/// снимка у сделки нет, он есть или в нём нет биржи, где лежит монета, — тоже. Вывод с бирж — 1 USDT, продажа на DEX — уже дома.
/// - poloniex 89,58033 против 89,0109 здесь — едем;
/// - DEX 8967 × 0,0100 = 89,67 против 9000 × 0,0100 − 0,09 = 89,91 здесь — остаёмся, хотя с выводом здесь вышло бы 88,91.
#[test]
fn straight_money_is_decided_as_before() {
    alone(async {
        for (fourth, snapshot) in [false, true].into_iter().flat_map(|f| ["нет", "полный", "без места"].map(|s| (f, s))) {
            for (here, there, dex, goes_there) in [("0.0099", "0.0100", "0.0001", true), ("0.0100", "0.0001", "0.0100", false)] {
                let name = format!("as-was-{fourth}-{snapshot}-{goes_there}");
                let t = usual_of(&name, Kind { fourth, ..Kind::default() }).await;
                t.r.s.set("usdt_return.mode", None, json!("per_trade")).await;
                t.calm().await;
                t.cash_nets();
                here_at(&t, &[(here, "500000")]);
                *t.r.s.polo.0.bids.lock().unwrap() = bids(&[(there, "500000")]);
                *t.r.s.dex.0.bids.lock().unwrap() = bids(&[(dex, "500000")]);
                let x = deal("Z1", QTY, "80");
                let x = match snapshot {
                    "нет" => x,
                    "полный" => goes(listed(x, ("bingx", BASE), "USDT", "0.5")),
                    _ => goes(listed(x, ("poloniex", BASE), "USDT", "0.5")),
                };
                let all = ["poloniex", "bsc_dex", "mexc"].map(v);
                assert_eq!(Back::of(t.core(), &x, all.iter().take(if fourth { 3 } else { 2 }).map(|to| (to, &x.direction.asset)), Some(&BASE.into())), Back::default(), "{name}");
                let lines = relay(&t, &x).await;
                let want = if goes_there { (vec![(d("8967"), d(there))], vec![]) } else { (vec![], vec![(d(QTY), d(here))]) };
                assert_eq!((t.sold(&BASE), t.sold_here(&BASE)), want, "{name}: {lines:#?}");
            }
        }
    });
}

/// Остаток, за который нигде ничего не дают, списывают в пыль — но не тогда, когда одну из целей просто не взяли: вывод USDC с poloniex закрыт, и путь домой оттуда не посчитать.
#[test]
fn rest_is_not_dust_while_a_target_has_no_way_home() {
    alone(async {
        for shut in [false, true] {
            let (t, x) = to_usdc(&format!("dust-{shut}"), "Z2").await;
            here_at(&t, &[("0", "500000")]);
            *t.r.s.dex.0.bids.lock().unwrap() = bids(&[("0", "500000")]);
            if shut {
                let mut nets = t.core().inner.networks.write().unwrap();
                let rows = std::sync::Arc::make_mut(nets.get_mut(&v("poloniex")).unwrap());
                rows.iter_mut().filter(|i| i.asset.ticker == "USDC").for_each(|i| i.withdraw_enabled = false);
            } else {
                *t.r.s.polo.0.bids.lock().unwrap() = bids(&[("0", "500000")]);
            }
            let lines = relay(&t, &x).await;
            assert_eq!(has(&lines, "остаток — пыль"), !shut, "{lines:#?}");
            assert_eq!(has(&lines, "Перегон на poloniex: затраты возврата USDC с Poloniex сейчас не посчитать"), shut, "{lines:#?}");
        }
    });
}

/// Сумма ордера на цели — в валюте её пары и по правилам её пары: у пары к USDC минимум 200, а выручка — 181 USDC. Там не продать: выручка 0. Минимум пары к USDT, 1, ни при чём.
#[test]
fn order_minimum_of_the_target_is_of_its_pair() {
    alone(async {
        let t = usual("least").await;
        t.rules("200");
        let (r, ..) = price(&t, &planned("Z3"), true).await;
        assert_eq!(r.map(|p| (p.net, p.proceeds)), Ok((d("0"), d("0"))));
        t.rules("181");
        assert_eq!(price(&t, &planned("Z3"), true).await.0.unwrap().net, d("90.4761333"));
    });
}

/// Запас на движение цены — по ряду той пары, в которой продадут: у пары к USDC он свой.
#[test]
fn reserve_is_of_the_pair_of_the_target() {
    alone(async {
        let sigma = async |name: &str, x: Deal| {
            let t = usual(name).await;
            let lines = relay(&t, &x).await;
            let line = lines.iter().find(|l| l.contains("σ=")).unwrap_or_else(|| panic!("{lines:#?}")).clone();
            line.split("σ=").nth(1).unwrap().split("/с").next().unwrap().parse::<f64>().unwrap()
        };
        let (main, second) = (sigma("sigma-main", third("Z4")).await, sigma("sigma-second", planned("Z5")).await);
        // Ход цены пары к USDC вдвое больше: 0,6 % против 0,3 %.
        assert!((second / main - 2.0).abs() < 0.01, "{main} {second}");
    });
}

/// Пока цель считали, туда же поехала другая наша сделка: продаст в другой паре — не помеха, в той же — считаем ещё раз.
#[test]
fn only_a_rival_of_the_same_pair_restarts_the_choice() {
    alone(async {
        for (pair, again) in [(BASE, false), (usdc(), true)] {
            let t = usual(&format!("rival-{again}")).await;
            let (x, core) = (planned("Z6"), t.core().clone());
            let (came, go) = t.hold();
            let job = { let (core, mut x) = (core.clone(), x.clone()); tokio::spawn(async move {
                x.step = Step::Stuck;
                ledger::save(&core, &x).await;
                stuck::handle_as_is(&core, x, StuckReason::Unprofitable).await;
            }) };
            came.await.unwrap();
            let mut n = listed(deal("Z7", "3000", "20"), ("poloniex", pair), "USDT", "0.5");
            (n.step, n.transit_to) = (Step::Transfer, Some(v("poloniex")));
            ledger::save(&core, &n).await;
            go.send(()).unwrap();
            job.await.unwrap();
            let lines = t.r.s.lines("Z6");
            assert_eq!(has(&lines, "считаем ещё раз (решение 682)"), again, "{lines:#?}");
            assert!(has(&lines, "Перегон на Poloniex"), "{lines:#?}");
        }
    });
}

/// Монету, перегнанную на третью биржу в USDC, новая сделка той же пары там считает раньше себя; сделка в паре к USDT — нет.
#[test]
fn moved_deal_is_ahead_of_new_deals_of_its_pair() {
    alone(async {
        let t = usual("moved-ahead").await;
        t.r.s.set("exec.top_up", None, json!(true)).await;
        t.calm().await;
        let mut x = third("Z8");
        (x.direction.buy_on, x.step, x.at, x.relays) = (v("bingx"), Step::Selling, v("poloniex"), 1);
        x.cash = relay_cash(&t, &third("Z8")).await;
        ledger::save(t.core(), &x).await;
        arb::core::coin_ride::board(t.core(), &x.direction, &x.id, Some(x.id.clone()));
        let new = |sell_cash| Direction { asset: asset(), buy_on: v("bingx"), sell_on: v("poloniex"), buy_cash: BASE, sell_cash };
        assert_eq!(arb::core::ride_quote::sell_ahead(t.core(), &new(usdc())), Ok(d(QTY)));
        assert_eq!(arb::core::ride_quote::sell_ahead(t.core(), &new(BASE)), Ok(d("0")));
    });
}

/// Площадка цели, её K и пара — в первой же записи «перевод»: бот, упавший в пути, продаст там же и по тому же.
#[test]
fn first_record_of_the_transfer_knows_the_target() {
    alone(async {
        let t = usual("record").await;
        let x = third("Z9");
        let (core, mut y) = (t.core().clone(), x.clone());
        y.cash.as_mut().unwrap().moved = Some((v("poloniex"), "USDC".into()));
        let job = tokio::spawn(async move {
            y.step = Step::Stuck;
            ledger::save(&core, &y).await;
            stuck::handle_as_is(&core, y, StuckReason::Unprofitable).await;
        });
        let row = loop {
            let all = arb::core::persist::load::<serde_json::Value>(&t.core().inner.deps.db, "deal").await.unwrap();
            if let Some(row) = all.into_iter().find(|r| r["step"] == "Transfer") {
                break row;
            }
            assert!(!job.is_finished(), "{:#?}", t.r.s.lines("Z9"));
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        };
        assert!(row["cash"]["main"].to_string().contains("poloniex") && row["cash"]["k"].to_string().contains("poloniex"), "{row}");
        assert!(row["cash"].get("moved").is_none(), "едет в основной паре: {row}");
        job.await.unwrap();
    });
    // Вывод другим контрактом монеты пишет сделку раньше, отдельной записью: и в ней снимок уже должен быть.
    for file in ["relay.rs", "manual_relay.rs"] {
        let s = std::fs::read_to_string(format!("{}/src/core/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let (went, save) = (s.find("deal_cash::went(").unwrap(), s.find("persist::save_deal(").unwrap());
        assert!(went < save, "{file}");
    }
}

/// Запрос цены после продажи части: прежние 50 USDT — это 100 USDC в сумме, и возвращаются они своим выводом с обменом. Там 180,9522666 − 1, прежняя выручка + 100, её обмен и вывод: куплено 99,9, придёт 98,9 —
/// ещё 1,1: 278,8522666.
#[test]
fn earlier_money_of_another_currency_is_counted_by_its_rate() {
    alone(async {
        let (t, mut x) = straight("sold-before", "Y2").await;
        t.swap("bingx", "0.5");
        let cash = x.cash.as_mut().unwrap();
        cash.main.push((v("bingx"), "USDT".into()));
        cash.k.push(deal_cash::Rate { venue: v("bingx"), ..cash.k[0].clone() });
        let mut r = x.buy.clone().unwrap();
        (r.request.side, r.request.venue, r.filled_qty, r.avg_price) = (Side::Sell, v("bingx"), d("1000"), d("0.05"));
        x.sells.push(r);
        x.step = Step::Halted;
        ledger::save(t.core(), &x).await;
        let asked = t.core().sale_price_query("d.Y2").await.unwrap();
        assert!(asked.text.contains("278.85 "), "{}", asked.text);
    });
}

/// Соседей помнят отдельно по каждой паре: сосед в паре к USDT посчитан, оценка пары к USDC его не стирает — у выбранной пары к USDT он не новый.
#[test]
fn neighbours_are_remembered_by_pair() {
    alone(async {
        let t = usual("seen").await;
        let mut n = listed(deal("Y3", "3000", "20"), ("poloniex", BASE), "USDT", "0.5");
        (n.step, n.transit_to) = (Step::Transfer, Some(v("poloniex")));
        ledger::save(t.core(), &n).await;
        let x = third("Y4");
        let pair = |cash: Cash| relay_target::legs(t.core(), &x, &v("poloniex"), &asset(), false).into_iter().find(|l| l.cash == cash).unwrap();
        let rival = |cash: Cash| arb::core::return_again::rival(t.core(), pair(cash).deal(&x), &v("poloniex"), &asset());
        assert!(price(&t, &x, false).await.0.is_ok());
        assert_eq!(rival(BASE), None);
        // Записи снимаются сверкой: теперь он — новый, а паре к USDC по-прежнему не сосед.
        assert_eq!((rival(BASE), rival(usdc())), (Some("Y3".into()), None));
    });
}

/// Сколько удержала биржа, меряют, только если доля — не пыль по правилам пары, в которой монету продадут: у перегнанной за USDC — пары к USDC. 8967 по цене покупки 0,0155… USDC — 139 USDC: при минимуме 200 это пыль.
#[test]
fn credited_share_is_judged_by_the_pair_of_the_relay() {
    alone(async {
        for (min, measured) in [("1", true), ("200", false)] {
            let t = usual(&format!("credit-{min}")).await;
            let mut x = third("Y5");
            x.cash = relay_cash(&t, &x).await;
            t.rules(min);
            (x.at, x.qty, x.step) = (v("poloniex"), d("8967"), Step::Selling);
            let all = vec![("Y5".to_string(), d("8967"))];
            let zero = d("0");
            let split = Split { shares: all.clone(), raws: all, outsider: zero, pool: d("8967"), records: d("8967"), held: zero, unassigned: zero, excess: zero, over: false, measurable: true };
            assert_eq!(arb::core::credit_apply::decide(t.core(), &mut x, d("8967"), &Default::default(), &split).hold, measured, "{min}");
        }
    });
}

/// Самый полный стакан цели (решение 751) — той же пары, и соседи продают из него раньше: обычный показывает 5000, сосед везёт 3000, нам — 8967 из 11967. 0,0202 × 5000 + 0,0200 × 6967 = 240,34, из них соседа
/// 60,6 — нам 179,74 × 0,5 = 89,87 − 0,08987.
#[test]
fn deepest_book_of_the_pair_is_shared_with_neighbours() {
    alone(async {
        let t = trip("deepest", (bids(&[("0.0080", "500000")]), vec![]), (bids(&[("0.0100", "500000")]), bids(&[("0.0202", "5000"), ("0.0200", "500000")])), "0.5").await;
        t.there.second.0.deep.set(1, &[100]);
        let mut n = listed(deal("Y6", "3000", "20"), ("poloniex", usdc()), "USDT", "0.5");
        (n.step, n.transit_to) = (Step::Transfer, Some(v("poloniex")));
        ledger::save(t.core(), &n).await;
        let (r, at, _) = price(&t, &planned("Y7"), true).await;
        assert_eq!((r.unwrap().net.round_dp(10), at), (d("89.78013"), None));
        assert!(!t.there.second.0.deep.asked().is_empty(), "самый полный стакан не спрашивали");
    });
}

/// Наша часть продажи после соседей: цена и комиссия в валюте пары — тоже только нашей части. Соседи: 100 по 0,022 = 2,2; все 300 по 0,020 = 6: нам 200 за 3,8, по 0,019; комиссия 0,006 − 0,0022.
#[test]
fn own_part_has_own_price_in_the_pair() {
    let quote = |qty: &str, avg: &str, fee: &str| -> Quote {
        let costs = |cur: &str, k: &str| vec![Cost::new(CostKind::TradeFee, d(fee) * d(k), cur, false)];
        Quote {
            venue: v("bsc_dex"),
            asset: asset(),
            side: Side::Sell,
            qty: d(qty),
            fillable_qty: d(qty),
            avg_price: d(avg) * d("0.5"),
            costs: costs("USDT", "0.5"),
            route: None,
            signal_route: None,
            pick: None,
            at: chrono::Utc::now(),
            cash: BASE,
            raw: Some(Box::new(RawQuote { cash: usdc(), avg_price: d(avg), cur: "USDC".into(), costs: costs("USDC", "1"), unit: None, why: None, home: None })),
        }
    };
    let q = arb::core::ride_marginal::later(&quote("300", "0.020", "0.006"), &quote("100", "0.022", "0.0022"), d("200"), d("100"));
    let raw = q.raw.unwrap();
    assert_eq!((q.avg_price, q.costs[0].amount), (d("0.0095"), d("0.0019")));
    assert_eq!((raw.avg_price, raw.costs[0].amount), (d("0.019"), d("0.0038")));
}

/// Основная пара цели не даёт ничего, а вторую не посчитать: K для неё нет — цель не оценена; выручку видно, а вывод USDC закрыт — пути домой нет. «Выручка 0» первой пары не ответ: по ней
/// остаток списали бы в пыль. Обе пусты — тогда ноль.
#[test]
fn empty_pair_does_not_hide_an_unseen_one() {
    alone(async {
        let none = || bids(&[("0", "500000")]);
        let t = trip("hidden", (bids(&[("0.0080", "500000")]), vec![]), (none(), bids(&[("0.0202", "500000")])), "").await;
        let (r, _, went) = price(&t, &third("H1"), false).await;
        assert!(r.as_ref().is_err_and(|e| e.contains("курсы сделки не записаны")), "{r:?}");
        assert_eq!(went.leg.cash, usdc());

        let (t, x) = straight("hidden-way", "H2").await;
        let x = goes(listed(x, ("bingx", BASE), "USDC", "0.5"));
        *t.r.s.polo.0.bids.lock().unwrap() = none();
        {
            let mut nets = t.core().inner.networks.write().unwrap();
            let rows = std::sync::Arc::make_mut(nets.get_mut(&v("poloniex")).unwrap());
            rows.iter_mut().filter(|i| i.asset.ticker == "USDC").for_each(|i| i.withdraw_enabled = false);
        }
        let (r, _, went) = price(&t, &x, false).await;
        assert_eq!((r.unwrap().net, went.way.is_err(), went.leg.cash), (d("180.9522666"), true, usdc()));

        *t.there.second.0.bids.lock().unwrap() = none();
        let (r, _, went) = price(&t, &x, false).await;
        assert_eq!((r.unwrap().net, went.way, went.leg.cash), (d("0"), Ok(d("0")), BASE));
    });
}

/// Здесь цены нет. Вывод USDC с цели стоит 9,5, а запас на ход цены за 1600 с — больше 4 %. Выручка 8967 × 0,0011 = 9,8637 − 0,0098637: после пути и запаса — меньше нуля, не едем; 8967 × 0,0022 = 19,7077 —
/// едем. Остаток: пока оценивали, здесь появилась цена, 3,6 при стоимости 8,01 — убыток больше порога 20 %: это решает человек, а не сравнение с целью, которая ничего не даёт.
#[test]
fn target_that_gives_nothing_is_not_better_than_unknown_here() {
    alone(async {
        for (price, rest, goes_there) in [("0.0011", false, false), ("0.0022", false, true), ("0.0011", true, false)] {
            let (t, mut x) = to_usdc(&format!("nothing-{price}-{rest}"), "N1").await;
            t.r.s.set("profit.price_move_k", None, json!("3")).await;
            t.r.s.set("profit.transit_manual_s", Some("bingx"), json!(1600)).await;
            t.calm().await;
            t.cash_nets();
            {
                let mut nets = t.core().inner.networks.write().unwrap();
                let rows = std::sync::Arc::make_mut(nets.get_mut(&v("poloniex")).unwrap());
                rows.iter_mut().filter(|i| i.asset.ticker == "USDC").for_each(|i| i.withdraw_fee = Some(d("9.5")));
            }
            here_at(&t, &[]);
            *t.r.s.dex.0.bids.lock().unwrap() = vec![];
            *t.r.s.polo.0.bids.lock().unwrap() = bids(&[(price, "500000")]);
            (x.invested, x.spent) = (d("8"), d("0"));
            if rest {
                let shop = t.r.s.bingx.clone();
                t.r.way.on("quote poloniex", Box::new(move || *shop.0.bids.lock().unwrap() = bids(&[("0.0002", "500000")])));
                let mut r = x.buy.clone().unwrap();
                (r.request.side, r.request.venue, r.filled_qty, r.avg_price) = (Side::Sell, v("bingx"), d("1000"), d("0.0004"));
                x.sells.push(r);
                (x.invested, x.proceeds) = (d("8.9"), d("0.8"));
                let b = x.buy.as_mut().unwrap();
                (b.filled_qty, b.avg_price) = (d("10000"), d("0.00089"));
            }
            let lines = relay(&t, &x).await;
            let want = if goes_there { vec![(d("8967"), d(price))] } else { vec![] };
            assert_eq!((t.sold(&BASE), t.sold_here(&BASE)), (want, vec![]), "{price} {rest}: {lines:#?}\n{:#?}", t.r.journal().await);
            assert_eq!(has(&lines, "перегон после пути домой ничего не даёт"), !goes_there, "{price} {rest}: {lines:#?}");
        }
    });
}

/// Запрос цены: куплено на poloniex за USDC, там же и продать дороже — деньги сразу дома. K биржи сменился, пока по нажатию считали заново: выручка — по тому K, с которым цель посчитали,
/// 8967 × 0,0202 × 0,5.
#[test]
fn pressed_price_keeps_its_rate() {
    alone(async {
        let t = usual("pressed").await;
        t.r.s.set("notify.dialog_ttl_s", None, json!(600)).await;
        t.calm().await;
        t.cash_nets();
        let mut x = listed(deal("P3", QTY, "70"), ("bingx", BASE), "USDT", "0.5");
        (x.direction.buy_on, x.direction.buy_cash, x.step) = (v("poloniex"), usdc(), Step::Halted);
        x.cash.as_mut().unwrap().buy = "USDC".into();
        let bought = &mut x.buy.as_mut().unwrap().request;
        (bought.venue, bought.cash) = (v("poloniex"), usdc());
        ledger::save(t.core(), &x).await;
        let asked = t.core().sale_price_query("d.P3").await.unwrap();
        assert_eq!(asked.best_venue.as_deref(), Some("Poloniex"), "{}", asked.text);
        let action = asked.away.unwrap_or_else(|| panic!("{}", asked.text));
        let pressed = ManualCommand { action, source: CommandSource::Ui, by: None, at: chrono::Utc::now() };
        let (came, go) = t.hold();
        let core = t.core().clone();
        let job = tokio::spawn(async move { core.command(pressed).await });
        came.await.unwrap();
        t.k("poloniex", "0.4").await;
        t.calm().await;
        go.send(()).unwrap();
        job.await.unwrap().unwrap();
        for _ in 0..500 {
            if t.r.s.saved("P3").step == Step::Closed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(t.r.s.saved("P3").proceeds, d("90.5667"), "{:#?}", t.r.s.lines("P3"));
    });
}

/// Монета на DEX, по плану — за USDC: 9000 × 0,0202 × 0,5 = 90,9 при затратах 90 — продаём здесь; под ходом очереди уже 89,1, а за какую валюту — не видно. Путь домой вычитать не из чего: 89,1 против
/// 87,1118 на poloniex (88,2 − 0,0882 − вывод 1) — остаёмся. По валюте прежней котировки вычли бы 2,5 за вывод USDC с кошелька, и монета уехала бы.
#[test]
fn currency_of_an_old_quote_is_not_used_after_the_turn() {
    alone(async {
        let t = usual("old-quote").await;
        let usdc_at = alloy_primitives::Address::repeat_byte(0xcc);
        t.r.s.set("usdt_return.mode", None, json!("per_trade")).await;
        t.r.s.set("dex.intermediate_tokens", Some("bsc_dex"), json!([usdc_at.to_string()])).await;
        t.r.s.set("dex.intermediate_enabled", Some("bsc_dex"), json!(true)).await;
        t.r.s.set("venue.bsc_network", Some("bsc_dex"), json!("BEP20")).await;
        t.calm().await;
        t.cash_nets();
        *t.dex.toll.lock().unwrap() = Some(("USDC", "USDC", d("5")));
        *t.r.s.polo.0.bids.lock().unwrap() = bids(&[("0.0098", "500000")]);
        *t.dex.second.0.bids.lock().unwrap() = bids(&[("0.0202", "500000")]);
        for shop in [&t.r.s.dex, &t.dex.second] {
            *shop.0.coin.lock().unwrap() = d(QTY);
        }
        let mut x = goes(listed(deal("N2", QTY, "72"), ("bingx", BASE), "USDT", "0.5"));
        (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bingx"), v("bsc_dex"), v("bsc_dex"));
        let token = Asset { chain: None, ticker: "USDC".into(), contract: Some(usdc_at) };
        let cash = x.cash.as_mut().unwrap();
        (cash.dex_out, cash.sell) = (Some(token.clone()), "USDC".into());
        let paid = relay_target::Paid::from(Cash::Token(Box::new((token.ticker.as_str().into(), token.contract.unwrap()))));
        let asks = Back::of(t.core(), &x, [(&v("poloniex"), &asset())].into_iter(), Some(&paid));
        assert_eq!(asks.here(t.core(), &x, Some(d("89.1")), Some(&paid)).await, Some(d("86.6")), "вывод USDC с кошелька");
        // До решения продать здесь котировку берут дважды: срок venue.book_stale_ms у площадки DEX стенда не задан. Третья — уже под ходом очереди.
        t.dex.second.0.after_quote.lock().unwrap().extend([bids(&[("0.0202", "500000")]), bids(&[("0.0198", "500000")])]);
        let lines = relay(&t, &x).await;
        assert!(has(&lines, "условие не подтвердилось"), "{lines:#?}");
        assert!(t.sold(&BASE).is_empty() && coins_sent(&t) == 0, "{lines:#?}\n{:#?}", t.r.journal().await);
    });
}

/// Монета на DEX, по плану — за USDC: куплено за USDC на bingx. За USDC не продать — продают за USDT, 9000 × 0,01012 = 91,08, и дома их меняют на USDC по 0,503: останется 90,45. Это уже за вычетом
/// пути. Там, на poloniex, 89,1 − 0,0891 − 1 за вывод = 88,01 — остаёмся. Вычли бы путь второй раз, 5 за вывод USDT с кошелька, — здесь стало бы 85,45, и монета уехала бы зря.
#[test]
fn way_home_of_money_of_the_network_is_not_taken_twice() {
    alone(async {
        let t = usual("twice").await;
        let usdc_at = alloy_primitives::Address::repeat_byte(0xcc);
        t.r.s.set("usdt_return.mode", None, json!("per_trade")).await;
        t.r.s.set("dex.intermediate_tokens", Some("bsc_dex"), json!([usdc_at.to_string()])).await;
        t.r.s.set("dex.intermediate_enabled", Some("bsc_dex"), json!(true)).await;
        t.r.s.set("venue.bsc_network", Some("bsc_dex"), json!("BEP20")).await;
        t.calm().await;
        t.cash_nets();
        t.swap("bingx", "0.503");
        *t.dex.toll.lock().unwrap() = Some(("USDT", "USDT", d("5")));
        *t.r.s.polo.0.bids.lock().unwrap() = bids(&[("0.0099", "500000")]);
        *t.r.s.dex.0.bids.lock().unwrap() = bids(&[("0.01012", "500000")]);
        *t.r.s.dex.0.coin.lock().unwrap() = d(QTY);
        let mut x = listed(deal("N3", QTY, "75"), ("bingx", BASE), "USDT", "0.5");
        (x.direction.buy_on, x.direction.buy_cash, x.direction.sell_on, x.at) = (v("bingx"), usdc(), v("bsc_dex"), v("bsc_dex"));
        let token = Asset { chain: None, ticker: "USDC".into(), contract: Some(usdc_at) };
        let cash = x.cash.as_mut().unwrap();
        (cash.buy, cash.sell, cash.dex_out, cash.goes) = ("USDC".into(), "USDC".into(), Some(token.clone()), Some(Goes::Route));
        cash.back = Some(deal_cash::Back { cur: "USDC".into(), asset: token, net: "BEP20".into(), before: None, after: None });
        let lines = relay(&t, &x).await;
        let told = t.r.journal().await;
        assert!(told.iter().any(|(_, l)| l.contains("N3: перегон") && l.contains("продажа здесь +90.45")), "{told:#?}");
        assert!(t.sold(&BASE).is_empty() && !has(&lines, "Перегон на Poloniex"), "{lines:#?}");
        assert_eq!(orders_of(&t), 1, "{lines:#?}");
    });
}

/// Ордеров за валюту сети на DEX.
fn orders_of(t: &Trip) -> usize {
    t.r.s.dex.0.orders.lock().unwrap().len()
}

/// Монеты на DEX, по плану продаются там за USDC, а пути за неё нет: «Продать» покажет USDT — 9000 × 0,0100 на 1 % ниже, 89,10.
async fn shown_on_dex(name: &str, there: &str) -> (Trip, ManualAction) {
    let t = usual(name).await;
    t.r.s.set("stuck.unsent_retries_max", None, json!(0)).await;
    t.calm().await;
    *t.r.s.polo.0.bids.lock().unwrap() = bids(&[(there, "500000")]);
    *t.r.s.dex.0.bids.lock().unwrap() = bids(&[("0.0100", "500000")]);
    // Возврат у этой кнопки — всегда: выводу с Poloniex нужна сеть, он стоит 1. BingX — площадка покупки, деньги там уже дома.
    t.cash_nets();
    here_at(&t, &[("0.0001", "500000")]);
    (*t.r.s.bingx.0.coin.lock().unwrap(), *t.r.s.dex.0.coin.lock().unwrap()) = (d("0"), d(QTY));
    let mut x = listed(deal("X1", QTY, "70"), ("bsc_dex", BASE), "USDT", "0.5");
    (x.direction.buy_on, x.direction.sell_on, x.at, x.step) = (v("bingx"), v("bsc_dex"), v("bsc_dex"), Step::Halted);
    let cash = x.cash.as_mut().unwrap();
    (cash.dex_out, cash.sell) = (Some(Asset { chain: None, ticker: "USDC".into(), contract: Some(alloy_primitives::Address::repeat_byte(0xcc)) }), "USDC".into());
    ledger::save(t.core(), &x).await;
    let mut ask = ManualAction::SellHalted { deal_id: "X1".into(), net: None };
    let text = t.core().sale_question(&mut ask).await.unwrap().text.unwrap();
    assert!(text.contains("за USDT, не меньше 89.10 USDT"), "{text}");
    (t, ask)
}

async fn press_and_wait(t: &Trip, action: ManualAction) -> Vec<String> {
    t.core().command(ManualCommand { action, source: CommandSource::Ui, by: None, at: chrono::Utc::now() }).await.unwrap();
    for _ in 0..1000 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let x = t.r.s.saved("X1");
        let log = t.core().inner.deps.journal.list(1000, None).await.unwrap();
        let told = log.iter().any(|r| r.kind == "core.manual_sale");
        if told && matches!(x.step, Step::Closed | Step::Halted | Step::WaitingHuman) {
            return t.r.s.lines("X1").into_iter().chain(log.into_iter().filter(|r| r.kind == "core.manual_sale").map(|r| r.message)).collect();
        }
    }
    panic!("кнопка не кончила: {:#?}", t.r.s.lines("X1"));
}

/// «Продать и перегнать» по показанной цене. DEX упал до 50, на бирже после затрат около 59: монету не везут, выводов и ордеров ноль, а человеку — нынешние числа. Без числа — везут, как раньше.
/// На бирже 0,0101 — около 90, не хуже показанного: везут. Предел — о DEX: на бирже исполнилось 5000, цена упала до 0,0050, и остаток продают по ней.
#[test]
fn shown_price_judges_the_move_but_does_not_move() {
    alone(async {
        for (there, number) in [("0.0067", true), ("0.0067", false), ("0.0101", true)] {
            let (t, ask) = shown_on_dex(&format!("shown-{there}-{number}"), there).await;
            let ManualAction::SellHalted { deal_id, net } = ask else { unreachable!() };
            *t.r.s.dex.0.bids.lock().unwrap() = bids(&[("0.005555", "500000")]);
            if there == "0.0101" {
                t.r.s.polo.0.replies.lock().unwrap().push_back(deod_661_common::shop::Reply::Upto("5000"));
                t.r.s.polo.0.after_order.lock().unwrap().push_back(bids(&[("0.0050", "500000")]));
            }
            let lines = press_and_wait(&t, ManualAction::SellHaltedReturn { deal_id, net: net.filter(|_| number) }).await;
            let (x, moved) = (t.r.s.saved("X1"), coins_sent(&t) > 0);
            if there == "0.0067" && number {
                assert!(has(&lines, "не перегнано — на Poloniex после затрат сейчас 59.") && has(&lines, "меньше показанных 89.10 USDT"), "{lines:#?}");
                assert!(has(&lines, "за USDT сейчас 49.995 — ниже показанного") && has(&lines, "не меньше 49.50 USDT"), "{lines:#?}");
                let dex = t.r.s.dex.0.orders.lock().unwrap().len() + t.dex.second.0.orders.lock().unwrap().len();
                assert_eq!((moved, dex, t.sold(&BASE).len() + t.sold(&usdc()).len(), x.proceeds), (false, 0, 0, d("0")), "{lines:#?}");
                continue;
            }
            assert_eq!((moved, x.at.clone(), x.step, x.qty), (true, v("poloniex"), Step::Closed, d("0")), "{lines:#?}");
            assert_eq!(t.sold(&BASE).len(), if number { 2 } else { 1 }, "{lines:#?}");
        }
    });
}

/// Везут всё — и цена нужна за всё. На Poloniex глубины на 3000 из 9000: за них около 32 — больше их доли показанного, но не 89,10. Отказ, выводов ноль, и названо показанное число. Рядом BingX берёт всё за 90 —
/// везут туда.
#[test]
fn target_counted_on_a_part_is_judged_by_the_whole() {
    alone(async {
        for other in [false, true] {
            let (t, ask) = shown_on_dex(&format!("part-{other}"), "0.0101").await;
            let ManualAction::SellHalted { deal_id, net } = ask else { unreachable!() };
            *t.r.s.polo.0.bids.lock().unwrap() = bids(&[("0.0110", "3000")]);
            if other {
                here_at(&t, &[("0.0100", "500000")]);
            }
            // Здесь за те же 3000 дали бы 30, а за всё — 49,8: продать здесь нельзя, а цель на части сравнить есть с чем.
            *t.r.s.dex.0.bids.lock().unwrap() = bids(&[("0.0100", "3000"), ("0.0033", "500000")]);
            let lines = press_and_wait(&t, ManualAction::SellHaltedReturn { deal_id, net }).await;
            let x = t.r.s.saved("X1");
            assert!(has(&lines, "на доступной части 3000"), "{lines:#?}");
            assert_eq!(t.sold(&BASE), [], "{lines:#?}");
            if other {
                assert_eq!((x.at.clone(), x.step, t.sold_here(&BASE).len()), (v("bingx"), Step::Closed, 1), "{lines:#?}");
            } else {
                assert!(has(&lines, "не перегнано — на Poloniex после затрат сейчас 31.") && has(&lines, "меньше показанных 89.10 USDT"), "{lines:#?}");
                assert_eq!((coins_sent(&t), x.at.clone(), x.proceeds), (0, v("bsc_dex"), d("0")), "{lines:#?}");
            }
        }
    });
}
