//! Файл: core/cash_return_state/restart/told.rs
//! Что делает: решение 624 — что сказать о возвратах, прерванных перезапуском: журнал — строкой на сделку, извещение — одно на
//! все сделки круга (на живом боте их было 31 подряд); о единственной сделке — обычное (cash_return_state.rs told).
//! Кто вызывает: restart.rs, press.rs. От чего зависит: cash_return_state.rs, late.rs, deal_closed.rs (send_all), notify. Настройки: нет (события — на экране уведомлений).

use rust_decimal::Decimal;

use crate::core::deal::Deal;
use crate::core::engine::Core;
use crate::core::types::VenueId;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::super::{CHECK, Why};

/// Часть, которая «не вернулись».
pub(super) struct Bad {
    pub(super) deal: String,
    pub(super) amount: Decimal,
    pub(super) at: VenueId,
    pub(super) why: String,
    pub(super) maybe: bool,
    pub(super) unit: String,
}

/// Что известить одним сообщением.
#[derive(Default)]
pub(super) struct Told {
    pub(super) back: Vec<(VenueId, String)>,
    pub(super) bad: Vec<Bad>,
    /// Отложенные deal.closed (решение 236) и сделки, чей возврат опоздал и дошёл.
    pub(super) closed: Vec<(Deal, String)>,
    pub(super) caught_up: Vec<String>,
}

impl Told {
    /// Журнал — строкой на сделку, извещение — одно (одна сделка — обычное). Ошибок нет.
    pub(super) async fn send(self, core: &Core) {
        let deps = &core.inner.deps;
        for b in &self.bad {
            let why = Why { text: &b.why, maybe: b.maybe };
            super::super::logged(core, &b.deal, b.amount, &b.at, why, &b.unit).await;
        }
        for (at, line) in &self.back {
            deps.log(Level::Info, "core.usdt_return", Some(&at.0), format!("USDT вернулись: {line}"), None).await;
        }
        if let [b] = self.bad.as_slice() {
            let why = Why { text: &b.why, maybe: b.maybe };
            super::super::told(core, &b.deal, b.amount, &b.at, why, &b.unit).await;
        } else if let Some(first) = self.bad.first() {
            let head = format!("После перезапуска: возвраты USDT не подтверждены — {}", self.bad.len());
            let line = |b: &Bad| format!("{}: {} — {}", b.deal, h::amount(b.amount, &b.unit), h::venue(&b.at.0));
            let tg = self.bad.iter().fold(h::Msg::new(h::WARN, head), |m, b| m.line(line(b)));
            let tg = tg.todo(format!("{CHECK}; кнопки по каждой сделке — на экране «Ручное управление»")).render();
            deps.notify("usdt.not_returned", Some(&first.at.0), &tg).await;
        }
        if let Some((at, _)) = self.back.first() {
            let head = format!("После перезапуска: USDT вернулись — {}", self.back.len());
            let tg = self.back.iter().fold(h::Msg::new(h::OK, head), |m, (_, line)| m.line(line)).render();
            deps.notify("usdt.relayed", Some(&at.0), &tg).await;
        }
        super::super::late::caught_up(core, &self.caught_up).await;
        crate::core::deal_closed::send_all(core, self.closed).await;
    }
}
