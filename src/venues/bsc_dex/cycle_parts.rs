//! Файл: venues/bsc_dex/cycle_parts.rs
//! Что делает: решение 579, этап 2 (проект рев.6, заметки судьи — nocex/design.md §0 Р2–Р4, §5; таблица строки cc 1–4,
//! 11, pg 8, Н6, Р3-Н3, Р4-Б1) — путь циклов DEX ↔ DEX в режиме Площадки (П, рынка нет) по зеркалу Parts.place (без
//! замка Subs.change):
//! - `cycle_q` — котировка циклов: не П — прежний `cycle_quoting` (universe_link.rs, под сторожем; запасной путь рынка в
//!   BSC остаётся); П — вселенная, если она идёт (`live_p`: служба вселенной запущена и готова считать —
//!   universe_ready.rs), иначе `NotConfigured(why_not)` (Р3: запасного пути «вселенная не готова → рынок» нет);
//!   передача П → Р (задачи П сняты, рыночные ещё не подняты — Н2 критики реализации этапа 1) — StaleData;
//! - `cycle_way` — путь заёмщика и исполнителя: П или передача — `cycle_q()?` + `cycle_env()`; иначе — прежние
//!   `quoting()` + `env()` (живой BSC не меняется, Р2);
//! - `cycle_parts` — клон Parts с головой окружения отправки цикла (`cycle_env`) для сверки исхода resolve_cycle и
//!   обмена выручки (cc 3, Р4-Б1); `resolve_parts` — в П и при передаче он, иначе Parts как есть (resolve_trade CEX ↔ DEX —
//!   прежний).
//!
//! Кто вызывает: venue.rs (dex_cycle_quote, dex_cycle_trade, dex_dry_cycle, resolve_cycle, исполнитель), venue_flash.rs,
//! venue_convert.rs, venue_scan.rs, venue_executor.rs.
//! От чего зависит: parts.rs, universe_link.rs (cycle_quoting, cycle_env, quoting_of), universe_ready.rs,
//! resubscribe/place (Mirror).
//! Настройки: нет.

use std::sync::atomic::Ordering;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::exec::txs::Env;
use super::parts::Parts;
use super::parts_universe::Universe;
use super::quote::Quoting;

/// Что делает: в П вселенная идёт — служба запущена и готова считать (pg 8). Принимает: окружение, вселенную.
/// Возвращает: да/нет. Ошибок нет.
pub fn live_p(ctx: &super::ctx::Ctx, u: &Universe) -> bool {
    u.running.load(Ordering::Acquire) && super::universe_ready::ready(ctx, u)
}

impl super::ctx::Ctx {
    /// Решение 667: то же окружение, а настройки — глазами кругов DEX ↔ DEX (settings/circle_view.rs). Ошибок нет.
    pub fn circle(&self) -> super::ctx::Ctx {
        Self { settings: self.settings.circle(), ..self.clone() }
    }
}

impl Parts {
    /// Что делает: котировка циклов (см. шапку). Ошибки: NotConfigured — в П вселенная не идёт (причина); StaleData —
    /// идёт передача П → Р.
    pub fn cycle_q(&self) -> GatewayResult<Quoting> {
        if self.place.handing() && !self.alone {
            let why = "Площадка передаётся рыночной подписке — циклы после её старта";
            return Err(self.ctx.err(ErrorCode::StaleData, why));
        }
        if !self.place.is_p() && !self.alone {
            let mut q = self.cycle_quoting();
            q.ctx = q.ctx.circle(); // решение 667: и на запасном пути рынка настройки — пары «DEX ↔ DEX»
            return Ok(q);
        }
        let why = match self.universe.get() {
            Some(u) if live_p(&self.ctx, u) => {
                return Ok(self.quoting_of(u, u.own.load(Ordering::Acquire)));
            }
            Some(u) => super::universe_ready::why_not(&self.ctx, u),
            None => {
                Some("служба вселенной не запускалась (dex_dex.enabled, задача циклов ядра)".into())
            }
        };
        let why = why.unwrap_or_else(|| "служба вселенной не идёт".into());
        // why_not пишет «прежний путь» для экземпляра с рынком; в П прежнего пути нет (Р3).
        let why = why.replace(" — прежний путь", "");
        // Решение 693: рынок бирж может и работать — круги его не касаются.
        let head = if self.place.is_p() { "Площадка (рынка нет)" } else { "круги DEX ↔ DEX — только по своим пулам" };
        let msg = format!("{head}: вселенная DEX ↔ DEX не готова — {why}");
        Err(self.ctx.err(ErrorCode::NotConfigured, msg))
    }

    /// Что делает: путь заёмщика и исполнителя (см. шапку). Ошибки: как cycle_q (только в П и при передаче).
    pub fn cycle_way(&self) -> GatewayResult<(Quoting, Env)> {
        if self.place.is_p() || self.place.handing() {
            return Ok((self.cycle_q()?, self.cycle_env()));
        }
        Ok((self.quoting(), self.env()))
    }

    /// Что делает: клон Parts с головой окружения отправки цикла (cycle_env). Ошибок нет.
    pub fn cycle_parts(&self) -> Parts {
        let mut p = self.clone();
        p.heads = self.cycle_env().heads;
        p
    }

    /// Что делает: Parts сверки исхода цикла и обмена выручки — в П и при передаче cycle_parts, иначе как есть. Ошибок
    /// нет.
    pub fn resolve_parts(&self) -> Parts {
        // Решение 693: и у вселенной без рынка бирж. Н1 критики этапа 2: и во время передачи П → Р (голова Площадки снята, рыночная ещё не опрашивает).
        if self.alone || self.place.is_p() || self.place.handing() {
            self.cycle_parts()
        } else {
            self.clone()
        }
    }
}
