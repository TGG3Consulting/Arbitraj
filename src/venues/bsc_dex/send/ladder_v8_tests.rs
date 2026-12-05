//! Тесты решения 497 (R1, spec-Q-v12 §2.1.3) — финальный срок лестницы, на выводе расчётов спецификации (разрешено как
//! данные теста: scripts/*.out): tests/data/bsc_queue_incident_2026-12-04/ladder_v8.out.txt (копия
//! scripts/v8q/ladder_v8.out: таблица сроков New / Resend / FinalCancel для шести случаев) и final_term.out.txt (копия
//! scripts/v8q/final_term.out: записанные времена шагов трекера 5497 и 7851 — ни один записанный шаг не финальный).

use std::str::FromStr;

use super::*;

const TABLE: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/ladder_v8.out.txt");
const TERMS: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/final_term.out.txt");

/// gwei (строка) → wei. Ошибок нет: неверная строка — паника теста.
fn wei(g: &str) -> U256 {
    let d = Decimal::from_str(g).unwrap() * Decimal::from(1_000_000_000u64);
    U256::from(rust_decimal::prelude::ToPrimitive::to_u128(&d.trunc()).unwrap())
}

/// wei → gwei с 9 знаками, как в таблице.
fn gwei(w: U256) -> String {
    let d = Decimal::from_i128_with_scale(w.to::<u128>() as i128, 9);
    format!("{d:.9}")
}

/// Значение после метки в заголовке («cap 15.0» → «15.0»).
fn after<'a>(head: &'a str, key: &str) -> &'a str {
    head.split(&format!(" {key} "))
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
}

#[test]
fn recorded_table_final_cancel_once_then_resend() {
    let mut cases = 0;
    for block in TABLE.split("== ").filter(|b| b.contains("сроков")) {
        let head = block.lines().next().unwrap();
        let cap = after(head, "cap");
        let k: u64 = after(head, "k").parse().unwrap();
        let b = Decimal::from_str(after(head, "b")).unwrap();
        let n: u64 = after(head, "сроков").parse().unwrap();
        let mut top = wei(after(head, "исходная"));
        let ladder = (cap != "None").then(|| Ladder {
            cap_wei: wei(cap),
            bump_pct: b,
            steps: k,
        });
        // Без потолка — граница send.cancel_max_gas_gwei из заголовка («граница 1 gwei»).
        let old_cap = if cap == "None" { wei("1") } else { U256::MAX };
        let (mut signed, mut done) = (false, false);
        let rows: Vec<&str> = block.lines().filter(|l| l.starts_with("срок ")).collect();
        assert_eq!(rows.len() as u64, n, "{head}");
        for (i, row) in rows.iter().enumerate() {
            let i = i as u64 + 1;
            let need = need_of(top, b, U256::ZERO).unwrap();
            let got = match cancel_step(ladder.as_ref(), old_cap, k, i, need, signed, i == n, done)
            {
                CancelStep::New(p) => {
                    top = top.max(p);
                    signed = true;
                    format!("New {}", gwei(p))
                }
                CancelStep::Final(p) => {
                    top = top.max(p);
                    (signed, done) = (true, true);
                    format!("FinalCancel {}", gwei(p))
                }
                CancelStep::Resend => "Resend".into(),
                CancelStep::Stop => "Stop".into(),
            };
            assert_eq!(row.split(": ").nth(1).unwrap(), got, "{head}, срок {i}");
        }
        cases += 1;
    }
    assert_eq!(cases, 6);
}

/// Секунды от полуночи по «ЧЧ:ММ:СС.ммм».
fn secs(t: &str) -> f64 {
    let p: Vec<f64> = t.split(':').map(|x| x.parse().unwrap()).collect();
    p[0] * 3600.0 + p[1] * 60.0 + p[2]
}

#[test]
fn recorded_tracker_steps_are_not_final() {
    let mut checked = 0;
    for block in TERMS.split("== ").filter(|b| b.contains("старт")) {
        let head = block.lines().next().unwrap();
        let start = secs(after(head, "старт"));
        let max: f64 = after(head, "предел").parse().unwrap();
        let mut prev = None;
        for l in block.lines().filter(|l| l.trim_start().starts_with("шаг ")) {
            let rest = l.trim_start().strip_prefix("шаг ").unwrap();
            let t = secs(&rest.split(':').take(3).collect::<Vec<_>>().join(":"));
            let want = l.contains("финальный=True");
            assert_eq!(final_term(start, prev, t, max), want, "{head}: {l}");
            prev = Some(t);
            checked += 1;
        }
    }
    assert!(checked >= 9);
}
