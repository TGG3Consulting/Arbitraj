//! Файл: venues/bsc_dex/send/ladder_tests.rs
//! Что делает: тесты лестницы цены отмены (send/ladder.rs) на записанных данных — моков нет:
//! - tests/data/bsc_queue_incident_2026-12-04/f5_ladder.out.txt, раздел 3 — расчёт финального аудита F-5 (ступени сверху
//!   вниз с округлением вниз): функции обязаны дать его построчно;
//! - channels.txt и txs.jsonl той же папки — записанные цены газа транзакции 0x497b7b94… (nonce 5496) и трёх её отмен:
//!   без потолка функции обязаны дать ровно их (цены как до релиза);
//! - send_settings.json — значения send.* площадки bsc_dex и минимумы каналов на момент инцидента.
//!
//! Кто вызывает: cargo test (модуль tests файла send/ladder.rs).
//! От чего зависит: send/ladder.rs, serde_json, rust_decimal.

use std::str::FromStr;

use super::*;

const TABLE: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/f5_ladder.out.txt");
const SETTINGS: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/send_settings.json");
const CHANNELS: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/channels.txt");
const TXS: &str = include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/txs.jsonl");

/// Живые настройки инцидента: (надбавка %, число отмен, send.cancel_max_gas_gwei в wei, минимум каналов BSC в wei).
fn live() -> (Decimal, u64, U256, U256) {
    let rows: Vec<serde_json::Value> = serde_json::from_str(SETTINGS).unwrap();
    let val = |name: &str| {
        let r = rows
            .iter()
            .find(|r| r["name"] == name && r["scope"] == "venue:bsc_dex")
            .unwrap();
        r["value"].as_str().unwrap().trim_matches('"').to_string()
    };
    let floor = rows
        .iter()
        .filter(|r| {
            r["name"] == "channel.min_gas_price_gwei" && r["scope"] != "channel:base_public"
        })
        .map(|r| wei(r["value"].as_str().unwrap().trim_matches('"')))
        .max()
        .unwrap();
    (
        Decimal::from_str(&val("send.cancel_gas_bump_pct")).unwrap(),
        val("send.cancel_max_attempts").parse().unwrap(),
        wei(&val("send.cancel_max_gas_gwei")),
        floor,
    )
}

/// gwei (текст) → wei.
fn wei(gwei: &str) -> U256 {
    let d = Decimal::from_str(gwei.trim()).unwrap() * Decimal::from(1_000_000_000u64);
    U256::from(
        u128::try_from(d.normalize().mantissa()).unwrap() / 10u128.pow(d.normalize().scale()),
    )
}

/// wei → gwei текстом, как печатает скрипт аудита (до 9 знаков, без хвостовых нулей).
fn gwei(v: U256) -> String {
    let s = format!(
        "{:.9}",
        Decimal::from(u128::try_from(v).unwrap()) / Decimal::from(1_000_000_000u64)
    );
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Цепочка отмен: исходная цена → n решений, текстом, как в таблице аудита («повтор X» — повторная подача).
fn chain(
    l: Option<&Ladder>,
    old_cap: U256,
    steps: u64,
    bump: Decimal,
    floor: U256,
    orig: U256,
    n: u64,
) -> Vec<String> {
    let (mut prev, mut last) = (orig, None);
    let mut out = vec![];
    for i in 1..=n {
        let need = need_of(prev, bump, floor).unwrap();
        match cancel_step(l, old_cap, steps, i, need, last.is_some(), false, false) {
            CancelStep::New(p) => {
                prev = prev.max(p);
                last = Some(p);
                out.push(gwei(p));
            }
            CancelStep::Resend => out.push(format!("повтор {}", gwei(last.unwrap()))),
            CancelStep::Stop => {
                out.push("стоп".into());
                break;
            }
            CancelStep::Final(_) => unreachable!("финальный срок в этом расчёте не задаётся"),
        }
    }
    out
}

/// Раздел 3 расчёта аудита: ступени и все цепочки отмен трёх потолков — построчно.
#[test]
fn audit_table_section_3_line_by_line() {
    let (bump, steps, old_cap, floor) = live();
    let part = TABLE.split("3. Вариант правки").nth(1).unwrap();
    let mut ladder = None;
    let (mut caps, mut chains) = (0, 0);
    for line in part.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("потолок ") {
            let (cap, list) = rest.split_once(": ступени ").unwrap();
            let l = Ladder {
                cap_wei: wei(cap),
                bump_pct: bump,
                steps,
            };
            let got: Vec<String> = (1..=steps)
                .map(|i| gwei(ladder_step(&l, i).unwrap()))
                .collect();
            assert_eq!(got.join(" / "), list, "ступени потолка {cap}");
            ladder = Some(l);
            caps += 1;
        } else if let Some(rest) = line.strip_prefix("исходная ") {
            let (head, want) = rest.split_once(" -> ").unwrap();
            let orig = wei(head.rsplit_once(" = ").unwrap().1);
            let got = chain(ladder.as_ref(), old_cap, steps, bump, floor, orig, 6);
            assert_eq!(got.join(" | "), want, "цепочка «{head}»");
            chains += 1;
        }
    }
    assert_eq!((caps, chains), (3, 15));
}

/// Повторная продажа выхода: ступень 0 — обычная цена; дальше не выше предпоследней ступени, и при завышенном счёте.
#[test]
fn exit_price_stops_below_top_step() {
    let (bump, steps, _, floor) = live();
    let l = Ladder {
        cap_wei: wei("15"),
        bump_pct: bump,
        steps,
    };
    let now = floor;
    assert_eq!(exit_price(&l, 0, now, floor), now);
    assert_eq!(gwei(exit_price(&l, 1, now, floor)), "11.957908162");
    assert_eq!(gwei(exit_price(&l, 2, now, floor)), "13.392857142");
    assert_eq!(gwei(exit_price(&l, 7, now, floor)), "13.392857142");
    // Обычная цена сети выше ступени — берётся она.
    assert_eq!(exit_price(&l, 1, wei("20"), floor), wei("20"));
}

/// Записанная цепочка nonce 5496: исходная 0x497b7b94… и три отмены — без потолка функции дают ровно записанные цены,
/// четвёртая — повторная подача (остановки по числу отмен нет).
#[test]
fn recorded_nonce_5496_prices_without_cap() {
    let (bump, steps, old_cap, floor) = live();
    let tx = TXS
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|r| r["hash"].as_str().unwrap().starts_with("0x497b7b94"))
        .unwrap();
    let orig = U256::from(tx["tx"]["gasPrice_wei"].as_u64().unwrap());
    let recorded: Vec<String> = CHANNELS
        .lines()
        .filter(|l| l.contains("send.tx_not_included") && l.contains("(nonce 5496, "))
        .map(|l| {
            let w = l
                .rsplit_once("(nonce 5496, ")
                .unwrap()
                .1
                .trim_end_matches(" wei)");
            gwei(U256::from_str(w).unwrap())
        })
        .collect();
    assert_eq!(recorded.len(), 3);
    let got = chain(None, old_cap, steps, bump, floor, orig, 4);
    assert_eq!(got[..3], recorded[..]);
    assert_eq!(got[3], format!("повтор {}", recorded[2]));
}

/// Потолок не задан, цена следующей отмены выше send.cancel_max_gas_gwei — остановка, как до релиза.
#[test]
fn without_cap_stops_at_old_limit() {
    let (bump, steps, old_cap, floor) = live();
    let got = chain(None, old_cap, steps, bump, floor, wei("0.95"), 2);
    assert_eq!(got, vec!["стоп".to_string()]);
}

/// К2: все отмены ступеней не были подписаны — следующая попытка не «повтор» (подписанной отмены нет), а новая отмена.
#[test]
fn no_signed_cancel_never_resends() {
    let (bump, steps, old_cap, floor) = live();
    let l = Ladder {
        cap_wei: wei("15"),
        bump_pct: bump,
        steps,
    };
    let need = need_of(floor, bump, floor).unwrap();
    assert_eq!(
        cancel_step(
            Some(&l),
            old_cap,
            steps,
            steps + 1,
            need,
            false,
            false,
            false
        ),
        CancelStep::New(wei("15"))
    );
    assert_eq!(
        cancel_step(None, old_cap, steps, steps + 1, need, false, false, false),
        CancelStep::New(need)
    );
    assert_eq!(
        cancel_step(None, old_cap, steps, steps + 1, need, true, false, false),
        CancelStep::Resend
    );
}

/// Аудит кода (Б1): решение шага отмены на ВСЕХ записанных цепочках инцидента (журнал send.tx_not_included: nonce
/// 5473, 5497 — кошелёк BingX, 7851 — MEXC, 5496 — вошла исходная, и остальные). Без потолка от записанной цены
/// отмены № 1 функция даёт ровно записанные цены отмен № 2 и № 3; следующий шаг — повторная подача той же отмены, а
/// не остановка очереди «отмен уже 3» (так кончились эти цепочки в записи). Ответов узла и каналов на платную отмену
/// в записях нет — шаг с потолком на живых ответах не проверяется.
#[test]
fn every_recorded_cancel_chain_without_cap() {
    let (bump, steps, old_cap, floor) = live();
    let mut chains: std::collections::BTreeMap<(String, String), Vec<U256>> = Default::default();
    for l in CHANNELS
        .lines()
        .filter(|l| l.contains("send.tx_not_included") && l.contains("— отмена "))
    {
        let orig = l
            .split("| ")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap()
            .to_string();
        let tail = l.rsplit_once("(nonce ").unwrap().1;
        let (nonce, price) = tail.trim_end_matches(" wei)").split_once(", ").unwrap();
        let price = U256::from_str(price).unwrap();
        chains
            .entry((nonce.to_string(), orig))
            .or_default()
            .push(price);
    }
    for nonce in ["5473", "5497", "7851", "5496"] {
        assert!(
            chains.keys().any(|(n, _)| n == nonce),
            "в записи нет цепочки nonce {nonce}"
        );
    }
    let mut checked = 0;
    for ((nonce, _), prices) in &chains {
        let (mut prev, mut last) = (prices[0], Some(prices[0]));
        for (i, want) in prices.iter().enumerate().skip(1) {
            let need = need_of(prev, bump, floor).unwrap();
            let step = cancel_step(
                None,
                old_cap,
                steps,
                i as u64 + 1,
                need,
                last.is_some(),
                false,
                false,
            );
            assert_eq!(
                step,
                CancelStep::New(*want),
                "nonce {nonce}, отмена № {}",
                i + 1
            );
            (prev, last) = (*want, Some(*want));
            checked += 1;
        }
        let need = need_of(prev, bump, floor).unwrap();
        let after = cancel_step(
            None,
            old_cap,
            steps,
            prices.len() as u64 + 1,
            need,
            true,
            false,
            false,
        );
        if prices.len() as u64 >= steps {
            assert_eq!(
                after,
                CancelStep::Resend,
                "nonce {nonce}: после лимита — повтор, не остановка"
            );
        }
    }
    assert!(checked >= 8, "проверено переходов: {checked}");
}
