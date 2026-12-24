//! Файл: core/transfer_credit.rs
//! Что делает: шаг «ждём зачисления на получателе» перевода (transfers.rs) — событие или опрос, кто первый (решение 76):
//! - событие баланса подошло к ожиданию и закрывает его (credit_watch.rs: хеш события совпал с хешем вывода от
//!   отправителя или хеша в событии нет; transfer.credit_by_event) — зачислено сразу, время в пути — от момента события;
//!   опрос статуса продолжается в фоне как подтверждение;
//! - опрос deposit_status с частотой venue.status_poll_ms (событие будит его раньше) — зачислено по статусу.
//!
//! Расхождение события и статуса дольше transfer.credit_mismatch_s — журнал (credit_mismatch.rs).
//!
//! Решение 151: зачисление по приходу в блокчейне (перевод сделки на DEX) — transfer_chain.rs, он же берёт отсюда
//! done и to_trading.
//!
//! Решение 413: перевод зачисленного на торговый получил «мало средств» — один повтор с фактом счёта (to_trading_fact.rs).
//! Решение 562: неразобранный ответ о депозите (BadResponse) — не «ещё не зачислено» (transfer_unread.rs: пауза
//! биржи-получателя или карантин монеты); ошибка с сырым ответом — в данные строки core.transfer; отказ паузы после 429
//! пишется по виду без чисел (reject_shape::changed); done снимает паузу «запись депозита не разобрана», когда
//! зачислен последний перевод-причина (deposit_unread_open.rs).
//! Кто вызывает: core/transfers.rs, core/transfer_chain.rs; to_trading — ещё круг Base (settlement_to_trading.rs).
//! От чего зависит: credit_watch.rs, credit_mismatch.rs, transit.rs, transfer_watch.rs, wait.rs, deps.rs (шлюз).
//! После зачисления — перевод на торговый счёт площадки (решение 102, Venue::deposit_to_trading; у BingX — фондовый → спот).
//! Настройки: venue.status_poll_ms (по площадке получателя); venue.deposit_to_spot — у адаптера BingX.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use tokio::sync::Notify;

use crate::core::types::{Asset, Transfer, TransferStatus, VenueId};
use crate::gateway::contract::Venue;
use crate::gateway::errors::ErrorCode;
use crate::storage::journal::Level;

use super::credit_watch::Ticket;
use super::engine::Core;
use super::wait::{Pacer, Unit};

/// Что знает шаг зачисления.
pub struct Leg<'a> {
    pub deal: &'a str,
    pub from: &'a VenueId,
    pub to: &'a VenueId,
    pub asset: &'a Asset,
    pub network: String,
    /// Хеш транзакции перевода.
    pub tx: String,
    pub started: DateTime<Utc>,
}

/// Ждёт зачисления: событие или опрос. Возвращает: зачисление (сколько дошло). Долгий перевод — карантин
/// (transfer_watch.rs). Ошибка одна: человек прекратил ожидание (решение 621, manual_own/stop_wait.rs).
pub async fn wait(
    core: &Core,
    leg: &Leg<'_>,
    gw: Arc<dyn Venue>,
    ticket: Option<Ticket>,
) -> Result<Transfer, super::op_error::OpError> {
    wait_with_units(core, leg, gw, ticket, None, None).await
}

pub(super) async fn wait_with_units(
    core: &Core,
    leg: &Leg<'_>,
    gw: Arc<dyn Venue>,
    ticket: Option<Ticket>,
    pinned: Option<super::settlement_unit::UnitRatio>,
    claim: Option<&crate::gateway::contract::DepositClaim>,
) -> Result<Transfer, super::op_error::OpError> {
    let deps = &core.inner.deps;
    let quiet = Notify::new();
    let mut pacer = Pacer::new("venue.status_poll_ms", Unit::Ms, Some(leg.to.0.clone()));
    let mut last = String::new();
    let mut unread = super::transfer_unread::Unread::default();
    let on = super::venue_ticker::on_venue(core, leg.asset, leg.to);
    let bound = claim.filter(|_| gw.needs_deposit_claim(&on));
    loop {
        let event = by_event(ticket.as_ref());
        if let Some(hit) = event.as_ref()
            && bound.is_none()
            && (pinned.is_none()
                || hit.tx_hash.is_some()
                || super::credit_expect::units(core, leg.from, leg.to, leg.asset).ok() == pinned)
        {
            let t = Transfer {
                venue: leg.to.clone(),
                asset: leg.asset.clone(),
                network: leg.network.clone(),
                amount: hit.delta,
                status: TransferStatus::Credited,
                venue_ref: String::new(),
                // Только хеш, сообщённый получателем, служит независимым
                // подтверждением для сверки единиц и восстановления истории.
                tx_hash: hit.tx_hash.clone(),
                fee: None,
                updated_at: hit.at,
            };
            done(core, leg, &t, hit.at, &hit.source).await;
            to_trading(core, leg, &gw, &t).await;
            // Решение 502: класс сделки — в задачу (task_local не наследуется).
            tokio::spawn(crate::gateway::urgency::inherit(super::credit_mismatch::confirm(
                core.clone(),
                super::credit_mismatch::owned(leg),
                gw,
                ticket,
            )));
            return Ok(t);
        }
        // Решение 211: площадке — её тикер монеты.
        let result = if let Some(claim) = bound {
            let mut claim = claim.clone();
            let delta = event
                .as_ref()
                .filter(|ev| {
                    ev.tx_hash.as_ref().is_some_and(|h| {
                        super::credit_watch::norm(h) == super::credit_watch::norm(&leg.tx)
                    })
                })
                .map(|ev| ev.delta);
            // Опрос сам по себе никогда не подставляет модельную комиссию.
            if claim.expected.is_none() {
                claim.expected = ticket.as_ref().and_then(|t| t.amount_observed(&leg.tx));
            }
            gw.deposit_status_for(&on, &leg.tx, &claim, delta).await
        } else {
            gw.deposit_status(&on, &leg.tx).await
        };
        match result {
            Ok(t) if t.status == TransferStatus::Credited => {
                done(core, leg, &t, Utc::now(), "статус депозита").await;
                to_trading(core, leg, &gw, &t).await;
                if let Some(tk) = ticket {
                    tokio::spawn(crate::gateway::urgency::inherit(super::credit_mismatch::no_event(
                        core.clone(),
                        super::credit_mismatch::owned(leg),
                        tk,
                    )));
                }
                return Ok(t);
            }
            Ok(_) => unread.readable(),
            Err(e) => {
                // Решение 562 (Р17): отказ паузы после 429 — по виду без чисел, прочее — по точному тексту.
                if super::reject_shape::changed(&mut last, &e.message, e.code == ErrorCode::RateLimited) {
                    // Решение 562 (Р14): неразобранный ответ — ошибка целиком (с сырым ответом) в данные строки.
                    let data = (e.code == ErrorCode::BadResponse)
                        .then(|| serde_json::json!({ "deal": leg.deal, "error": &e }));
                    let text = format!("Депозит {}: {}", leg.tx, e.message);
                    deps.log(Level::Info, "core.transfer", Some(&leg.to.0), text, data)
                        .await;
                }
                // Решение 562 (Р14): неразобранный ответ о депозите — не «ещё не зачислено».
                unread.error(core, leg, &e).await;
            }
        }
        super::transfer_watch::slow(core, leg.deal, leg.to, leg.asset, leg.started).await;
        Box::pin(super::manual_own::stop_wait::check(core, leg.deal)).await?;
        let kick = ticket.as_ref().map(|t| t.wake.as_ref()).unwrap_or(&quiet);
        pacer.pause(deps, kick).await;
    }
}

/// Быстрое зачисление до ответа API отправителя сохраняет проверку единственного ожидания.
/// Полная квитанция и запись в учёте обязательны и для этого входа.
pub(super) async fn claim_chain_event(
    gw: &Arc<dyn Venue>,
    asset: &Asset,
    claim: &crate::gateway::contract::DepositClaim,
    hit: &crate::core::types::BalanceChange,
    ticket: Option<&Ticket>,
) -> bool {
    let Some(tx) = hit.tx_hash.as_deref() else {
        return false;
    };
    let mut claim = claim.clone();
    claim.expected = ticket
        .and_then(Ticket::expected)
        .filter(|v| *v == hit.delta);
    gw.deposit_status_for(asset, tx, &claim, Some(hit.delta))
        .await
        .is_ok_and(|t| t.status == TransferStatus::Credited && t.amount == hit.delta)
}

/// Зачислено: время в пути, снятие карантина, журнал и уведомление. Принимает: перевод, зачисление, момент, откуда
/// известно. Ошибок нет.
pub(super) async fn done(core: &Core, leg: &Leg<'_>, t: &Transfer, at: DateTime<Utc>, by: &str) {
    let deps = &core.inner.deps;
    let ms = (at - leg.started).num_milliseconds().max(0);
    let secs = Decimal::from(ms) / Decimal::ONE_THOUSAND;
    super::transit::record(core, leg.asset, leg.from, leg.to, secs).await;
    super::transfer_watch::release(core, leg.asset, leg.to, leg.deal).await;
    // Решение 562 (самоснятие): перевод-причина паузы «запись депозита не разобрана» зачислен.
    super::deposit_unread_open::on_credited(core, leg).await;
    let text = format!(
        "{} {} {}: зачислено на {} за {secs} с ({by})",
        leg.deal, t.amount, leg.asset.ticker, leg.to.0
    );
    deps.log(Level::Info, "core.transfer_credited", Some(&leg.to.0), &text, None).await;
    let tg = crate::notify::human::Msg::new(crate::notify::human::OK, "Перевод зачислен")
        .line(format!(
            "{} {} {}",
            crate::notify::human::qty(t.amount),
            leg.asset.ticker,
            crate::notify::human::route(&leg.from.0, &leg.to.0)
        ))
        .kv("В пути", format!("{} с", secs.round_dp(1)))
        .id(leg.deal)
        .render();
    deps.notify("deal.transfer_credited", Some(&leg.to.0), &tg)
        .await;
}

/// Решение 102: зачисленное — на счёт, где площадка торгует (у BingX — с фондового на спот, venue.deposit_to_spot).
/// Сбой — по правилам шлюза (повтор или стоп, core/rules_apply.rs; «итог неизвестен» не повторяется), журнал и
/// уведомление transfer.to_trading_failed: монеты или USDT остаются на фондовом счёте — продажа сделки там не пройдёт и
/// уйдёт в «Ручное управление» (решение 100). Принимает: перевод, шлюз получателя, зачисление.
/// Возвращает: true — переложено или перекладывать нечего (Ok(None)); false — не переложено (журнал и уведомление уже
/// ушли). Обычная сделка итог не читает; круг Base (settlement_to_trading.rs) по false не ставит ордер вслепую.
/// Ошибок нет.
pub(super) async fn to_trading(
    core: &Core,
    leg: &Leg<'_>,
    gw: &Arc<dyn Venue>,
    t: &Transfer,
) -> bool {
    let deps = &core.inner.deps;
    let mut attempt = 0;
    // Решение 413: сумма перевода на торговый — запись депозита; «мало средств» — один раз по факту счёта.
    let mut amount = t.amount;
    loop {
        attempt += 1;
        let on = super::venue_ticker::on_venue(core, leg.asset, leg.to);
        // Решение 577 (M13): повтор после перезапуска — с шага книги: уже на торговом — не переводим второй раз;
        // итог неизвестен — не переводим (сверка или кнопка «Проверить снова и продолжить»).
        match super::fund_book_core::credit_step(leg.deal, leg.to, &on.ticker, amount) {
            Some(true) => return true,
            Some(false) => {
                let text = format!("{}: зачисление на торговый — итог прошлого перевода неизвестен, ждёт сверки", leg.deal);
                deps.log(Level::Warn, "core.transfer_to_trading", Some(&leg.to.0), &text, None).await;
                return false;
            }
            // В15: нога начата до перезапуска, записи нет — только если на счёте-источнике свои деньги.
            None => {
                let at = (leg.deal, leg.to);
                if !super::fund_book_restart::credit_covers(core, gw, at, &on.ticker, amount).await {
                    return false;
                }
            }
        }
        let scope = super::fund_book_core::credit_scope(leg.deal);
        let sent = crate::gateway::fund_book_scope::scope(scope, gw.deposit_to_trading(&on, amount));
        match sent.await {
            Ok(None) => return true,
            Ok(Some(text)) => {
                let text = format!("{}: {text}", leg.deal);
                deps.log(
                    Level::Info,
                    "core.transfer_to_trading",
                    Some(&leg.to.0),
                    &text,
                    None,
                )
                .await;
                return true;
            }
            Err(e) => {
                // Решение 413 (t198): биржа зачислила меньше записи (удержание при зачислении) — перевести то, что
                // есть на счёте, с которого перекладывается на торговый (не больше записи; to_trading_fact.rs).
                if e.code == ErrorCode::InsufficientBalance
                    && amount == t.amount
                    && let Some(a) =
                        Box::pin(super::to_trading_fact::fund(core, leg, gw, amount)).await
                {
                    amount = a;
                    continue;
                }
                let next = super::rules_apply::on_error(
                    core,
                    "Перевод зачисленного на торговый счёт",
                    leg.to,
                    Some(leg.deal),
                    &e,
                    attempt,
                )
                .await;
                match next {
                    super::rules_apply::Next::Retry { pause_ms }
                        if e.code != ErrorCode::OutcomeUnknown =>
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(pause_ms)).await
                    }
                    _ => {
                        let text = format!(
                            "{} {} {}: зачислено на {}, но не переведено на торговый счёт: {} — переведите вручную",
                            leg.deal, t.amount, leg.asset.ticker, leg.to.0, e.message
                        );
                        deps.log(
                            Level::Error,
                            "core.transfer_to_trading",
                            Some(&leg.to.0),
                            &text,
                            None,
                        )
                        .await;
                        let tg = crate::notify::human::Msg::new(
                            crate::notify::human::WARN,
                            "Зачислено, но не переведено на торговый счёт",
                        )
                        .line(format!(
                            "{} {} на {}",
                            crate::notify::human::qty(t.amount),
                            leg.asset.ticker,
                            crate::notify::human::venue(&leg.to.0)
                        ))
                        .reason(&e.message)
                        .todo("перевести на торговый (спот) счёт вручную")
                        .id(leg.deal)
                        .render();
                        deps.notify("transfer.to_trading_failed", Some(&leg.to.0), &tg)
                            .await;
                        return false;
                    }
                }
            }
        }
    }
}

/// Событие, закрывающее зачисление (credit_watch.rs Ticket::closing: своё — хеш совпал с хешем отправителя или хеша в
/// событии нет — и закрытие включено). None — ждём опрос (или ожидания нет). Ошибок нет.
pub fn by_event(ticket: Option<&Ticket>) -> Option<crate::core::types::BalanceChange> {
    ticket.and_then(Ticket::closing)
}
