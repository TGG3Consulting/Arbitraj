//! Файл: core/circle_gate.rs
//! Что делает: решение 667 — что из общего допуска новой сделки (risk.rs can_open) круг DEX ↔ DEX не читает, потому что это
//! отказ биржевой торговли, а не его:
//! - пауза площадки DEX «ошибки подряд»: её ставят только сделки с биржами (ошибки кругов считает cycle_errors.rs и площадку не
//!   останавливает с решения 638-2). Паузу человека, правила шлюза, сверки и прочие круг читает;
//! - карантин монеты: его ставит только долгий или неразобранный перевод монеты между площадками, круг монету не переводит;
//! - «Стоп» по общему лимиту дня (системы или сети) — только когда у кругов свой общий лимит (circle_total.rs). «Стоп»
//!   и «Пауза» человека и правила «стоп всё» действуют на круги всегда.
//!
//! Сделка с биржами проходит прежний допуск без изменений: все ответы здесь — «нет».
//! Кто вызывает: core/risk.rs can_open_as. От чего зависит: risk.rs (Risk), auto_pause.rs, circle_total.rs.
//! Настройки: через circle_total.rs.

use rust_decimal::Decimal;

use crate::core::types::{ChainId, Direction, VenueId};

use super::auto_pause::{Kind, ModeKind};
use super::engine::Core;
use super::risk::{Mode, Risk};

/// Чья сделка просит допуск.
pub struct Gate {
    circle: bool,
    /// Свой общий лимит дня кругов.
    own: Option<Decimal>,
}

/// Допуск направления. Вызывать до замка риска (читает настройки). Ошибок нет.
pub fn of(core: &Core, d: &Direction) -> Gate {
    let circle = d.buy_on == d.sell_on;
    Gate { circle, own: circle.then(|| super::circle_total::own(core)).flatten() }
}

impl Gate {
    /// «Стоп» поставил общий лимит дня, а до него система работала. Ошибок нет.
    pub fn past_stop(&self, r: &Risk) -> bool {
        let daily = |m: &super::auto_pause::ModeMark| m.kind == ModeKind::DailyTotal && m.prev == Mode::Running;
        self.own.is_some() && r.daily_stop && r.mode == Mode::Stopped && r.mode_auto.as_ref().is_some_and(daily)
    }

    /// Сеть остановлена своим общим лимитом дня (причина та же, что в отметке лимита). Ошибок нет.
    pub fn past_net(&self, r: &Risk, c: &Result<ChainId, String>) -> bool {
        let why = |c: &ChainId| Some((r.chain_off.get(&c.0)?, r.chain_daily.get(&c.0)?));
        self.own.is_some() && c.as_ref().ok().and_then(why).is_some_and(|(off, daily)| off == daily)
    }

    /// Пауза площадки — ошибки сделок с биржами подряд. Ошибок нет.
    pub fn past_venue(&self, r: &Risk, v: &VenueId) -> bool {
        self.circle && r.venue_auto.get(v).is_some_and(|m| m.kind == Kind::Errors)
    }

    /// Карантин монеты по переводу. Ошибок нет.
    pub fn past_coin(&self) -> bool {
        self.circle
    }

    /// Отказ по своему общему лимиту дня кругов. Ошибок нет.
    pub fn total(&self, r: &Risk, pair: &str) -> Option<String> {
        super::circle_total::refusal(self.own?, &r.day, pair)
    }
}
