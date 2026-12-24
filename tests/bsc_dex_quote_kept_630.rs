//! Файл: tests/bsc_dex_quote_kept_630.rs
//! Что делает: решение 630 — узел отвечает медленнее срока расчёта (profit.calc_timeout_ms), монета новая (decimals и
//! цены газа в памяти нет). НАСТОЯЩАЯ котировка (Quoting::quote) под сроком: первые расчёты брошены, но начатые ими
//! чтения доходят до общего кэша (node/kept_read.rs), и расчёт, наконец, укладывается в срок. Каждое такое чтение ушло к
//! узлу ОДИН раз, сколько бы расчётов его ни ждало. Без этого каждый расчёт начинал бы первое чтение заново и монета не
//! посчиталась бы никогда.
//! Кошелька в окружении нет: доведённый до конца расчёт упирается в него уже после всех чтений — проверяется, что он
//! кончился в срок и память полна, а не сама цена (она — tests/bsc_dex_quote_nested_630.rs).
//! Места счёта — общий статик процесса: отдельный бинарник. Проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::quote, arb::gateway::cpu_budget, tests/{route_common, kept_630_common}.

mod kept_630_common;
mod route_common;

use std::time::Duration;

use alloy_primitives::U256;
use rust_decimal::Decimal;

use arb::core::types::Side;
use arb::gateway::cpu_budget;

use kept_630_common::{GAS, cake, scene};
use route_common::{BTCB, CAKE, USDT, WBNB};

/// Срок расчёта и ответ узла: узел втрое медленнее.
const CALC: Duration = Duration::from_secs(1);
const NODE: Duration = Duration::from_secs(3);
/// Расчётов подряд: чтений до счёта пять (четыре decimals и газ), каждое — до четырёх сроков; запас вдвое.
const TRIES: usize = 40;

/// Расчёты подряд, пока один не уложится в срок. Паника — тест.
async fn new_coin_gets_counted() {
    let (q, node) = scene(Some(NODE)).await;
    let mut dropped = 0;
    let mut done = None;
    for _ in 0..TRIES {
        match tokio::time::timeout(CALC, q.quote(&cake(), Side::Buy, Decimal::from(5_000))).await {
            Ok(out) => {
                done = Some(out);
                break;
            }
            Err(_) => dropped += 1,
        }
    }
    let asked = node.asked();
    let out = done.unwrap_or_else(|| panic!("монета не посчиталась за {TRIES} расчётов: {asked:?}"));
    assert!(dropped > 0, "узел не был медленнее срока: {out:?}");
    for t in [CAKE, USDT, WBNB, BTCB] {
        assert_eq!(q.tokens.decimals_known(t), Some(18), "decimals {t} не дошли до памяти: {out:?}");
        let what = format!("decimals {t:#x}");
        assert_eq!(asked.iter().filter(|a| **a == what).count(), 1, "{what}: {asked:?}");
    }
    assert_eq!(q.gas.known(), Some((100, U256::from(GAS))), "цена газа не дошла до памяти: {out:?}");
    assert_eq!(asked.iter().filter(|a| *a == "eth_gasPrice").count(), 1, "{asked:?}");
    assert_eq!(cpu_budget::used(), 0, "место счёта не отдано");
}

/// Свой рантайм, закрытый без ожидания потоков счёта: повисший счёт — упавший тест, а не повисший прогон.
#[test]
fn slow_node_new_coin_is_counted_with_one_read_each() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let done = rt.block_on(async { tokio::spawn(new_coin_gets_counted()).await });
    rt.shutdown_background();
    done.expect("медленный узел");
}
