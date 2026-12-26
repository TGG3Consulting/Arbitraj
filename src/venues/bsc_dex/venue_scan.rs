//! Файл: venues/bsc_dex/venue_scan.rs
//! Что делает: решения 563–566 (этап 5 DEX ↔ DEX) — Venue::dex_cycles по ГРАФУ ВСЕЛЕННОЙ: служба вселенной площадки
//! идёт (universe_link.rs live — свой сеанс или включённый и запущенный фоновый граф вселенной) — сигналы считает проход
//! quote/cycle_scan_uni.rs (оба экземпляра; с биржами — вселенная, засеянная рыночным реестром, З1); служба не идёт —
//! venue.rs идёт прежним путём (quote/cycle_scan.rs), граф вселенной не строится (суд С-5-1, Б1).
//! Окружение — котировка вселенной (universe_link.rs quoting_of: рыночная очередь, класс Trade — В3; голова своя только
//! при своём сеансе); токены вселенной дозасеваются рыночными до проверки готовности (решение 638; без узла).
//! Цена газа — как у прежнего прохода (eth_gasPrice с надбавкой, не ниже минимума готовых каналов). Счёт — поток счёта
//! (quote/cpu.rs), ярус Background ограничителя CPU (gateway/cpu_budget.rs; Г3): приём WebSocket, таймеры и сделки
//! CEX ↔ DEX перебора не ждут. Сигнал займа — DexCycle.flash (кредитор и комиссия, cycle_bases.rs).
//! anchor_check (суд С-5-1, Н2) — при старте задачи циклов сверка якоря с dex.net_currency, расхождение — в журнал.
//! Отдельный файл: venue.rs больше 200 строк — в нём только вызов.
//! Решение 579 (Р3, pg 8): в П без готовой вселенной — причина NotConfigured, а не прежний путь (cycle_parts.rs).
//! Кто вызывает: venue.rs (dex_cycles), venue_universe.rs (anchor_check).
//! От чего зависит: parts_universe.rs, universe_link.rs, tokens_universe.rs, quote/{cycle_scan, cycle_scan_uni,
//! cycle_view, cycle_audit, cpu}.rs, send/mod.rs, gateway/cpu_budget.rs.
//! Настройки: dex_dex.enabled; через проход — см. quote/cycle_scan_uni.rs.

use std::sync::atomic::Ordering;

use crate::core::types::DexCycle;
use crate::gateway::cpu_budget::{self, Tier};
use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::BscDex;
use super::parts_universe::Universe;
use super::quote::{cpu, cycle_audit, cycle_scan, cycle_scan_uni, cycle_view};
use super::{send, tokens_universe};

impl BscDex {
    /// Что делает: сигналы циклов по вселенной (см. шапку). Возвращает: None — вселенной нет (прежний путь venue.rs);
    /// Some(итог). Ошибки (в Some): как cycle_scan_uni::scan, узел (цена газа).
    pub(super) async fn uni_cycles(&self) -> Option<GatewayResult<Vec<DexCycle>>> {
        // Решение 693: и у вселенной без рынка бирж. Решение 579 (Р3): в П (и при передаче П → Р) прежнего пути по рынку нет — вселенная не идёт → причина.
        let cyc = self.p.alone || self.p.place.is_p() || self.p.place.handing();
        if cyc
            && cycle_scan::enabled(&self.p.ctx)
            && let Err(e) = self.p.cycle_q()
        {
            return Some(Err(e));
        }
        // Суд С-5-1 (Б1): служба вселенной не идёт — прежний путь (venue.rs), граф вселенной не строится.
        let u = self.p.universe.get()?.clone();
        // Суд С-8-2: балансы баз кошельков «DEX ↔ DEX» — раз на блок ДО решения «готова» (не прочитан ни один — прежний путь).
        // Суд С-8-7 (П3-3): служба вселенной остановлена (Universe.running) — балансы не читаются (путь всё равно прежний).
        let own = u.own.load(Ordering::Acquire);
        let running = u.running.load(Ordering::Acquire);
        if running && cycle_scan::enabled(&self.p.ctx) {
            self.uni_tokens(&u);
        }
        if running && (own || super::pools::graph_read::active(&self.p.ctx, &u.reg)) && cycle_scan::enabled(&self.p.ctx) {
            super::quote::cycle_held::refresh(&self.p.quoting_of(&u, own), &mut *u.scan.lock().await).await;
        }
        // Решение 579 (pg 8): в П «идёт» — служба запущена и готова (cycle_parts.rs live_p); иначе прежнее.
        let ok = |u: &Universe| {
            if cyc {
                super::cycle_parts::live_p(&self.p.ctx, u)
            } else {
                super::universe_link::live(&self.p.ctx, u)
            }
        };
        if !ok(&u) {
            // Н2 критики этапа 2: в П вселенная перестала идти между проверкой выше и этой — причина, не прежний путь.
            let reason = cyc && cycle_scan::enabled(&self.p.ctx);
            let why = || {
                self.p
                    .cycle_q()
                    .err()
                    .unwrap_or_else(|| not_live(&self.p.ctx))
            };
            return reason.then(|| Err(why()));
        }
        Some(self.uni_run(u).await)
    }

    /// Решение 638: дозасев токенов вселенной монетами рынка и якорем — ДО проверки готовности. Раньше он стоял после неё:
    /// без закреплённого контракта якорь вселенной приходит только из монет рынка, а готовность его и ждала — путь
    /// вселенной не включался никогда. Снимка графа ещё нет — владелец будится: на «нет якоря» он снял слежение и сам не
    /// проснётся (graph_step.rs NoBasis::Config). Ошибок нет.
    fn uni_tokens(&self, u: &Universe) {
        u.tokens.sync(self.p.market_tokens(), &tokens_universe::anchor(&self.p.ctx));
        let bg = u.reg.graph_cache().bg();
        if bg.started() && bg.load().is_none() {
            bg.changes.poke();
        }
    }

    async fn uni_run(&self, u: Universe) -> GatewayResult<Vec<DexCycle>> {
        let q = self.p.quoting_of(&u, u.own.load(Ordering::Acquire));
        if !cycle_scan::enabled(&q.ctx) {
            return Ok(Vec::new());
        }
        let fees = q.gas.for_quote(&q.ctx, &q.heads).await?;
        let gas = fees.wei(&q.ctx, &q.heads).await?.max(send::planned_floor(&q.ctx)?);
        let mut qc = q.clone();
        qc.gas = fees;
        qc.plan_gas = Some(gas);
        let (mem, changed) = (u.scan.clone(), u.changed.clone());
        let work = async move { cycle_scan_uni::scan(&qc, gas, &mem, &changed).await };
        let found = cpu_budget::scope(Tier::Background, cpu::run(&q.ctx, Box::pin(work))).await;
        super::pools::universe_select_wait::tell(&u).await; // решение 639: ждущие круги — на проверку сразу
        cycle_audit::flush(&q.ctx, &self.p.stats).await;
        let venue = q.ctx.venue();
        Ok(found?
            .into_iter()
            .map(|s| DexCycle { flash: s.flash, ..cycle_view::to_dex_cycle(&venue, &s.sig) })
            .collect())
    }

    /// Что делает: суд С-5-1 (Н2 review-5) — при старте задачи циклов сверить якорь USD-монеты сети (тикер
    /// venue.quote_asset — usd_anchor.rs) с валютой сети dex.net_currency (решение 530); расходятся — предупреждение в
    /// журнал dex.universe (пороги циклов считались бы не в той монете, что учёт сети). Ошибок нет.
    pub(super) fn anchor_check(&self) {
        let ctx = self.p.ctx.clone();
        tokio::spawn(async move {
            let net = ctx.text(crate::settings::net_currency::KEY).ok();
            let quote = ctx.text("venue.quote_asset").ok();
            if let (Some(n), Some(a)) = (net, quote)
                && !n.eq_ignore_ascii_case(&a)
            {
                let msg = format!(
                    "якорь USD-монеты сети циклов DEX ↔ DEX ({a}, venue.quote_asset) не совпадает с валютой сети {n} \
                     (dex.net_currency) — пороги и учёт циклов считаются в {a}"
                );
                ctx.log(Level::Warn, super::pools::universe::KIND, msg, None).await;
            }
        });
    }
}

/// Что делает: причина «в П вселенная не идёт» для гонки проверок (Н2 критики этапа 2). Ошибок нет.
fn not_live(ctx: &super::ctx::Ctx) -> crate::gateway::errors::GatewayError {
    let why = "вселенная DEX ↔ DEX перестала идти — следующий проход (по рынку бирж круги не считаются)";
    ctx.err(crate::gateway::errors::ErrorCode::NotConfigured, why)
}

#[cfg(test)]
#[path = "venue_scan_tests.rs"]
mod venue_scan_tests;
