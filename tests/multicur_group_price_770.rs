//! Файл: tests/multicur_group_price_770.rs
//! Что проверяет: решение 770, П7.1, часть 3 — цена возврата докупки по маршруту: обмен стоит разность «вся группа с ней − группа без неё», фиксированная комиссия и газ обмена — ноль,
//! минимумы бирж — на сумме группы; со своим возвратом (решение 738) и при другом маршруте цена как у отдельной сделки; окончательный расчёт лишней котировки не просит.
//! Проверка механизма, не запись: цены и суммы составлены.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_cases_common.

mod multicur_cases_common;
#[path = "multicur_cases_common/route.rs"]
mod route;
mod t533_common;

use arb::core::coin_key::CoinKey;
use arb::core::costs::{Calc, Live, Source};
use arb::core::deal::{Deal, Step};
use arb::core::deal_cash::{self, Goes};
use arb::core::deal_group::DealGroup;
use arb::core::dry::Mode;
use arb::core::precheck::replan_sized;
use arb::core::precheck_fast::{Path, Want};
use arb::core::profit::{Verdict, decide};
use arb::core::size::Fail;
use arb::core::types::*;
use arb::core::{coin_group, coin_ride, ledger, tip_reprice};
use arb::settings::scope::Scope;
use multicur_cases_common::{BSC, Desk, X, big, cost, d};
use route::{routes, told};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};

async fn planned(t: &Desk, way: &Direction) -> Calc {
    match decide(&t.core, way, &Mode::Live).await {
        Verdict::Accept(c) => c,
        Verdict::Reject { reason, .. } => panic!("{reason}"),
    }
}

/// Биржа ↔ биржа, пары к USDT, вывод USDT закрыт: домой едет USDC, обмен на обеих биржах. Цена обмена хуже с объёмом, у вывода есть и доля от суммы.
async fn exchanges(name: &str) -> (Desk, Direction) {
    let t = Desk::new(name, BSC, "USDT", &["USDT", "USDC"]).await;
    t.depth("1000");
    t.price("mexc", X, "USDT", "1");
    t.price("bingx", X, "USDT", "1.0110");
    t.price("bingx", "USDC", "USDT", "1.0000");
    t.price("mexc", "USDC", "USDT", "0.9970");
    t.edit("bingx", "USDT", |i| i.withdraw_enabled = false);
    t.edit("bingx", "USDC", |i| i.withdraw_fee_pct = Some(d("0.0001")));
    t.bend("0.0000001");
    let way = t.way(("mexc", "USDT"), ("bingx", "USDT"));
    set(&t.core, coin_ride::TOP_UP, Scope::Global, json!(true)).await;
    assert_eq!(routes(&t.cx(&way)), ["USDT→USDC на bingx | USDC | USDC→USDT на mexc"]);
    (t, way)
}

/// Покупка на DEX, продажа к USDC: домой едет USDC, обмен на кошельке. Цена обмена хуже с объёмом.
async fn wallet(name: &str) -> (Desk, Direction) {
    let t = Desk::new(name, BSC, "USDT", &["USDT", "USDC"]).await;
    t.wallet(&["USDC"]).await;
    t.depth("1000");
    t.slope("0.000001");
    t.price("bsc_dex", X, "USDT", "1");
    t.price("bsc_dex", "USDC", "USDT", "0.9988");
    t.price("bingx", X, "USDC", "1.0150");
    let way = t.way(("bsc_dex", ""), ("bingx", "USDC"));
    set(&t.core, coin_ride::TOP_UP, Scope::Global, json!(true)).await;
    (t, way)
}

/// Сделка группы `a1` по этому плану купила монеты и везёт их.
async fn riding(t: &Desk, plan: &Calc) -> Deal {
    let mut x = Deal::new("a1".into(), plan.direction.clone(), serde_json::to_value(plan).unwrap(), plan.profit_usd);
    (x.step, x.at, x.qty, x.invested) = (Step::Transfer, x.direction.buy_on.clone(), plan.qty, plan.invested);
    x.cash = deal_cash::entry(&t.core, &x.direction, plan).unwrap();
    x.group = Some(Box::new(DealGroup::new("a1")));
    ledger::save(&t.core, &x).await;
    coin_ride::board(&t.core, &x.direction, &x.id, Some("a1".into()));
    x
}

/// Затраты возврата `sum` в валюте сети: каждая — видом и суммой.
async fn costs(t: &Desk, way: &Direction, sum: Decimal) -> Result<Vec<Cost>, Fail> {
    let cx = t.cx(way);
    Live { core: &t.core, src: None }.ret(&cx, sum).await
}

fn of(all: &[Cost], kind: CostKind) -> Decimal {
    all.iter().filter(|c| c.kind == kind).map(|c| c.amount).sum()
}

fn total(all: &[Cost]) -> Decimal {
    all.iter().map(|c| c.amount).sum()
}

/// Обмен докупки — разность стоимости «группа с ней − группа без неё» по тому же стакану, а не цена её суммы с начала стакана; фиксированная комиссия вывода у группы одна.
#[test]
fn top_up_plan_has_swap_price() {
    big(async {
        let (t, way) = exchanges("gp-swap").await;
        let first = planned(&t, &way).await;
        let (had, own) = (first.proceeds, d("700"));
        let (group, both, alone) = (costs(&t, &way, had).await.unwrap(), costs(&t, &way, had + own).await.unwrap(), costs(&t, &way, own).await.unwrap());
        riding(&t, &first).await;
        let got = costs(&t, &way, own).await.unwrap();
        assert_eq!(total(&got).round_dp(8), (total(&both) - total(&group)).round_dp(8), "{got:?}");
        assert!(of(&got, CostKind::SwapCex) > of(&alone, CostKind::SwapCex), "после денег группы стакан хуже");
        // 0,30 USDC вывода первой сделки — не наши. Доля 0,0001 — на свои USDC, а их у докупки меньше: стакан после денег группы хуже. 700 USDT купили бы одни по 1 + 0,0000001 × 700,
        // после G — по 1 + 0,0000001 × (2G + 700): USDC меньше на 700 × 2G × 0,0000001.
        let k = d("0.9990");
        let fewer = d("700") * d("2") * had * d("0.0000001");
        let need = of(&alone, CostKind::WithdrawFee) - d("0.30") * k - fewer * d("0.0001") * k;
        assert!((of(&got, CostKind::WithdrawFee) - need).abs() < d("0.000002"), "шаг ордера 0,01 USDC × 0,0001: {got:?}, {need}");
        // План докупки берёт эту же цену и тот же маршрут.
        let plan = planned(&t, &way).await;
        assert_eq!(plan.cash.as_ref().unwrap().route.as_deref().map(told), first.cash.as_ref().unwrap().route.as_deref().map(told));
        let paid = cost(&first, CostKind::UsdtReturn) - cost(&plan, CostKind::UsdtReturn);
        assert!((paid - d("0.30") * k).abs() < d("0.01"), "{paid}");
    });
}

/// Фиксированная часть — один раз на группу, у той, что едет этим маршрутом. Группа едет иначе или выручка остаётся на месте — у докупки свой вывод с полной ценой.
#[test]
fn fixed_part_once() {
    big(async {
        let (t, way) = exchanges("gp-route").await;
        let alone = costs(&t, &way, d("700")).await.unwrap();
        let mut x = riding(&t, &planned(&t, &way).await).await;
        let fee = |all: &[Cost]| of(all, CostKind::WithdrawFee);
        let shared = costs(&t, &way, d("700")).await.unwrap();
        assert!(fee(&shared) < fee(&alone));
        let back = x.cash.as_ref().unwrap().back.clone().unwrap();
        let mut other = back.clone();
        other.after = None;
        for (back, goes) in [(Some(other), Goes::Route), (None, Goes::Straight), (None, Goes::Off)] {
            let cash = x.cash.as_mut().unwrap();
            (cash.back, cash.goes) = (back, Some(goes));
            ledger::save(&t.core, &x).await;
            assert_eq!(costs(&t, &way, d("700")).await.unwrap(), alone, "{goes:?}");
        }
        // Сделка без снимка валют вернётся сама; вышедшая из группы — тоже.
        let mut old = x.clone();
        old.cash = None;
        ledger::save(&t.core, &old).await;
        assert_eq!(costs(&t, &way, d("700")).await.unwrap(), alone);
        let cash = x.cash.as_mut().unwrap();
        (cash.back, cash.goes) = (Some(back), Some(Goes::Route));
        ledger::save(&t.core, &x).await;
        assert_eq!(costs(&t, &way, d("700")).await.unwrap(), shared);
        x.group.as_mut().unwrap().left = true;
        ledger::save(&t.core, &x).await;
        assert_eq!(costs(&t, &way, d("700")).await.unwrap(), alone);
    });
}

/// Минимум ордера обмена, вывода и депозита — на сумме группы: мелкая докупка проходит с крупной группой и не проходит одна и с мелкой.
#[test]
fn minimums_are_of_the_whole_group() {
    big(async {
        let (t, way) = exchanges("gp-min").await;
        let small = |r: Result<Vec<Cost>, Fail>| matches!(r, Err(Fail::TooSmall(_)));
        assert!(small(costs(&t, &way, d("2")).await), "одна");
        let mut x = riding(&t, &planned(&t, &way).await).await;
        assert!(costs(&t, &way, d("2")).await.is_ok());
        // Каждый предел отдельно: группа 1000, докупка 2.
        for (what, set, ok) in [("вывод", 900, true), ("вывод", 1100, false), ("депозит", 900, true), ("депозит", 1100, false)] {
            let at = if what == "вывод" { "bingx" } else { "mexc" };
            t.edit(at, "USDC", |i| if what == "вывод" { i.withdraw_min = Some(set.into()) } else { i.deposit_min = Some(set.into()) });
            assert_eq!(costs(&t, &way, d("2")).await.is_ok(), ok, "{what} {set}");
            t.edit(at, "USDC", |i| (i.withdraw_min, i.deposit_min) = (Some(d("5")), Some(d("1"))));
        }
        for (id, set, ok) in [("bingx", 900, true), ("bingx", 1100, false), ("mexc", 900, true), ("mexc", 1100, false)] {
            t.market_with(id, |p| p.min_notional = Some(set.into()));
            assert_eq!(costs(&t, &way, d("2")).await.is_ok(), ok, "ордер {id} {set}");
            t.market(id);
        }
        x.plan["proceeds"] = json!("1");
        ledger::save(&t.core, &x).await;
        assert!(small(costs(&t, &way, d("2")).await), "группа мелкая");
    });
}

/// Со своим возвратом (решение 738) цена — как у отдельной сделки, а минимумы — на сумме группы, как сейчас.
#[test]
fn own_return_pays_alone() {
    big(async {
        let (t, way) = exchanges("gp-own").await;
        let alone = costs(&t, &way, d("700")).await.unwrap();
        riding(&t, &planned(&t, &way).await).await;
        set(&t.core, "exec.top_up_own_return", Scope::Venue("bingx".into()), json!(true)).await;
        assert_eq!(costs(&t, &way, d("700")).await.unwrap(), alone);
        assert!(costs(&t, &way, d("2")).await.is_ok());
    });
}

/// Первая сделка продана и ждёт общего возврата: в группе — её настоящая выручка, а не план; монеты уже не в пути.
#[test]
fn waiting_money_counts_too() {
    big(async {
        let (t, way) = exchanges("gp-wait").await;
        let first = planned(&t, &way).await;
        let (group, both) = (costs(&t, &way, d("300")).await.unwrap(), costs(&t, &way, d("1000")).await.unwrap());
        let mut x = riding(&t, &first).await;
        // Вложенная сделка ещё покупает: общий возврат её ждёт.
        coin_group::join(&t.core, "a1");
        (x.step, x.at, x.qty) = (Step::Selling, v("bingx"), Decimal::ZERO);
        let sale = TradeResult {
            request: TradeRequest {
                venue: v("bingx"),
                asset: x.direction.asset.clone(),
                side: Side::Sell,
                qty: d("300"),
                worst_price: OwnPx::for_test(d("1")),
                deal_id: x.id.clone(),
                route: None,
                exit_position: true,
                remeasure: None,
                cash: Cash::Base,
                client_id: None,
            },
            status: TradeStatus::Filled,
            filled_qty: d("300"),
            avg_price: d("1"),
            fees: vec![],
            venue_ref: "1".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
        };
        arb::core::proceeds_ledger::add(&t.core, &mut x, &v("bingx"), &Cash::Base, d("300")).await;
        x.sells.push(sale);
        ledger::save(&t.core, &x).await;
        ledger::finish(&t.core, &mut x, Step::Closed, "продано").await;
        assert_eq!(x.group.as_ref().unwrap().wait, Some((v("bingx"), d("300"))), "{:?}", x.timeline);
        for released in [false, true] {
            if released {
                // Задача сделки кончилась; вложенная купила и стала идущей без плана — группа жива.
                let mut b = x.clone();
                (b.id, b.step, b.qty, b.plan["proceeds"]) = ("b1".into(), Step::Transfer, d("1"), json!("0"));
                b.group.as_mut().unwrap().wait = None;
                ledger::save(&t.core, &b).await;
                coin_ride::board(&t.core, &way, "b1", Some("a1".into()));
                coin_ride::release(&t.core, &CoinKey::of(&way.asset), Some("a1"));
            }
            assert_eq!(total(&costs(&t, &way, d("700")).await.unwrap()).round_dp(8), (total(&both) - total(&group)).round_dp(8), "{released}");
        }
    });
}

/// Обмен на кошельке: наша цена — после денег группы, газ обмена уже оплачен. Котировку денег группы просит один подбор, один раз; окончательный расчёт берёт её же и просит только свою.
#[test]
fn wallet_swap_after_the_group() {
    big(async {
        let (t, way) = wallet("gp-wallet").await;
        let first = planned(&t, &way).await;
        let k = d("0.9990");
        // Деньги группы — выручка плана в USDC без комиссии вывода.
        let group = (first.proceeds / k - d("0.30")).round_dp(6);
        riding(&t, &first).await;
        t.sized();
        let plan = planned(&t, &way).await;
        let asked: Vec<_> = t.sized().iter().map(|q| q.round_dp(6)).collect();
        assert_eq!(asked.iter().filter(|q| **q == group).count(), 1, "{asked:?}");
        assert_eq!(asked.len(), 3, "верх подбора, деньги группы, окончательный объём: {asked:?}");
        assert!(asked[2] > group && asked[2] < asked[..2].iter().copied().max().unwrap(), "{asked:?}");
        // Цена падает на 0,000001 за единицу: средняя на отрезке от G до G + q — 0,9988 − 0,000001 × (2G + q).
        let back = plan.sell_qty * plan.sell_avg / k * d("0.999");
        let price = d("0.9988") - d("0.000001") * (d("2") * group + back);
        let lost = back * k - back * price;
        let swap = cost(&plan, CostKind::SwapDex);
        assert!((swap - lost).abs() < d("0.01"), "{swap} и {lost}");
        assert!(cost(&first, CostKind::Gas) > cost(&plan, CostKind::Gas), "газ обмена валюты заплатила первая");
        assert_eq!((cost(&first, CostKind::UsdtReturn), cost(&plan, CostKind::UsdtReturn)), (d("0.2997"), d("0")), "0,30 USDC по K — у первой");
    });
}

/// Потеря докупки на обмене `own` USDC на кошельке после денег группы `group`: цена `p` падает на 0,000001 за единицу.
fn lost(p: &str, group: Decimal, own: Decimal) -> Decimal {
    own * d("0.9990") - own * (d(p) - d("0.000001") * (d("2") * group + own))
}

/// Быстрый пересчёт предпроверки и повторная покупка (precheck.rs replan_sized) подбора не делают и строят новый расчёт: докупка всё равно платит цену после денег группы, а не среднюю.
/// Новой котировки денег группы нет. Цена сдвинулась, группа изменилась — доля та же, по нынешней цене и нынешним деньгам.
#[test]
fn fast_recalc_pays_the_price_after_the_group() {
    big(async {
        let (t, way) = wallet("gp-fast").await;
        let first = planned(&t, &way).await;
        let k = d("0.9990");
        let mut x = riding(&t, &first).await;
        let plan = planned(&t, &way).await;
        assert!(plan.cash.as_ref().unwrap().route.as_ref().unwrap().shared && !first.cash.as_ref().unwrap().route.as_ref().unwrap().shared);
        t.sized();
        for (price, had) in [("0.9988", first.proceeds), ("0.9980", first.proceeds), ("0.9988", d("600")), ("0.9980", d("1500"))] {
            t.price("bsc_dex", "USDC", "USDT", price);
            x.plan["proceeds"] = json!(had.to_string());
            ledger::save(&t.core, &x).await;
            let mut want = Want::new(plan.qty);
            let Verdict::Accept(fast) = replan_sized(&t.core, &way, None, Some(&mut want)).await else { panic!("{want:?}") };
            assert_eq!(want.path, Some(Path::Used));
            let (group, own) = (had / k - d("0.30"), fast.sell_qty * fast.sell_avg / k * d("0.999"));
            let (swap, need) = (cost(&fast, CostKind::SwapDex), lost(price, group, own));
            assert!((swap - need).abs() < d("0.01"), "{price} {had}: {swap} и {need}");
            assert_eq!(t.sized().len(), 1, "только наш обмен вместе с группой");
            if price == "0.9988" && had == first.proceeds {
                assert!((swap - cost(&plan, CostKind::SwapDex)).abs() < d("0.00001"), "как у кандидата");
            }
        }
    });
}

/// Котировка денег группы не вышла: второй раз её не просят, наклон неизвестен. Обмен не дешевле настоящего, а лишнее — не больше постоянной части разницы с курсом на долю группы.
#[test]
fn silent_group_quote_is_asked_once() {
    big(async {
        let (t, way) = wallet("gp-silent").await;
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        let k = d("0.9990");
        let group = first.proceeds / k - d("0.30");
        t.mute(group);
        t.sized();
        let plan = planned(&t, &way).await;
        assert_eq!(t.sized().iter().filter(|q| q.round_dp(2) == group.round_dp(2)).count(), 1);
        let own = plan.sell_qty * plan.sell_avg / k * d("0.999");
        let (swap, need) = (cost(&plan, CostKind::SwapDex), lost("0.9988", group, own));
        // Курс 0,9990, цена первой единицы 0,9988: постоянная часть — 0,0002.
        let extra = d("0.0002") * own * group / (group + own);
        assert!(swap > need && swap < need + extra + d("0.01"), "{swap}: {need} и лишнее {extra}");
    });
}

/// Переоценка чаевых после уменьшенной покупки узнаёт докупку по плану: фиксированной комиссии и газа обмена у неё нет, минимум вывода — на сумме группы.
#[test]
fn tip_reprice_knows_the_top_up() {
    big(async {
        let (t, way) = wallet("gp-tip").await;
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        let plan = planned(&t, &way).await;
        let mut alone = plan.clone();
        alone.cash.as_mut().unwrap().route.as_mut().unwrap().shared = false;
        let profit = async |p: &Calc, part: &str| tip_reprice::reprice(&t.core, p, None, None, p.qty * d(part), p.invested * d(part)).await.map(|x| x.0);
        let (got, other) = (profit(&plan, "0.5").await.unwrap(), profit(&alone, "0.5").await.unwrap());
        // Отдельная сделка: 0,30 USDC вывода и газ обмена 0,05, зато пулы — с начала.
        let (group, own) = (first.proceeds / d("0.9990") - d("0.30"), plan.qty * d("0.5") * d("1.0150") * d("0.999"));
        let need = d("0.2997") + d("0.05") + lost("0.9988", d("0"), own - d("0.30")) - lost("0.9988", group, own);
        assert!((got - other - need).abs() < d("0.01"), "{got} − {other}, а не {need}");
        // Минимум вывода 600: половина покупки — около 507 USDC — одна не проходит, а с группой проходит.
        let least = |p: &Calc| {
            let mut p = p.clone();
            p.cash.as_mut().unwrap().route.as_mut().unwrap().out.as_mut().unwrap().withdraw_min = Some(d("600"));
            p
        };
        assert_eq!(profit(&least(&alone), "0.5").await, None);
        assert_eq!(profit(&least(&plan), "0.5").await, Some(got));
    });
}

/// Кошелёк отвечает на верхний объём подбора не полностью: наклон — по исполнимому. Быстрый пересчёт платит настоящую цену после денег группы.
#[test]
fn thin_pools_do_not_flatten_the_slope() {
    big(async {
        let (t, way) = wallet("gp-thin").await;
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        // Верх подбора — около 6000, глубины — 2200: на группу и докупку хватает.
        t.thin("2200");
        let plan = planned(&t, &way).await;
        let Verdict::Accept(fast) = replan_sized(&t.core, &way, None, Some(&mut Want::new(plan.qty))).await else { panic!("пересчёт отказал") };
        let k = d("0.9990");
        let (group, own) = (first.proceeds / k - d("0.30"), fast.sell_qty * fast.sell_avg / k * d("0.999"));
        for (what, p) in [("план", &plan), ("пересчёт", &fast)] {
            let (swap, need) = (cost(p, CostKind::SwapDex), lost("0.9988", group, own));
            assert!((swap - need).abs() < d("0.01"), "{what}: {swap} и {need}");
        }
    });
}

/// Цена падает не ровно, а уступом: сверх 1500 USDC единица дешевле на 0,001. Группа (около 1015) до уступа не доходит, докупка — доходит. Наклон, снятый до верха подбора, уступ сглаживает:
/// недосчёт — не больше пятой части потери докупки, и это в разы меньше, чем по средней цене.
#[test]
fn uneven_curve_error_is_bounded() {
    big(async {
        let (t, way) = wallet("gp-cliff").await;
        t.slope("0");
        t.cliff("1500", "0.001");
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        let plan = planned(&t, &way).await;
        let k = d("0.9990");
        let (group, own) = (first.proceeds / k - d("0.30"), plan.sell_qty * plan.sell_avg / k * d("0.999"));
        let over = group + own - d("1500");
        assert!(group < d("1500") && over > d("0"));
        // Настоящая: 0,0002 с единицы — разница с курсом, 0,001 — с каждой единицы за уступом. По средней за уступ платила бы лишь доля own / (group + own).
        let (real, flat) = (own * d("0.0002") + over * d("0.001"), own * d("0.0002") + over * d("0.001") * own / (group + own));
        let swap = cost(&plan, CostKind::SwapDex);
        assert!(swap <= real + d("0.01") && swap >= real * d("0.8"), "{swap}: настоящая {real}");
        assert!(real - swap < (real - flat) / d("2"), "{swap}: по средней {flat}");
    });
}

/// Котировка денег группы не вышла, а наклон остался от прежнего замера, когда пулы были мельче: он выбрасывается.
#[test]
fn old_slope_is_dropped_when_the_group_is_silent() {
    big(async {
        let (t, way) = wallet("gp-old").await;
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        let k = d("0.9990");
        let group = first.proceeds / k - d("0.30");
        t.slope("0.0000015");
        planned(&t, &way).await;
        t.slope("0.000001");
        t.mute(group);
        let plan = planned(&t, &way).await;
        let own = plan.sell_qty * plan.sell_avg / k * d("0.999");
        let (swap, need) = (cost(&plan, CostKind::SwapDex), lost("0.9988", group, own));
        let extra = d("0.0002") * own * group / (group + own);
        assert!(swap > need && swap < need + extra + d("0.01"), "{swap}: {need} и лишнее {extra}");
    });
}

/// Весь объём кошелёк не меняет, а деньги группы — меняет: её ответ не теряется, следующие точки подбора его не просят, а наклон считают по нему же, как только ответит и объём.
#[test]
fn answer_of_the_group_survives_a_refusal() {
    big(async {
        let (t, way) = wallet("gp-wall").await;
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        let group = first.proceeds / d("0.9990") - d("0.30");
        // Прежний замер — на пулах вдвое глубже.
        t.slope("0.0000005");
        planned(&t, &way).await;
        t.slope("0.000001");
        // Верх подбора и крупные точки — отказ, мелкие — ответ.
        t.wall("1500");
        t.sized();
        let plan = planned(&t, &way).await;
        assert_eq!(t.sized().iter().filter(|q| q.round_dp(2) == group.round_dp(2)).count(), 1);
        let own = plan.sell_qty * plan.sell_avg / d("0.9990") * d("0.999");
        assert!(group + own < d("1500"), "{own}");
        let (swap, need) = (cost(&plan, CostKind::SwapDex), lost("0.9988", group, own));
        assert!((swap - need).abs() < d("0.01"), "наклон — нового замера: {swap} и {need}");
    });
}

/// Сколько времени добавляет докупке цена после денег группы: тот же возврат без группы и с ней. Числа — в журнал.
#[test]
fn time_of_the_new_steps() {
    big(async {
        for wallet_ in [false, true] {
            let (t, way) = if wallet_ { wallet("gp-time-w").await } else { exchanges("gp-time-x").await };
            let first = planned(&t, &way).await;
            let live = Live { core: &t.core, src: None };
            let spent = async || {
                let mut all = vec![];
                for _ in 0..1000 {
                    let cx = t.cx(&way);
                    let at = std::time::Instant::now();
                    live.ret(&cx, d("700")).await.unwrap();
                    all.push(at.elapsed());
                }
                all.sort();
                (all[500], all[990])
            };
            let alone = spent().await;
            riding(&t, &first).await;
            println!("@@ возврат, обмен на {}, середина и p99: отдельная сделка {alone:?}, докупка {:?}", if wallet_ { "кошельке" } else { "биржах" }, spent().await);
        }
    });
}

/// Группа появилась посреди подбора: весь объём уже спрошен, деньги группы — ещё нет. Наклон — по обоим ответам, а не прежний.
#[test]
fn group_that_came_later_is_measured() {
    big(async {
        let (t, way) = wallet("gp-later").await;
        let first = planned(&t, &way).await;
        let cx = t.cx(&way);
        let live = Live { core: &t.core, src: None };
        live.ret(&cx, d("1000")).await.unwrap();
        riding(&t, &first).await;
        live.ret(&cx, d("1000")).await.unwrap();
        // Подбора после этого не было: быстрый пересчёт знает только наклон, снятый здесь.
        let mut want = Want::new(first.qty);
        let Verdict::Accept(fast) = replan_sized(&t.core, &way, None, Some(&mut want)).await else { panic!("{want:?}") };
        assert_eq!(want.path, Some(Path::Used));
        let (group, own) = (first.proceeds / d("0.9990") - d("0.30"), fast.sell_qty * fast.sell_avg / d("0.9990") * d("0.999"));
        let (swap, need) = (cost(&fast, CostKind::SwapDex), lost("0.9988", group, own));
        assert!((swap - need).abs() < d("0.01"), "{swap} и {need}");
    });
}

/// Группа ответила в одном вызове, весь объём — в следующем, а между ними пулы подорожали: больший объём «лучше» меньшего — это не наклон 0. Работает запасная ветка: докупка платит больше
/// средней цены.
#[test]
fn moved_pools_are_not_a_flat_curve() {
    big(async {
        let (t, way) = wallet("gp-moved").await;
        t.slope("0.0000001");
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        // Прежний замер: наклон настоящий, но к новому ответу группы он не относится.
        costs(&t, &way, d("1000")).await.unwrap();
        let cx = t.cx(&way);
        let live = Live { core: &t.core, src: None };
        t.price("bsc_dex", "USDC", "USDT", "0.9960");
        t.wall("1100");
        assert!(live.ret(&cx, d("1000")).await.is_err(), "ответила только группа");
        t.price("bsc_dex", "USDC", "USDT", "0.9985");
        t.wall("1000000");
        live.ret(&cx, d("1000")).await.unwrap();
        let mut want = Want::new(first.qty);
        let Verdict::Accept(fast) = replan_sized(&t.core, &way, None, Some(&mut want)).await else { panic!("{want:?}") };
        assert_eq!(want.path, Some(Path::Used));
        let (group, own) = (first.proceeds / d("0.9990") - d("0.30"), fast.sell_qty * fast.sell_avg / d("0.9990") * d("0.999"));
        // Средняя на весь объём; запасная ветка добавляет разницу с курсом на долю группы.
        let gap = d("0.9990") - (d("0.9985") - d("0.0000001") * (group + own));
        let need = own * gap * (Decimal::ONE + group / (group + own));
        let swap = cost(&fast, CostKind::SwapDex);
        println!("@@ пулы сдвинулись: {swap}, от руки {need}");
        assert!((swap - need).abs() < d("0.01"), "{swap}, а не {need}; по средней — {}", own * gap);
    });
}

/// Пул ровный, оба ответа одного вызова: наклон 0 — настоящий, докупка платит среднюю цену, лишнего ей не приписано.
#[test]
fn flat_pool_has_no_slope() {
    big(async {
        let (t, way) = wallet("gp-flat").await;
        t.slope("0");
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        let plan = planned(&t, &way).await;
        let Verdict::Accept(fast) = replan_sized(&t.core, &way, None, Some(&mut Want::new(plan.qty))).await else { panic!("пересчёт отказал") };
        let own = fast.sell_qty * fast.sell_avg / d("0.9990") * d("0.999");
        assert!((cost(&fast, CostKind::SwapDex) - own * d("0.0002")).abs() < d("0.001"), "{}", cost(&fast, CostKind::SwapDex));
    });
}

/// Больший объём чуть дороже меньшего, оба ответа одного вызова: это не наклон, а ноль. Докупка платит среднюю цену: ни выгоды сверх неё, ни запасной надбавки.
#[test]
fn rounding_up_is_a_flat_pool() {
    big(async {
        let (t, way) = wallet("gp-round").await;
        t.price("bsc_dex", "USDC", "USDT", "0.9980");
        t.slope("-0.0000001");
        let first = planned(&t, &way).await;
        riding(&t, &first).await;
        let plan = planned(&t, &way).await;
        let Verdict::Accept(fast) = replan_sized(&t.core, &way, None, Some(&mut Want::new(plan.qty))).await else { panic!("пересчёт отказал") };
        let (group, own) = (first.proceeds / d("0.9990") - d("0.30"), fast.sell_qty * fast.sell_avg / d("0.9990") * d("0.999"));
        let need = own * (d("0.9990") - d("0.9980") - d("0.0000001") * (group + own));
        let swap = cost(&fast, CostKind::SwapDex);
        println!("@@ ровный пул с округлением вверх: {swap}, от руки {need}");
        assert!((swap - need).abs() < d("0.001"), "{swap}, а не {need}");
    });
}
