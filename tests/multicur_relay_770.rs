//! Файл: tests/multicur_relay_770.rs
//! Что проверяет: решение 770, П7.2, часть 5 — перегон застрявшей монеты в двух валютах: цель считается в той паре, за которую монету там продадут, по K сделки; сравнение, соседи, глубина и
//! возврат — той же пары; выбранная пара и K записываются вместе с «переводом», держат подписку и переживают перезапуск; ордер на цели идёт в неё.
//! Проверка механизма, не запись: цены и K составлены (tests/multicur_relay_common), ожидаемые числа посчитаны от руки: уезжает 9000, комиссия вывода 33 — приходит 8967; комиссия пары 0,1 %.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_relay}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_relay_common;

use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::relay_target::{self, Back, Priced};
use arb::core::stuck_reason::StuckReason;
use arb::core::types::*;
use arb::core::{deal_cash, feed_hold, ledger, manual_relay, return_depth, stuck};
use deod_661_common::{asset, d, deal, v};
use exec_range_common::alone;
use multicur_relay_common::*;

/// Здесь 0,0080 USDT; там 0,0100 USDT и 0,0202 USDC — при K 0,5 это 0,0101.
async fn usual(name: &str) -> Trip {
    trip(name, (bids(&[("0.0080", "500000")]), bids(&[("0.0140", "500000")])), (bids(&[("0.0100", "500000")]), bids(&[("0.0202", "500000")])), "0.5").await
}

/// Куплено 9000 за 70, затраты 18; план — продать на bingx за USDT: poloniex для неё — третья биржа.
fn third(id: &str) -> Deal {
    listed(deal(id, QTY, "70"), ("bingx", BASE), "USDT", "0.5")
}

/// Та же сделка, но по плану её продают на poloniex за USDC, а монеты лежат на bingx.
fn planned(id: &str) -> Deal {
    listed(deal(id, QTY, "70"), ("poloniex", usdc()), "USDT", "0.5")
}

/// Оценка poloniex; `locked` — стоит ли замок обменов.
async fn price(t: &Trip, x: &Deal, locked: bool) -> Priced {
    relay_target::price_as(t.core(), x, &v("poloniex"), &asset(), None, (None, back(t, x), Some(d("71.928"))), locked).await
}

/// Спрашивают ли у этой сделки путь домой, когда цель — poloniex.
fn back(t: &Trip, x: &Deal) -> Back {
    Back::of(t.core(), x, [(&v("poloniex"), &asset())].into_iter(), false)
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
        assert!(t.sold(&usdc()).is_empty() && t.sold(&BASE).is_empty() && t.r.sent().is_empty(), "{lines:#?}");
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
        assert!(t.r.sent().is_empty() && t.sold_here(&BASE) == [(d(QTY), d("0.0080"))], "{lines:#?}");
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
            assert_eq!(r.unwrap().net, d(want), "{pair:?}");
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
        let mut x = planned("E1");
        // Биржи продажи в снимке ещё нет: её K узнаётся при оценке.
        let cash = x.cash.as_mut().unwrap();
        cash.k.retain(|r| r.venue.0 != "poloniex");
        cash.main.retain(|(at, _)| at.0 != "poloniex");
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

/// Сеть считает в USDC, и на poloniex план продать за него: выручка едет домой прямо, вывод — 1 USDC.
async fn straight(name: &str, id: &str) -> (Trip, Deal) {
    let t = usual(name).await;
    t.r.s.set("dex.net_currency", Some("bsc_dex"), serde_json::json!("USDC")).await;
    t.r.s.set("usdt_return.mode", None, serde_json::json!("per_trade")).await;
    t.r.s.set("notify.dialog_ttl_s", None, serde_json::json!(600)).await;
    t.calm().await;
    t.cash_nets();
    let mut x = listed(deal(id, QTY, "140"), ("poloniex", usdc()), "USDC", "0.5");
    x.cash.as_mut().unwrap().goes = Some(deal_cash::Goes::Straight);
    (t, x)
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
        let mut x = planned("P1");
        x.return_usdt = true;
        ledger::save(t.core(), &x).await;
        manual_relay::run(t.core(), x).await;
        let lines = t.r.s.lines("P1");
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
        let mut x = listed(x, ("bingx", BASE), "USDC", "0.5");
        x.cash.as_mut().unwrap().goes = Some(deal_cash::Goes::Straight);
        *t.r.s.polo.0.bids.lock().unwrap() = bids(&[("0.0080", "500000")]);
        (t.swap("bingx", "0.5"), t.swap("poloniex", "0.5"));
        let back = back(&t, &x);
        let here = back.here(t.core(), &x, Some(d("143.856"))).await.unwrap();
        assert!((here - d("142.712")).abs() < d("0.001"), "{here}");
        let half = back.here(t.core(), &x, Some(d("71.928"))).await.unwrap();
        assert!((half - d("70.856")).abs() < d("0.001"), "{half}");
        let there = async |locked| {
            let to = v("poloniex");
            let a = asset();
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

/// Деньги уже дома — на площадке покупки и в валюте покупки: пути у них нет, хотя валюта и не сети.
#[test]
fn money_at_home_has_no_way() {
    alone(async {
        let (t, mut x) = straight("at-home", "W3").await;
        t.swap("bingx", "0.5");
        (x.direction.buy_on, x.direction.sell_on, x.direction.sell_cash) = (v("bingx"), v("bsc_dex"), BASE);
        let cash = x.cash.as_mut().unwrap();
        cash.buy = "USDT".into();
        cash.main.push((v("bingx"), "USDT".into()));
        let back = back(&t, &x);
        assert_ne!(back, Back::default(), "путь с цели спрашивают");
        assert_eq!(back.here(t.core(), &x, Some(d("143.856"))).await, Some(d("143.856")));
    });
}

/// Обмена здесь нет, и путь домой отсюда не посчитать: цель — за вычетом своего вывода — против полной выручки здесь. Здесь 9000 × 0,010038 × 2 = 180,684 − 0,180684 = 180,503316; там 180,9522666, но
/// после вывода 179,9522666: остаёмся.
#[test]
fn unknown_way_from_here_does_not_help_the_target() {
    alone(async {
        let (t, mut x) = straight("here-unknown", "W4").await;
        x.invested = d("170");
        *t.r.s.bingx.0.bids.lock().unwrap() = bids(&[("0.010038", "500000")]);
        let lines = relay(&t, &x).await;
        assert!(t.r.sent().is_empty() && t.sold_here(&BASE) == [(d(QTY), d("0.010038"))], "{lines:#?}");
        // Дешевле 179,95 — перегон: 9000 × 0,0099 × 2 за вычетом комиссии = 178,0218.
        let (t, mut x) = straight("here-less", "W5").await;
        x.invested = d("170");
        *t.r.s.bingx.0.bids.lock().unwrap() = bids(&[("0.0099", "500000")]);
        let lines = relay(&t, &x).await;
        assert_eq!(t.sold(&usdc()), [(d("8967"), d("0.0202"))], "{lines:#?}");
    });
}

/// Порог убытка меряют по выручке до пути домой, как и у продажи здесь: вложено 170 и 18, на цели 180,9522666 — убыток 4,15 %, а после вывода — 4,73 %. Порог 4,5 — цель годится.
#[test]
fn threshold_is_measured_before_the_way_home() {
    alone(async {
        let (t, mut x) = straight("limit", "W6").await;
        t.r.s.set("stuck.relay_max_loss_pct", None, serde_json::json!("4.5")).await;
        (t.calm().await, t.cash_nets());
        x.invested = d("170");
        let lines = relay(&t, &x).await;
        assert_eq!(t.sold(&usdc()), [(d("8967"), d("0.0202"))], "{lines:#?}");
    });
}

/// Выручке с цели домой пути нет: валюта не та, обмена там нет — не цель, и человеку сказано почему. Возврат выключен — выручка там и останется: цель годится, число — по K.
#[test]
fn target_without_a_way_home_is_not_a_target() {
    alone(async {
        for off in [false, true] {
            let (t, mut x) = straight(&format!("no-way-{off}"), "W7").await;
            (x.direction.sell_on, x.direction.sell_cash) = (v("bingx"), BASE);
            let cash = x.cash.as_mut().unwrap();
            cash.main.push((v("bingx"), "USDT".into()));
            if off {
                cash.goes = Some(deal_cash::Goes::Off);
            }
            let lines = relay(&t, &x).await;
            let sold = t.sold(&BASE);
            assert_eq!(sold, if off { vec![(d("8967"), d("0.0100"))] } else { vec![] }, "{lines:#?}");
            assert_eq!(has(&lines, "Перегон на poloniex: выручке USDT с Poloniex домой пути нет") || has(&lines, "Перегон на poloniex: затраты возврата USDT"), !off, "{lines:#?}");
        }
    });
}

/// Остаток сравнили со всеми: цель 8967 × 0,0199 = 178,4433 − 0,1784433 − вывод 1 = 177,2649 хуже, чем здесь 179,82 − 1,18 (обмен и вывод). Под ходом здесь должно быть не меньше 177,2649 + 1,18: путь домой в
/// той выручке не вычтен. Пока оценивали, цена здесь упала до 178,0218 — условие не подтвердилось.
#[test]
fn rest_is_compared_with_its_own_way_home() {
    alone(async {
        let (t, mut x) = straight("rest", "W8").await;
        t.swap("bingx", "0.5");
        *t.r.s.bingx.0.bids.lock().unwrap() = bids(&[("0.0100", "500000")]);
        *t.there.second.0.bids.lock().unwrap() = bids(&[("0.0199", "500000")]);
        let shop = t.r.s.bingx.clone();
        t.r.way.on("second poloniex", Box::new(move || *shop.0.bids.lock().unwrap() = bids(&[("0.0099", "500000")])));
        let mut r = x.buy.clone().unwrap();
        (r.request.side, r.request.venue, r.request.cash, r.filled_qty, r.avg_price) = (Side::Sell, v("poloniex"), usdc(), d("1000"), d("0.02"));
        x.sells.push(r);
        (x.invested, x.proceeds) = (d("220"), d("20"));
        let b = x.buy.as_mut().unwrap();
        (b.filled_qty, b.avg_price) = (d("10000"), d("0.022"));
        let lines = relay(&t, &x).await;
        assert!(t.r.sent().is_empty() && has(&lines, "условие не подтвердилось"), "{lines:#?}");
    });
}

/// Кнопка: здесь 9000 × 0,01006 × 2 = 181,08 − 0,18108 = 180,89892, но обмен и вывод стоят 1,18; там 180,9522666 и вывод 1: 179,95 больше 179,72. То же, когда здесь видна только часть, 8990:
/// 180,698 − 1,18 = 179,52.
#[test]
fn button_compares_after_the_way_home() {
    alone(async {
        for deep in ["500000", "8990"] {
            let (t, mut x) = straight(&format!("press-{deep}"), "W9").await;
            t.swap("bingx", "0.5");
            x.return_usdt = true;
            *t.r.s.bingx.0.bids.lock().unwrap() = bids(&[("0.010060", deep)]);
            ledger::save(t.core(), &x).await;
            manual_relay::run(t.core(), x).await;
            let lines = t.r.s.lines("W9");
            assert!(has(&lines, "выбор — перегон на poloniex"), "{deep}: {lines:#?}");
            assert_eq!(t.sold(&usdc()), [(d("8967"), d("0.0202"))], "{deep}: {lines:#?}");
        }
    });
}
