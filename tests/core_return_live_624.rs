//! Файл: tests/core_return_live_624.rs
//! Что делает: решение 624, живой случай (бот 8792, 19–23.12.2026): 31 возврат USDT завис «идёт», в записи только «вывод принят»
//! без ID и хеша; txId в истории MEXC — с хвостом «:N»; квитанции — все 31 дошли на кошелёк бота, сумма — вывод без комиссии.
//! После запуска: 31 «вернулись», каждому — приход его хеша, нового вывода нет, кнопки «Перегнать» нет, извещение одно.
//! Номера сделок и начала с концами хешей — из ответа сервера 24.12.2026; скрытые в нём знаки хешей (нули), суммы и числа хвоста —
//! параметр теста. Площадки — BingX → DEX записи (tests/replay_587_common) со строками истории MEXC, их разбирает код адаптера MEXC.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, arb::venues::mexc, tests/return_624_common.

mod receipts_common;
mod replay_587_common;
mod return_624_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::manual_cash::usdt_records;
use replay_587_common::{Seek, Tape};
use return_624_common::{before_sums, credited, ended, mexc_row, nothing_sent, notified, tape, up};
use rust_decimal::Decimal;
use sold_587_common::base::entries;
use sold_587_common::{d, wait_deal};

/// Сделка, начало и конец хеша её вывода.
const STUCK: [(&str, &str, &str); 31] = [
    ("20261219154313416GNO", "a82ee21d", "3b3f"),
    ("20261220085725539GROK", "cba8541b", "b251"),
    ("20261220130949558LINK", "c1c39683", "82f0"),
    ("20261220133759000VR", "ca762304", "69e6"),
    ("20261220151103353OVR", "170f2664", "d75c"),
    ("20261220194159680XRD", "0c5ebad9", "8825"),
    ("20261220213802319POLS", "442cf819", "fea8"),
    ("20261220225713326PHA", "6ccbc44d", "7b09"),
    ("20261220232142776PHA", "a82b67e3", "dedb"),
    ("20261221000513327PHA", "564d9f58", "decb"),
    ("20261221032137547KEKIUS", "c38028ea", "275c"),
    ("20261221034509207KEKIUS", "26d3e8c4", "c635"),
    ("20261221102052703MANYU", "f9f4143e", "629a"),
    ("20261221121127069KCS", "f9b7d299", "9ecb"),
    ("20261221132941104OMI", "924001bb", "ee2d"),
    ("20261221153105370STORJ", "d346bba1", "deae"),
    ("20261221214403376DMTR", "ea37b05c", "40ce"),
    ("20261222001629492FOLD", "a2c3245b", "b369"),
    ("20261222092901590OVR", "266a7a7f", "a7c3"),
    ("20261222152946497PHA", "34b9f1fe", "7b7d"),
    ("20261222221821000RIVER", "8834ec31", "9ac9"),
    ("20261223072244915VR", "5ebd3ee8", "6d28"),
    ("20261223091212620DIA", "0c28d678", "7cb3"),
    ("20261223093554204DIA", "f908f98f", "4e1d"),
    ("20261223130751091OVR", "2413a57e", "4b1a"),
    ("20261223150105336VOW", "6f175f79", "1965"),
    ("20261223152342097VOW", "5b84ba84", "1705"),
    ("20261223155549529VOW", "327db4a3", "ca54"),
    ("20261223181127170COINDEPO", "f9e6a13a", "e0c9"),
    ("20261223185524888KATA", "fe079bb8", "fa94"),
    ("20261223195152853COINDEPO", "acfcc836", "1a0f"),
];

/// Сумма вывода сделки n: у каждой своя.
fn sum(n: usize) -> Decimal {
    d("40.07") + Decimal::from(n)
}

fn hash((_, head, tail): (&str, &str, &str)) -> String {
    format!("0x{head}{}{tail}", "0".repeat(64 - head.len() - tail.len()))
}

#[tokio::test]
async fn all_stuck_returns_close_themselves_with_one_notice() {
    let list: Vec<_> = STUCK.iter().enumerate().map(|(n, x)| (x.0, sum(n))).collect();
    let path = before_sums("r624live", &list, false).await;
    let row = |(n, x): (usize, &(&str, &str, &str))| mexc_row(&format!("{}u", x.0), sum(n), &hash(*x), [":1", ":2", ":4"][n % 3]);
    let sender = Seek { rows: STUCK.iter().enumerate().map(row).collect(), ..Default::default() };
    let events = STUCK.iter().enumerate().map(|(n, x)| (hash(*x), sum(n) - Decimal::ONE)).collect();
    let wallet = Seek { events, ..Default::default() };
    let (core, j, cex, dex) =
        up(&path, 60, (Tape { seek: sender, ..tape("") }, Tape { seek: wallet, moved: None, ..tape("") })).await;
    for (n, (id, ..)) in STUCK.iter().enumerate() {
        let x = wait_deal(&core, id, ended).await;
        assert_eq!(credited(&x), sum(n) - Decimal::ONE, "{id}: приход своего хеша");
        assert!(usdt_records(&core, &x).is_empty(), "{id}: кнопки «Перегнать» нет");
        assert!(x.usdt_accepted.is_empty() && x.usdt_doubt.is_empty());
        assert_eq!(x.return_cost_usd, Some(Decimal::ONE), "{id}: комиссия MEXC — в итоге сделки");
    }
    nothing_sent([&cex, &dex]);
    assert_eq!(notified(&j, "USDT перегнаны", 1).await, 1, "одна сводка");
    assert_eq!(notified(&j, "Выручка не вернулась", 0).await, 0, "тревог нет");
    assert!(entries(&j, "core.usdt_not_returned", "").await.is_empty());
    // Второй запуск: всё закрыто, повторно ничего не засчитывается и не сообщается.
    drop(core);
    let (core, j, cex, dex) = up(&path, 60, (tape(""), tape(""))).await;
    let done = |id: &str| matches!(sold_587_common::deal(&core, id).usdt_return, Some(UsdtReturn::Done { .. }));
    assert!(STUCK.iter().all(|x| done(x.0)));
    assert_eq!(notified(&j, "USDT перегнаны", 1).await, 1);
    nothing_sent([&cex, &dex]);
}
