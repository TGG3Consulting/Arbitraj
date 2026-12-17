//! Файл: venues/bsc_dex/venue_scan.rs
//! Что делает: решения 563–566 (этап 5 DEX ↔ DEX) — Venue::dex_cycles по ГРАФУ ВСЕЛЕННОЙ: вселенная площадки создана
//! (Venue::dex_universe при старте задачи циклов ядра) — сигналы считает проход quote/cycle_scan_uni.rs (оба экземпляра;
//! с биржами — вселенная, засеянная рыночным реестром, З1), иначе venue.rs идёт прежним путём (quote/cycle_scan.rs).
//! Окружение — котировка вселенной (universe_link.rs quoting_of: рыночная очередь, класс Trade — В3; голова своя только
//! при своём сеансе); токены вселенной дозасеваются рыночными в начале прохода (tokens_universe.rs sync — без узла).
//! Цена газа — как у прежнего прохода (eth_gasPrice с надбавкой, не ниже минимума готовых каналов). Счёт — поток счёта
//! (quote/cpu.rs), ярус Background ограничителя CPU (gateway/cpu_budget.rs; Г3): приём WebSocket, таймеры и сделки
//! CEX ↔ DEX перебора не ждут. Сигнал займа — DexCycle.flash (кредитор и комиссия, cycle_bases.rs).
//! Отдельный файл: venue.rs больше 200 строк — в нём только вызов.
//! Кто вызывает: venue.rs (dex_cycles).
//! От чего зависит: parts_universe.rs, universe_link.rs, tokens_universe.rs, quote/{cycle_scan, cycle_scan_uni,
//! cycle_view, cycle_audit, cpu}.rs, send/mod.rs, gateway/cpu_budget.rs.
//! Настройки: dex_dex.enabled; через проход — см. quote/cycle_scan_uni.rs.

use std::sync::atomic::Ordering;

use crate::core::types::DexCycle;
use crate::gateway::cpu_budget::{self, Tier};
use crate::gateway::errors::GatewayResult;

use super::BscDex;
use super::parts_universe::Universe;
use super::quote::{cpu, cycle_audit, cycle_scan, cycle_scan_uni, cycle_view};
use super::{send, tokens_universe};

impl BscDex {
    /// Что делает: сигналы циклов по вселенной (см. шапку). Возвращает: None — вселенной нет (прежний путь venue.rs);
    /// Some(итог). Ошибки (в Some): как cycle_scan_uni::scan, узел (цена газа).
    pub(super) async fn uni_cycles(&self) -> Option<GatewayResult<Vec<DexCycle>>> {
        let u = self.p.universe.get()?.clone();
        Some(self.uni_run(u).await)
    }

    async fn uni_run(&self, u: Universe) -> GatewayResult<Vec<DexCycle>> {
        let q = self.p.quoting_of(&u, u.own.load(Ordering::Acquire));
        if !cycle_scan::enabled(&q.ctx) {
            return Ok(Vec::new());
        }
        u.tokens.sync(Some(&self.p.tokens), &tokens_universe::anchor(&self.p.ctx));
        let fees = q.gas.for_quote(&q.ctx, &q.heads).await?;
        let gas = fees.wei(&q.ctx, &q.heads).await?.max(send::planned_floor(&q.ctx)?);
        let mut qc = q.clone();
        qc.gas = fees;
        qc.plan_gas = Some(gas);
        let (mem, changed) = (u.scan.clone(), u.changed.clone());
        let work = async move { cycle_scan_uni::scan(&qc, gas, &mem, &changed).await };
        let found = cpu_budget::scope(Tier::Background, cpu::run(&q.ctx, Box::pin(work))).await;
        cycle_audit::flush(&q.ctx, &self.p.stats).await;
        let venue = q.ctx.venue();
        Ok(found?
            .into_iter()
            .map(|s| DexCycle { flash: s.flash, ..cycle_view::to_dex_cycle(&venue, &s.sig) })
            .collect())
    }
}
