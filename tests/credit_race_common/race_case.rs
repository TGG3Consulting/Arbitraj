//! Файл: tests/credit_race_common/race_case.rs
//! Что делает: прогон одной гонки решения 516 (core/transfer_race.rs race) на выгрузке 11.12.2026: ядро с настройками дня,
//! ожидания перевода, Replay-отправитель (записанный ответ по сигналу), событие прихода из записанной квитанции.
//! Кто вызывает: tests/core_credit_race.rs, tests/core_credit_race_units.rs (через mod.rs).
use super::*;
use arb::core::credit_event;
use arb::core::settlement_unit::UnitRatio;
use arb::core::transfer_race::{Proof, Race, race};
use chrono::Duration;
use futures_util::poll;

pub const QNTB1: &str = "w99945648220261211143055128QNTB";
pub const QNTB2: &str = "w99946028720261211143058895QNTB";

/// Условия одной гонки: сделка из квитанции `prefix`, событие прихода с хешем квитанции `event`; `tickets` — ожиданий той
/// же суммы; `release` — выдать записанный ответ `rec` после события; `units` — снимок единиц при выводе; `indexed` —
/// адресное зачисление (квитанция получателя); `wakes` — сколько ещё пробуждений после события.
pub struct Case {
    pub name: &'static str,
    pub prefix: &'static str,
    pub event: &'static str,
    pub tickets: usize,
    pub release: bool,
    pub rec: serde_json::Value,
    pub units: Option<UnitRatio>,
    pub indexed: bool,
    pub wakes: usize,
}

impl Case {
    pub fn new(name: &'static str, prefix: &'static str, rec: serde_json::Value) -> Self {
        Self {
            name,
            prefix,
            event: prefix,
            tickets: 1,
            release: false,
            rec,
            units: None,
            indexed: false,
            wakes: 0,
        }
    }
}

/// Прогон гонки. Возвращает: итог, число ушедших к Binance запросов, число проверок квитанции.
pub async fn run(c: Case) -> (Race, usize, u32) {
    let core = start(c.name).await;
    let (_, asset, amount) = receipt(c.prefix);
    let (hash, _, _) = receipt(c.event);
    let since = Utc::now() - Duration::seconds(1);
    let all: Vec<_> = (0..c.tickets)
        .map(|i| ticket(&core, &format!("d{i}"), &asset, amount, since))
        .collect();
    let mut created = created_with(&c.rec, TransferStatus::Pending);
    created.tx_hash = None;
    let replay = Arc::new(Replay {
        rec: c.rec,
        gate: Notify::new(),
        sent: AtomicUsize::new(0),
    });
    let gw = shared(&replay);
    let claim = DepositClaim {
        sender: venue("binance"),
        withdrawal_id: created.venue_ref.clone(),
        deal: "d0".into(),
        expected: None,
    };
    let (from, to) = (venue("binance"), venue("bsc_dex"));
    let p = Proof::new(
        &core,
        false,
        ("d0", &from, &to, &asset),
        ("BSC", "BSC", amount, since, c.units),
        (c.indexed, &gw, &asset, &claim),
    );
    let t = &all[0];
    let r = race(&gw, &created, &t.wake, &p, Some(t));
    tokio::pin!(r);
    assert!(
        poll!(&mut r).is_pending(),
        "запрос в очереди, прихода ещё нет"
    );
    credit_event::on_change(&core, deposit(&hash, &asset, amount)).await;
    for _ in 0..c.wakes {
        assert!(
            poll!(&mut r).is_pending(),
            "без доказанного прихода гонка ждёт"
        );
        t.wake.notify_one();
    }
    if c.release {
        replay.gate.notify_one();
    }
    let out = r.await;
    (out, replay.sent.load(Ordering::SeqCst), p.checks())
}

/// Записанный ответ истории QNTB‑1 со статусом 6 (отправлен, хеш).
pub fn sent_qntb1() -> serde_json::Value {
    history(QNTB1)
        .into_iter()
        .find(|(_, r)| r["status"] == 6)
        .unwrap()
        .1
}
