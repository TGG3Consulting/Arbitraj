//! Файл: tests/exit_sale_614.rs
//! Что делает: решение 614 — налог продажи по остаткам кошелька и пула из той же симуляции (exec/exit_tax.rs), исполнитель. Полный
//! путь пере-замера на записи узла (tests/data/exit_sale_614): по пулу на вид шага, Uniswap V4 и Infinity у v5–v7, SMARS и
//! PIG с настоящим налогом, пулы с крючком, который может менять дельты. Затем — расчёт на числах М13–М15: монета пишет полную
//! сумму, а зачисляет меньше; лишний Transfer; сбор сверху; монета в пул ещё от кого-то или из пула; остаток не читается.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec, tests/{exit_sale_common, exit_core_common, exit_replay_common}. Моков нет.

mod buy_bound_common;
mod exit_core_common;
mod exit_replay_common;
mod exit_sale_common;
mod route_common;

use alloy::sol_types::SolValue;
use alloy_primitives::{Address, B256, U256, hex, keccak256};
use arb::core::types::Remeasure;
use arb::gateway::sell_probe::{Bound, strip};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::exec::exit_tax::Reads;
use buy_bound_common::d;
use exit_core_common::{decide, sale};
use exit_replay_common::net;
use exit_sale_common::{rows, run, run_as};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const OTHER: Address = Address::repeat_byte(9);

#[tokio::test]
async fn every_recorded_kind_is_measured_on_the_whole_path() {
    let all = rows();
    assert_eq!(all.len(), 25);
    for (i, row) in all.iter().enumerate() {
        let name = row["case"].as_str().unwrap();
        // Налог модели и настоящий: SMARS, PIG (живые случаи решений 247, 248); у остальных монет налога нет.
        let taxed = [("SMARS", "7.6687", "8.8266"), ("PIG", "4.0003", "4.4971")];
        let taxed = taxed.into_iter().find(|(coin, ..)| name.starts_with(coin));
        let model = taxed.map_or(Decimal::ZERO, |(_, model, _)| d(model));
        let (mut n, e) = run(row, OTHER, model).await;
        assert!(e.message.contains("пере-замер: модель"), "{name}: {}", e.message);
        let g = n.gap().unwrap_or_else(|| panic!("{name}: замер не ушёл ядру"));
        let tax = g.tax.as_ref().map(|t| t.real_pct.round_dp(4));
        let want = match taxed {
            Some((.., real)) => Some(d(real)),
            None if name.starts_with("крючок") => None,
            None => Some(Decimal::ZERO),
        };
        assert_eq!(tax, want, "{name}");
        // Ядро: скрытый налог закрывает, движение цены на 5 % — нет, не измерен — как в 248.
        if want != Some(Decimal::ZERO) || ["Liquidity Book", "Aero"].iter().any(|k| name.contains(k)) {
            let note = decide(&format!("sale-{i}"), "0.5", g).await.unwrap_or_default();
            let head = match want {
                None => "Авто (решение 248)",
                Some(t) if t.is_zero() => "",
                Some(_) => "Авто (решение 609)",
            };
            assert_eq!(note.is_empty(), head.is_empty(), "{name}: {note}");
            assert!(note.starts_with(head), "{name}: {note}");
        }
    }
}

/// Решение 770: кнопка по показанной цене, весь путь пере-замера исполнителя (probe). Вышло R ≈ 10, допуск 0,5 %: новый minOut — R × 0,995, как всегда; согласились на 0,998 R — не ниже них; согласие ниже
/// R × 0,995 ничего не меняет. Граница меньше согласия — отказ, и в нём метка: сама граница (проба, а при налоге сети 10 % — меньше неё: модель R / 0,95 без налога × 0,9) и модель. Без согласия метки нет.
/// Второе нажатие — по цене от границы, на 1 % ниже, — продаёт; по цене от пробы при том же налоге — снова отказ.
#[tokio::test]
async fn new_minimum_is_not_below_the_agreed_price() {
    type Terms = Box<dyn Fn(Decimal) -> Remeasure>;
    fn terms(floor: Decimal, least: Option<Decimal>, tax: Option<Decimal>) -> Remeasure {
        Remeasure { floor, tax_seen_pct: tax, any_executor: false, limit: least, shown: least.is_some() }
    }
    /// Согласие на долю `k` от вышедшего при налоге сети `tax`.
    fn agreed(k: &'static str, tax: Option<&'static str>) -> Terms {
        Box::new(move |r| terms(r * d(k), Some(r * d(k)), tax.map(d)))
    }
    for case in ["вид 3, Solidly (THENA)", "вид 5, DODO"] {
        let row = rows().into_iter().find(|r| r["case"] == case).unwrap();
        let real = arb::venues::bsc_dex::num::to_decimal(row["received"].as_str().unwrap().parse().unwrap(), 18).unwrap();
        assert!(real > Decimal::ONE, "доли сравнивают на заметной сумме: {real}");
        let near = |x: Decimal, want: &str| (x / real - d(want)).abs() < d("0.000001");
        let all: [(Terms, &str); 4] = [
            (Box::new(|_| terms(Decimal::ZERO, None, None)), "0.995"),
            (agreed("0.998", None), "0.998"),
            (agreed("0.9", None), "0.995"),
            // Второе нажатие при налоге: граница 0,947368 R, согласие — на 1 % ниже неё.
            (agreed("0.937894", Some("10")), "0.942632"),
        ];
        for (f, want) in all {
            let (_, out) = run_as(&row, OTHER, Decimal::ZERO, Some(&*f)).await;
            let min = out.unwrap_or_else(|e| panic!("{case} {want}: {}", e.message));
            assert!(near(min, want), "{case}: {min} вместо {want} от {real}");
        }
        let refusals: [(Terms, Option<&str>); 4] = [
            (agreed("1.001", None), Some("1")),
            (agreed("1", Some("10")), Some("0.947368")),
            // Согласие от пробы, на 1 % ниже неё: налог сети его не даёт.
            (agreed("0.99", Some("10")), Some("0.947368")),
            (Box::new(|r| terms(r * d("1.001"), None, None)), None),
        ];
        for (f, want) in refusals {
            let (_, out) = run_as(&row, OTHER, Decimal::ZERO, Some(&*f)).await;
            let e = out.unwrap_err().message;
            assert!(e.contains("повтор не сделан"), "{e}");
            let fact = Bound::parse(&e);
            assert_eq!(fact.is_some(), want.is_some(), "{e}");
            if let (Some(fact), Some(want)) = (fact, want) {
                assert!(near(fact.bound, want) && near(fact.model, "1.052632"), "{want}: {e}");
            }
            assert!(!strip(&e).contains("граница 770") && strip(&e).contains("повтор не сделан"), "{e}");
        }
    }
}

/// Transfer монеты в событиях пробы.
fn transfer(coin: Address, from: Address, to: Address, value: u64) -> Value {
    let topic = keccak256("Transfer(address,address,uint256)");
    let topics: [B256; 3] = [topic, from.into_word(), to.into_word()];
    json!({"address": coin, "topics": topics, "data": hex::encode_prefixed(U256::from(value).abi_encode())})
}

fn result(data: String, logs: Vec<Value>) -> CallResult {
    let v = json!({"status": "0x1", "returnData": data, "gasUsed": "0x1", "logs": logs});
    serde_json::from_value(v).unwrap()
}

/// Остатки: кошелёк, пул. None — чтение откатилось.
fn read(units: [Option<u64>; 2]) -> Vec<CallResult> {
    let one = |x: Option<u64>| x.map_or("0x".into(), |x| hex::encode_prefixed(U256::from(x).abi_encode()));
    units.into_iter().map(|x| result(one(x), vec![])).collect()
}

#[tokio::test]
async fn balances_decide_when_the_events_lie() {
    let n = net("bsc").await;
    // Вид без события V2 / V3 — Liquidity Book: монета, кошелёк, исполнитель и пул — из записи.
    let row = rows().into_iter().find(|r| r["case"].as_str().unwrap().contains("Liquidity Book"));
    let (mut call, wallet, _) = sale(&row.unwrap());
    let coin = Address::repeat_byte(5);
    (call.token_in, call.steps[0].tokenIn) = (coin, coin);
    let (pool, mut asset) = (call.steps[0].pool, n.req(None).asset);
    asset.contract = Some(coin);
    let reads = Reads::call(&n.env.ctx, &asset, &call, wallet).unwrap();
    assert_eq!(reads.calls().len(), 2);
    let paid = |v| transfer(coin, wallet, pool, v);
    let fee = |v| transfer(coin, wallet, OTHER, v);
    let out = |v| transfer(coin, pool, OTHER, v);
    let some = |a, b| [Some(a), Some(b)];
    for (what, logs, before, after, want) in [
        ("честная", vec![paid(100)], some(100, 7), some(0, 107), Some("0")),
        ("М13: пишет 100, зачисляет 95", vec![paid(100)], some(100, 7), some(0, 102), Some("5")),
        ("М14: лишний Transfer сбора", vec![paid(100), fee(5)], some(100, 7), some(0, 102), Some("5")),
        ("сбор списан сверху", vec![paid(100), fee(5)], some(105, 7), some(0, 107), Some("4.761904")),
        ("М15: взято 60, остаток у кошелька", vec![paid(60)], some(100, 7), some(40, 67), Some("0")),
        ("пул отдал комиссию протоколу", vec![paid(100), out(1)], some(100, 7), some(0, 106), None),
        ("налог снят с пула", vec![paid(100), out(5)], some(100, 7), some(0, 102), None),
        ("монета добавила в пул своё", vec![paid(100), transfer(coin, OTHER, pool, 5)], some(100, 7), some(0, 107), None),
        ("вход лежит не у пула", vec![paid(100)], some(100, 7), some(0, 7), None),
        ("с кошелька не списано", vec![paid(100)], some(100, 7), some(100, 107), None),
        ("остаток не читается", vec![paid(100)], [Some(100), None], some(0, 107), None),
    ] {
        let tax = reads.tax(&read(before), &result("0x".into(), logs), &read(after));
        assert_eq!(tax, want.map(d), "{what}");
    }
}
