//! Файл: tests/v7_records_617.rs
//! Что проверяет: решение 617 — записи Balancer V3 и Infinity на Base (вшиты) и пулов с крючком (не вшиваются) по правилам сборки:
//! - исполнитель v7 / v6 на историческом блоке до паузы пулов Balancer V3 (tests/data/executor_{v7,v6}_*_live_2026-*, live_rule.rs
//!   judge): какие классы запись приняла бы — ровно перечисленные;
//! - пулы V4 / Infinity с крючком (executor_v7_hooks_*): класс «с крючком» правило не принимает, сколько бы пулов ни прошло
//!   (пул берётся фактом пробы — exec/executor/pool_gate.rs decide);
//! - Universal Router PancakeSwap Infinity на Base (v4_native_ur_base_infinity_2026-12-24): принят только infinity_cl.
//!
//! От чего зависит: exec/executor/{code, code_v7, live_record, live_rule}.rs, pools/v4_native_ur.rs. Сети нет.

use arb::venues::bsc_dex::exec::executor::code::{self, Version};
use arb::venues::bsc_dex::exec::executor::live_rule::{Hook, judge};
use arb::venues::bsc_dex::exec::executor::{code_v7, live_record};
use arb::venues::bsc_dex::pools::v4_native_ur;

fn text(path: &str) -> String {
    std::fs::read_to_string(format!("tests/data/{path}")).expect(path)
}

/// Запись: папка, версия исполнителя, сеть, принятые классы.
type Row<'a> = (&'a str, Version, u64, &'a [(u8, Hook)]);

/// Принятые записью классы и число доказанных пулов классов «с крючком».
fn accepted(dir: &str, v: Version, chain: u64) -> (Vec<(u8, Hook)>, usize) {
    let (readme, summary) = (text(&format!("{dir}/README.md")), text(&format!("{dir}/summary.json")));
    assert_eq!(live_record::chain_in(&readme, &summary), Ok(chain), "{dir}");
    if v == Version::V7 {
        assert!(code_v7::bound(&readme), "{dir}: запись о другой сборке");
    }
    let list = judge(&readme, &summary, &text(&format!("{dir}/hooks_reject.json")), code::runtime_sha256_of(v)).expect(dir);
    let hooked = list.iter().filter(|x| x.class.hook == Hook::With).map(|x| x.proven).sum();
    (list.iter().filter(|x| x.accepted).map(|x| (x.class.kind, x.class.hook)).collect(), hooked)
}

#[test]
fn historical_blocks_prove_balancer_v3() {
    use Hook::{Native, Without};
    let v4 = [(19, Without), (23, Without)];
    let v4_native = [(19, Without), (23, Without), (19, Native)];
    let base = [
        (19, Without),
        (20, Without),
        (21, Without),
        (23, Without),
        (19, Native),
        (20, Native),
        (21, Native),
    ];
    let want: [Row; 4] = [
        ("executor_v7_base_live_2026-12-01", Version::V7, 8453, &base),
        ("executor_v7_ethereum_live_2026-11-05", Version::V7, 1, &v4_native),
        ("executor_v7_arbitrum_live_2026-12-01", Version::V7, 42161, &v4_native),
        ("executor_v6_arbitrum_live_2026-12-01", Version::V6, 42161, &v4),
    ];
    for (dir, v, chain, classes) in want {
        assert_eq!(accepted(dir, v, chain).0, classes, "{dir}");
    }
}

#[test]
fn hooked_pools_pass_but_the_class_stays_closed() {
    for (net, chain, proven) in [("ethereum", 1, 4), ("base", 8453, 7), ("arbitrum", 42161, 3), ("bsc", 56, 14)] {
        let (list, hooked) = accepted(&format!("executor_v7_hooks_{net}_live_2026-12-24"), Version::V7, chain);
        assert_eq!((list.len(), hooked), (0, proven), "{net}");
    }
}

#[test]
fn infinity_router_on_base_proves_only_cl() {
    let dir = "v4_native_ur_base_infinity_2026-12-24";
    let a = v4_native_ur::judge(&text(&format!("{dir}/README.md")), &text(&format!("{dir}/summary.json"))).expect(dir);
    assert_eq!((a.chain, a.families), (8453, vec!["infinity_cl"]));
}
