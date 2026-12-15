//! Файл: venues/gate/deposit_info.rs
//! Что делает: фоновое обновление сведений депозита Gate по монетам подписки (решение 143). Минимум депозита Gate
//! отдаёт только в ответе адреса депозита (min_deposit_amount), а не в справочниках монет. По монетам подписки адрес
//! депозита в СЕТИ МОНЕТЫ (решение 535: имя сети Gate по сети монеты — gateway/own_nets.rs; монета BSC старой
//! базы — venue.bsc_network, как раньше) запрашивается фоном с паузой между запросами (deposit_round.rs); минимум и
//! подтверждения сети попадают в сведения монет и сразу — в собранный справочник сетей (wallet.rs note_deposit, решение 387): ядро видит их со следующим
//! опросом справочника. Годный адрес заодно попадает в кэш адресов (deposit_addr.rs).
//! Решение 387 (живой факт 16–17.11: после перезапуска «→ gate» 14 минут без минимума, круг ~1070 монет по одной при
//! 2 запросах/с, сбой у 728 — «deposit disabled»):
//! - что и в каком порядке спрашивать — deposit_plan.rs plan_by: монеты с закрытым по справочнику вводом в своей сети
//!   (без своей сети, без имени сети) не спрашиваются; сначала монеты с неизвестным минимумом. Монеты, нужные расчёту
//!   сейчас, ядро запрашивает само, не дожидаясь круга (core/deposit_min_ask.rs → deposit_networks_of → deposit_min.rs for_deposit);
//! - повтор после сбоя временной причины (секреты закрыты, связь, лимит — deposit_plan.rs transient): только монеты
//!   со сбоем, сразу как справочник сетей Gate снова получен удачно (после разблокировки секретов ядро перечитывает
//!   справочники — Core::secrets_changed) или по сроку полного круга; секреты закрыты — круг прекращается сразу
//!   (остальные запросы упали бы так же), монеты — в повтор;
//! - пауза venue.deposit_info_refresh_s между полными кругами прерывается сменой настроек круга (venue.deposit_info_*,
//!   имена своих сетей venue.bsc_network / venue.<сеть>_network, venue.deposit_min_absent_ok — вся система или gate):
//!   сразу новый полный круг.
//!
//! Итог круга — одна запись в журнал (сколько получено, у каких монет сбой — первые из списка, сколько не спрашивались).
//! Кто вызывает: subs.rs (запуск при новом списке монет подписки, как обновление комиссий — решение 131).
//! От чего зависит: deposit_plan.rs, deposit_round.rs (запросы круга, итог), deposit_addr.rs, wallet.rs (Networks),
//! ctx.rs, gateway/own_nets.rs, settings/wait.rs, settings/live.rs.
//! Настройки: venue.deposit_info_requests_per_sec [gate], venue.deposit_info_refresh_s [gate], имена своих сетей [gate]
//! (gateway/own_nets.rs read: старая база — venue.bsc_network обязательна, как раньше; новая — хоть одна своя сеть).
//! Не заданы — круг ждёт настройку (запись в журнал) и продолжает сам, когда их зададут.
//!
//! Официальная документация https://www.gate.com/docs/developers/apiv4/en/ : «Generate currency deposit address»
//! GET /wallet/deposit_address?currency= (min_deposit_amount, multichain_addresses[].min_confirms); лимит частоты —
//! таблица «Frequency limit rule», строка Wallet: «The Others: 200r/10s per endpoint», считается по UID.

use std::collections::HashSet;
use std::time::Duration;

use tokio::time::Instant;

use crate::core::types::Asset;
use crate::gateway::own_nets;
use crate::settings::live::Watch;
use crate::settings::scope::Scope;
use crate::settings::wait::{Note, until_ok};
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::deposit_addr::DepositAddrs;
use super::deposit_plan::plan_by;
use super::deposit_round::{net_of, round, summary};
use super::wallet::Networks;

/// Настройки круга, смена которых прерывает паузу (префиксы имён для Watch); и имена своих сетей (watched).
const WATCHED: [&str; 2] = ["venue.deposit_info_", "venue.deposit_min_absent_ok"];

/// Чем закончилось ожидание.
enum Wake {
    /// Сменили настройки круга — сразу полный круг.
    Settings,
    /// Справочник Gate снова получен удачно — повтор монет со сбоем.
    Fetched,
    /// Срок полного круга.
    Timer,
    /// Рассылка настроек закрыта — система останавливается.
    Closed,
}

/// Что делает: бесконечный круг по монетам подписки (см. шапку). Принимает: окружение, справочник сетей, кэш адресов,
/// монеты подписки. Возвращает: только при остановке системы. Ошибки запросов — в итог круга, круг идёт дальше.
pub async fn refresh_loop(ctx: Ctx, nets: Networks, addrs: DepositAddrs, assets: Vec<Asset>) {
    let mut retry: Option<HashSet<String>> = None;
    let mut next_full = Instant::now();
    loop {
        let read = || {
            Ok((
                ctx.int("venue.deposit_info_requests_per_sec")?,
                ctx.int("venue.deposit_info_refresh_s")?,
                own_nets::read(&ctx.settings, ctx.at()).map_err(|e| ctx.tag(e))?,
            ))
        };
        let note = Note {
            journal: &ctx.journal,
            kind: "venue.deposit_info",
            venue: Some(super::ctx::ID),
        };
        let Some((rate, period, own)) = until_ok(
            &ctx.settings,
            note,
            "Сведения депозита Gate (минимум)",
            read,
        )
        .await
        else {
            return;
        };
        // Подписка на настройки и метка справочника — до круга: изменение во время круга не теряется.
        let mut w = Watch::new(ctx.settings.subscribe(), watched());
        let generation = nets.fetched_gen();
        let full = retry.is_none();
        if full {
            next_full = Instant::now() + Duration::from_secs(period);
        }
        let dir = nets.latest();
        let known = |t: &str| nets.min_known(t);
        let name = |a: &Asset| net_of(&ctx, &own, a);
        let p = plan_by(
            &assets,
            dir.as_deref().map(Vec::as_slice),
            &name,
            &known,
            retry.as_ref(),
        );
        let gap = Duration::from_secs_f64(1.0 / rate.max(1) as f64);
        let r = round(&ctx, &nets, &addrs, &p, gap).await;
        let level = if r.failed.is_empty() {
            Level::Info
        } else {
            Level::Warn
        };
        let msg = summary(full, &p, &r, ctx.settings.legacy_base());
        let _ = ctx
            .journal
            .write(level, "venue.deposit_info", Some(super::ctx::ID), msg, None)
            .await;
        retry = (!r.retry.is_empty()).then_some(r.retry);
        match wait(&nets, &mut w, generation, retry.is_some(), next_full).await {
            Wake::Closed => return,
            Wake::Settings | Wake::Timer => retry = None,
            Wake::Fetched => {}
        }
    }
}

/// Префиксы настроек для Watch: WATCHED и имена своих сетей (own_nets BSC и OTHER). Ошибок нет.
fn watched() -> Vec<String> {
    let nets = std::iter::once(own_nets::BSC).chain(own_nets::OTHER);
    WATCHED
        .iter()
        .copied()
        .chain(nets)
        .map(str::to_string)
        .collect()
}

/// Что делает: ждёт следующего круга — смены настроек круга, срока полного круга `until`, а при `retry` ещё и
/// удачного получения справочника Gate (уже было после метки `generation` — сразу). Принимает: справочник сетей,
/// подписку на настройки, метку, есть ли повтор, срок. Возвращает: причину пробуждения. Ошибок нет.
async fn wait(
    nets: &Networks,
    w: &mut Watch,
    generation: u64,
    retry: bool,
    until: Instant,
) -> Wake {
    let note = nets.fetched_note();
    // Ожидание создаётся до проверки метки: толчок между проверкой и ожиданием не теряется (notify_waiters).
    let fetched = note.notified();
    tokio::pin!(fetched);
    if retry && nets.fetched_gen() != generation {
        return Wake::Fetched;
    }
    loop {
        tokio::select! {
            c = w.next() => match c {
                None => return Wake::Closed,
                Some(c) if ours(&c.scope) => return Wake::Settings,
                Some(_) => continue,
            },
            _ = &mut fetched, if retry => return Wake::Fetched,
            _ = tokio::time::sleep_until(until) => return Wake::Timer,
        }
    }
}

/// Изменение относится к Gate: вся система или площадка gate. Ошибок нет.
fn ours(s: &Scope) -> bool {
    match s {
        Scope::Global => true,
        Scope::Venue(v) => v == super::ctx::ID,
        _ => false,
    }
}
