//! Файл: tests/mids_750_incident.rs
//! Что проверяет: решение 750 — случай SPCXB 28.12.2026: 597 покупок USDT → MARSCOIN → SPCXB сорваны сборкой («пулы доли не образуют
//! путь через промежуточную монету»), потому что общая пара лежит в реестре как (MARSCOIN, SPCXB). На записи тех же пулов:
//! - живая сборка бота даёт ровно записанный маршрут: те же пулы, порядок и токены шагов, суммы по квотерам сети;
//! - данные обмена байт в байт те, что исполнены в eth_simulateV1 (Universal Router — одна доля, исполнитель — две), и с минимумом
//!   бота, и с минимумом, равным полученному; запись: он прошёл, на единицу выше — откат;
//! - так для SPCXB через MARSCOIN и MARSCOIN через SPCXB, покупки и продажи, при обоих видах записи пары.
//!
//! До решения 750 половина тестов красная: вид записи, при котором монета сделки — встречный токен пары.
//! Кто вызывает: cargo test. От чего зависит: tests/{mids_750_common, route_common}, exec/{live, plan, executor/call}.rs.

mod mids_750_common;
mod route_common;

use alloy_primitives::{Address, Bytes};
use serde_json::Value;

use arb::venues::bsc_dex::exec::executor::call;
use arb::venues::bsc_dex::exec::plan;
use mids_750_common::deal::{built, cell, pool_ref};
use mids_750_common::{GAS_BUY, GAS_SELL, coins, json_of, scene, units};

fn data(v: &Value) -> Bytes {
    v.as_str().unwrap().parse().unwrap()
}

fn at(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

/// Сделка записи `name` при порядке списка `spcxb_first` (mids_750_common scene) собирается ботом в исполненные данные.
async fn same_as_executed(name: &str, spcxb_first: bool) {
    let (p, c, rec) = (scene(spcxb_first).await, cell(name), json_of("pools"));
    // Запись: минимум = полученному прошёл, + 1 — откат, обмены — в пулах маршрута по порядку, на исполнителе ничего не осталось.
    assert_eq!((c["exact_status"].as_u64(), c["above_status"].as_u64()), (Some(1), Some(0)), "{name}");
    assert_eq!(c["got"], c["exact_got"], "{name}");
    let legs = c["legs"].as_array().unwrap();
    let order: Vec<&Value> = legs.iter().flat_map(|l| l["pools"].as_array().unwrap()).collect();
    assert_eq!(c["swaps"].as_array().unwrap().iter().collect::<Vec<_>>(), order, "{name}");
    assert!(c["left"].as_array().unwrap().iter().all(|x| x == "0"), "{name}");

    let (paths, mut steps) = built(&p, &c).await.unwrap_or_else(|e| panic!("{name}: {:?}: {}", e.code, e.message));
    assert_eq!(paths.len(), legs.len(), "{name}");
    let buy = c["side"] == "buy";
    for ((path, _), l) in paths.iter().zip(legs) {
        let (pools, tokens) = (l["pools"].as_array().unwrap(), l["tokens"].as_array().unwrap());
        assert_eq!(path.hops.len(), pools.len(), "{name}");
        for (i, h) in path.hops.iter().enumerate() {
            assert_eq!(h.entry.pool.reference, pool_ref(&pools[i]), "{name}: пул шага {i}");
            assert_eq!((h.token_in, h.token_out), (at(&tokens[i]), at(&tokens[i + 1])), "{name}: токены шага {i}");
            // Газ — замер той стороны пула, куда входит токен шага (в сцене стороны разные).
            assert_eq!(h.usable.gas, if h.token_in == h.entry.usdt { GAS_BUY } else { GAS_SELL }, "{name}: газ шага {i}");
            // Выход шага — по квотеру сети: у продажи на точный вход, у промежуточного шага покупки — нужный следующему.
            if !buy || i + 1 < path.hops.len() {
                assert_eq!(h.swapped.amount_out, units(&l["expected"][i]), "{name}: выход шага {i}");
            }
        }
        if buy {
            assert_eq!(path.usdt, coins(&l["amount_in"]), "{name}: вход доли по квотерам");
        }
    }
    let now = rec["timestamp"].as_u64().unwrap();
    if c["via"] == "ur" {
        let wallet = at(&rec["wallet"]);
        let base = units(&c["base"]);
        let sent = plan::build(&p.ctx, &steps[0], wallet, now, true).await.unwrap();
        assert_eq!(sent.router, "0xd9c500dff816a1da21a48a732d3498bf09dc9aeb".parse::<Address>().unwrap());
        assert_eq!(sent.data(base), data(&c["input"]), "{name}: данные с минимумом бота");
        steps[0].last_mut().unwrap().order.min_out = units(&c["got"]);
        let exact = plan::build(&p.ctx, &steps[0], wallet, now, true).await.unwrap();
        assert_eq!(exact.data(base), data(&c["input_exact"]), "{name}: данные с минимумом = полученному");
    } else {
        let mut sent = call::build(&p.ctx, &steps, at(&rec["executor"]), now).unwrap();
        assert_eq!(sent.data(), data(&c["input"]), "{name}: данные с минимумом бота");
        sent.min_out = units(&c["got"]);
        assert_eq!(sent.data(), data(&c["input_exact"]), "{name}: данные с минимумом = полученному");
    }
}

/// Тесты «сделка × порядок списка промежуточных».
macro_rules! trades {
    ($($test:ident: $name:literal, $spcxb_first:literal;)*) => {$(
        #[tokio::test]
        async fn $test() {
            same_as_executed($name, $spcxb_first).await;
        }
    )*};
}

trades! {
    // Случай 28.12.2026: SPCXB в списке промежуточных раньше MARSCOIN.
    incident_buy_one_share: "покупка, одна доля", true;
    incident_sell_one_share: "продажа, одна доля", true;
    incident_buy_two_shares: "покупка, две доли", true;
    incident_sell_two_shares: "продажа, две доли", true;
    // Обратное направление при обратном порядке списка — тот же дефект.
    reverse_buy_mars_through_spcxb: "покупка MARSCOIN через SPCXB", false;
    reverse_sell_mars_through_spcxb: "продажа MARSCOIN через SPCXB", false;
    // Монета сделки — монета записи: собиралось и раньше, данные те же.
    straight_buy_one_share: "покупка, одна доля", false;
    straight_sell_one_share: "продажа, одна доля", false;
    straight_buy_two_shares: "покупка, две доли", false;
    straight_sell_two_shares: "продажа, две доли", false;
    straight_buy_mars_through_spcxb: "покупка MARSCOIN через SPCXB", true;
    straight_sell_mars_through_spcxb: "продажа MARSCOIN через SPCXB", true;
}
