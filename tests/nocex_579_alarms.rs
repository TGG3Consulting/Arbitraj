//! Файл: tests/nocex_579_alarms.rs
//! Что делает: решение 579, этап 2 (таблица pg 5, cc 14, Н5) — уведомления проверок вселенной в режиме Площадки:
//! читатель канала вселенной (pools/universe_kick.rs) на настоящем Parts копирует MarketEvent::Notice в канал ядра
//! (send/stats.rs emit) только в П; в ЖДЁТ / Р — как раньше, в ядро не идёт (живой BSC не меняется).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::{parts, pools::universe_kick, resubscribe::place},
//! gateway/core_out_must.rs.

mod route_common;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Notify, mpsc};

use arb::core::types::VenueId;
use arb::gateway::core_out_must::MustOut;
use arb::gateway::events::MarketEvent;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_kick;
use arb::venues::bsc_dex::resubscribe::place::Mode;

/// Уведомление проверки вселенной. Ошибок нет.
fn notice(text: &str) -> MarketEvent {
    MarketEvent::Notice {
        venue: VenueId("bsc_dex".into()),
        code: "coin.tax_changed".into(),
        text: text.into(),
    }
}

/// Следующее уведомление в канале ядра за 2 с. Ошибок нет.
async fn next_notice(rx: &mut mpsc::Receiver<MarketEvent>) -> Option<String> {
    let got = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match rx.recv().await {
                Some(MarketEvent::Notice { text, .. }) => return Some(text),
                Some(_) => continue,
                None => return None,
            }
        }
    });
    got.await.ok().flatten()
}

#[tokio::test]
async fn universe_notice_to_core_only_in_p() {
    let p = Parts::new(route_common::ctx().await);
    let (core_tx, mut core_rx) = mpsc::channel::<MarketEvent>(64);
    p.stats
        .set_out(MustOut::new(core_tx, &p.ctx.settings, &p.ctx.journal));
    let (tx, rx) = mpsc::channel::<MarketEvent>(64);
    let task = tokio::spawn(universe_kick::run(
        rx,
        p.universe(),
        Arc::new(Notify::new()),
        Arc::new(Notify::new()),
        p.clone(),
    ));
    p.place.set(Mode::Wait);
    tx.send(notice("ждёт")).await.unwrap();
    assert_eq!(
        next_notice(&mut core_rx).await,
        None,
        "вне П — в ядро не идёт"
    );
    p.place.set(Mode::P);
    tx.send(notice("площадка")).await.unwrap();
    assert_eq!(next_notice(&mut core_rx).await.as_deref(), Some("площадка"));
    task.abort();
}
