//! Файл: core/circle_gate.rs
//! Что делает: решение 667 — что из общего допуска новой сделки (risk.rs can_open) круг DEX ↔ DEX не читает, потому что это
//! отказ биржевой торговли, а не его:
//! - пауза площадки DEX «ошибки подряд»: её ставят только сделки с биржами (ошибки кругов считает cycle_errors.rs и площадку не
//!   останавливает с решения 638-2). Паузу человека, правила шлюза, сверки и прочие круг читает. Пауза за ошибки встала поверх
//!   сверки или «баланс не читается» либо они нашлись под ней — круг стоит до её снятия (keep): вид паузы у площадки один, и
//!   исходную причину он не помнит;
//! - карантин монеты: его ставит только долгий или неразобранный перевод монеты между площадками, круг монету не переводит;
//! - «Стоп» по общему лимиту дня (системы или сети) — только когда у кругов свой общий лимит (circle_total.rs). «Стоп»
//!   и «Пауза» человека и правила «стоп всё» действуют на круги всегда.
//!
//! Сделка с биржами проходит прежний допуск без изменений: все ответы здесь — «нет».
//! Кто вызывает: core/risk.rs can_open_as; keep — core/{auto_pause, reconcile_pause, fact_pause}.rs. От чего зависит: risk.rs (Risk), auto_pause.rs, circle_total.rs.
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

/// Запоминает у стоящей софтовой паузы площадки, что под ней не только ошибки сделок (`yes`). Сняли её — у следующей другое
/// время, и отметка сама не действует. Для сделок с биржами ничего не меняется. Вызывать под замком риска. Ошибок нет.
pub fn keep(r: &mut Risk, v: &VenueId, yes: bool) {
    if let Some(since) = r.venue_auto.get(v).filter(|_| yes).map(|m| m.since) {
        r.not_only_errors.insert(v.clone(), since);
    }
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
        let alone = |since| r.not_only_errors.get(v) != Some(since);
        self.circle && r.venue_auto.get(v).is_some_and(|m| m.kind == Kind::Errors && alone(&m.since))
    }

    /// Карантин монеты по переводу. Ошибок нет.
    pub fn past_coin(&self) -> bool {
        self.circle
    }

    /// Отказ по своему общему лимиту дня кругов. Ошибок нет.
    pub fn total(&self, r: &Risk) -> Option<String> {
        super::circle_total::refusal(self.own?, &r.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::auto_pause::{lift_venue, pause_venue};
    use chrono::Utc;

    /// Ошибки подряд поверх сверки или «баланс не читается», а также сверка под ошибками: круг стоит. Сняли — следующая пауза
    /// только за ошибки его снова не касается.
    #[test]
    fn a_pause_remembers_what_is_under_the_errors() {
        let v = VenueId("eth_dex".into());
        let gate = Gate { circle: true, own: None };
        let errors = |r: &mut Risk| pause_venue(r, &v, "3 ошибок подряд — предел 3".into(), Kind::Errors, Utc::now());
        let lift = |r: &mut Risk| {
            let m = r.venue_auto[&v].clone();
            assert!(lift_venue(r, &v, &m));
        };
        let mut r = Risk::default();
        errors(&mut r);
        assert!(gate.past_venue(&r, &v));
        keep(&mut r, &v, true); // сверка нашла расхождение под этой паузой
        assert!(!gate.past_venue(&r, &v));
        lift(&mut r);
        pause_venue(&mut r, &v, "баланс биржи не читается".into(), Kind::NoFact, Utc::now());
        errors(&mut r);
        assert!(r.venue_auto[&v].kind == Kind::Errors && !gate.past_venue(&r, &v));
        lift(&mut r);
        r.venue_paused.insert(v.clone(), "сверка балансов: расхождение".into());
        r.reconcile_venues.insert(v.clone());
        errors(&mut r);
        assert!(r.venue_auto[&v].kind == Kind::Errors && !gate.past_venue(&r, &v));
        lift(&mut r);
        errors(&mut r);
        assert!(gate.past_venue(&r, &v));
    }
}
