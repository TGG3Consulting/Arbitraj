//! Файл: core/transfer_race.rs
//! Что делает: решение 516 — гонка «ответ отправителя о выводе ↔ доказанный приход» в цикле ожидания хеша вывода
//! (transfers.rs go; раньше приход проверялся только в голове круга — факт 11.12: 15,96 / 5,25 с ожидания Binance):
//! голова круга — приход доказан, зачисление сразу без запроса; иначе запрос (transfer_pending.rs) опрашивается вместе
//! с пробуждением ожидания, а проверка прихода (proven) — во вложенном select, запрос не простаивает; доказано — Chain,
//! запрос отпускается синхронно (hand_off). Готовый ответ сильнее (biased): отказ в нём не станет зачислением.
//! Отмена проверки при готовом ответе безопасна: inflows.done DEX (bsc_dex/wallet/deposit.rs) — синхронно после
//! последнего await проверки; отменённая до него не доходит, завершённая «зачислено» всегда ведёт к Chain.
//! Условие прихода — прежнее (решения 151, 418): не круг, chain_hit, единицы, для адресного зачисления — квитанция.
//! Кто вызывает: transfers.rs (go). От чего зависит: transfer_pending.rs, transfer_credit.rs (claim_chain_event),
//! credit_watch.rs (Ticket), credit_expect.rs (units), transfer_chain.rs (Chain), deps.rs (журнал).
//! Настройки: нет (переход обычного шага ожидания — у вызывающего, venue.status_poll_ms).

use super::credit_watch::Ticket;
use super::engine::Core;
use super::settlement_unit::UnitRatio;
use super::transfer_pending::{Handed, Pending, hand_off, timing_text};
use crate::core::types::{Asset, BalanceChange, Transfer, VenueId};
use crate::gateway::contract::{DepositClaim, Venue};
use crate::gateway::errors::GatewayResult;
use crate::gateway::request_start::State;
use crate::storage::journal::Level;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use tokio::sync::Notify;

/// Что нужно для проверки прихода и для зачисления по нему (transfer_chain.rs Chain).
pub struct Proof<'a> {
    core: &'a Core,
    circle: bool, // круг: досрочного зачисления нет (I7; факт 4 — Тигран 11.12: оставить)
    deal: &'a str,
    from: &'a VenueId,
    to: &'a VenueId,
    asset: &'a Asset,
    net_from: &'a str,
    net_to: &'a str,
    qty: Decimal,
    started: DateTime<Utc>,
    units: Option<UnitRatio>,
    indexed: bool, // адресное зачисление (needs_deposit_claim): нужна квитанция
    gw_to: &'a Arc<dyn Venue>,
    on_to: &'a Asset,
    claim: &'a DepositClaim,
    checks: AtomicU32, // метрика: проверок квитанции и их общее время, мс
    receipt_ms: AtomicU64,
}

/// Аргументы Proof::new: перевод (сделка, откуда, куда, монета); сеть и сумма (сети, сумма, момент вывода, единицы);
/// получатель (адресное ли зачисление, шлюз, монета у получателя, заявка депозита).
pub type Who<'a> = (&'a str, &'a VenueId, &'a VenueId, &'a Asset);
pub type Wire<'a> = (&'a str, &'a str, Decimal, DateTime<Utc>, Option<UnitRatio>);
pub type Dest<'a> = (bool, &'a Arc<dyn Venue>, &'a Asset, &'a DepositClaim);

impl<'a> Proof<'a> {
    /// Собирает проверку. Принимает: ядро, круг ли, перевод, сеть и сумму, получателя. Ошибок нет.
    pub fn new(core: &'a Core, circle: bool, who: Who<'a>, wire: Wire<'a>, dest: Dest<'a>) -> Self {
        let ((deal, from, to, asset), (net_from, net_to, qty, started, units)) = (who, wire);
        let (indexed, gw_to, on_to, claim) = dest;
        Self {
            core,
            circle,
            deal,
            from,
            to,
            asset,
            net_from,
            net_to,
            qty,
            started,
            units,
            indexed,
            gw_to,
            on_to,
            claim,
            checks: AtomicU32::new(0),
            receipt_ms: AtomicU64::new(0),
        }
    }

    /// Сколько раз проверялась квитанция (метрика журнала; тесты). Ошибок нет.
    pub fn checks(&self) -> u32 {
        self.checks.load(Ordering::Relaxed)
    }

    /// Данные зачисления по приходу для transfer_chain::finish. Принимает: ответ на создание вывода, отправителя.
    pub fn chain(
        &self,
        created: Transfer,
        gw_from: Arc<dyn Venue>,
    ) -> super::transfer_chain::Chain<'a> {
        super::transfer_chain::Chain {
            deal: self.deal,
            from: self.from,
            to: self.to,
            asset: self.asset,
            net_from: self.net_from,
            net_to: self.net_to.to_string(),
            qty: self.qty,
            started: self.started,
            units: self.units,
            created,
            gw_from,
            gw_to: self.gw_to.clone(),
        }
    }
}

/// Доказан ли приход (условие решения 151 без изменений). Принимает: проверку, ожидание. Возвращает: поступление или
/// None. Ошибок нет (ошибка квитанции — None).
pub async fn proven(p: &Proof<'_>, ticket: Option<&Ticket>) -> Option<BalanceChange> {
    if p.circle {
        return None;
    }
    let hit = ticket.and_then(Ticket::chain_hit)?;
    if super::credit_expect::units(p.core, p.from, p.to, p.asset).ok() != p.units {
        return None;
    }
    if !p.indexed {
        return Some(hit);
    }
    p.checks.fetch_add(1, Ordering::Relaxed);
    let t0 = tokio::time::Instant::now();
    let check = super::transfer_credit::claim_chain_event(p.gw_to, p.on_to, p.claim, &hit, ticket);
    let ok = Box::pin(check).await;
    p.receipt_ms
        .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
    ok.then_some(hit)
}

/// Итог гонки: ответ отправителя (с временами запроса для журнала) или доказанный приход (с ответом в задаче).
pub enum Race {
    Polled(GatewayResult<Transfer>, String),
    Chain(BalanceChange, Option<Handed>),
}

/// Один круг ожидания ответа отправителя (см. шапку). Принимает: отправителя, ответ на создание, пробуждение ожидания,
/// проверку, ожидание. Возвращает: Race. Ошибок нет (ошибка ответа — внутри Polled).
pub async fn race(
    gw: &Arc<dyn Venue>,
    created: &Transfer,
    kick: &Notify,
    p: &Proof<'_>,
    ticket: Option<&Ticket>,
) -> Race {
    if let Some(hit) = proven(p, ticket).await {
        return Race::Chain(hit, None);
    }
    let mut pending = Pending::new(gw.clone(), created.clone());
    loop {
        tokio::select! {
            biased;
            r = &mut pending => return Race::Polled(r, timing_text(pending.timings())),
            _ = kick.notified() => {
                let check = proven(p, ticket);
                tokio::pin!(check);
                tokio::select! {
                    biased;
                    r = &mut pending => return Race::Polled(r, timing_text(pending.timings())),
                    hit = &mut check => if let Some(hit) = hit {
                        let (state, times) = (pending.state(), pending.timings());
                        let handed = hand_off(pending);
                        note(p, state, times).await;
                        return Race::Chain(hit, handed);
                    }
                }
            }
        }
    }
}

/// Журнал core.transfer_chain: ожидание ответа прервано приходом — что с запросом, очередь, квитанция. Ошибок нет.
async fn note(p: &Proof<'_>, state: State, times: (Option<u64>, Option<u64>)) {
    let what = match state {
        State::Queued => "не начат — отменён".to_string(),
        State::Started => format!(
            "начат {} мс назад, ответ — в сверку",
            times.1.unwrap_or_default()
        ),
        State::Unknown => "признака нет — ответ в сверку".to_string(),
    };
    let text = format!(
        "{}: ожидание ответа {} прервано приходом: запрос {what}{}; квитанция проверена {} раз, {} мс",
        p.deal,
        p.from.0,
        timing_text((times.0, None)),
        p.checks(),
        p.receipt_ms.load(Ordering::Relaxed)
    );
    let deps = &p.core.inner.deps;
    deps.log(
        Level::Info,
        "core.transfer_chain",
        Some(&p.from.0),
        text,
        None,
    )
    .await;
}
