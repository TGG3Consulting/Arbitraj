//! Файл: core/transfer_unread.rs
//! Что делает: решение 562 (Р14) — ответ площадки о депозите перевода, который адаптер не разобрал (BadResponse), —
//! не «ещё не зачислено». (а) В сыром ответе ошибки есть хеш перевода (запись найдена, не разобрана) — сразу: у
//! получателя-биржи пауза площадки (auto_pause::Kind::DepositUnread; одна попытка на перевод; перевод — в учёт
//! deposit_unread_open.rs: пауза снимется сама, когда зачислятся все переводы, её поставившие, или человек), у
//! получателя-DEX — пауза его КОШЕЛЬКА, но со второго такого же ответа, как в (б) (решение 618, wallet_unread.rs;
//! кошелёк не узнать — карантин монеты). (б) Хеша нет — карантин монеты, когда тот же вид ошибки (reject_shape::shape)
//! пришёл на следующем прочитанном ответе. «Следующий» — не раньше venue.status_poll_ms после прошлого учтённого: так
//! повтором не считается второе чтение одной и той же общей страницы ответа (у Phemex страница годна этот же интервал
//! от момента ответа — разбор критика 562, правка 1). Читаемый ответ («не виден», «не зачислен», статус без
//! зачисления) память сбрасывает; отказ паузы адаптера (RateLimited), сбой связи, срок — не трогают. Карантин снимает
//! зачисление перевода сделки-владельца (transfer_watch::release) или человек.
//! Исполнение (пауза, карантин, журнал, Telegram) — transfer_unread_stop.rs.
//! Кто вызывает: core/transfer_credit.rs (круг ожидания зачисления; круга Base settlement_credit_wait.rs в линии 1218 нет — удалён решением 529 линии 1218).
//! От чего зависит: transfer_unread_stop.rs, wallet_unread.rs, reject_shape.rs, trade_ops.rs (kind), transfer_credit.rs (Leg),
//! gateway/tx_hash.rs (in_json), engine.rs, settings.
//! Настройки: нет своих; читает venue.status_poll_ms (по площадке получателя) — интервал между учтёнными ответами (б).

use std::time::{Duration, Instant};

use crate::gateway::contract::VenueKind;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::tx_hash;
use crate::settings::read::At;

use super::engine::Core;
use super::transfer_credit::Leg;

/// Память одного круга ожидания о неразобранных ответах.
#[derive(Debug, Default)]
pub struct Unread {
    /// Последний учтённый BadResponse: был ли в нём хеш (у DEX), вид (reject_shape), когда; пусто — после читаемого ответа.
    shape: Option<((bool, String), Instant)>,
    /// Этот круг уже ставил паузу площадки или кошелька (одна попытка на перевод).
    stopped: bool,
}

/// Что делать с ошибкой опроса.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Nothing,
    /// Пауза площадки-получателя (случай (а) у биржи).
    PauseVenue,
    /// Пауза кошелька-получателя (случай (а) у DEX — со второго такого же ответа, решение 618).
    PauseWallet,
    /// Карантин монеты: found — хеш перевода в сыром ответе (случай (а), кошелёк не известен), иначе повтор вида (б).
    Quarantine {
        found: bool,
    },
}

/// Что делает: решение по ошибке опроса статуса депозита (чистая часть, без ядра). Принимает: память круга, ошибку,
/// хеш перевода, получатель — биржа?, сейчас, интервал опроса (None — не задан: любой следующий ответ — новый).
/// Возвращает: действие. Ошибок нет.
pub fn decide(
    m: &mut Unread,
    e: &GatewayError,
    tx: &str,
    cex: bool,
    now: Instant,
    every: Option<Duration>,
) -> Act {
    if e.code == ErrorCode::DepositNotCredited {
        m.shape = None;
        return Act::Nothing;
    }
    if e.code != ErrorCode::BadResponse {
        return Act::Nothing;
    }
    let found = e
        .raw
        .as_deref()
        .is_some_and(|raw| tx_hash::in_json(raw, tx));
    if found && m.stopped {
        return Act::Nothing;
    }
    if found && cex {
        m.stopped = true;
        return Act::PauseVenue;
    }
    // У DEX и с хешем — только повтор: одна оборванная квитанция узла кошелёк не останавливает (решение 618).
    let s = (found, super::reject_shape::shape(&e.message));
    match &m.shape {
        Some((prev, at)) if *prev == s => {
            if every.is_some_and(|d| now.saturating_duration_since(*at) < d) {
                return Act::Nothing;
            }
            if !found {
                return Act::Quarantine { found: false };
            }
            m.stopped = true;
            Act::PauseWallet
        }
        _ => {
            m.shape = Some((s, now));
            Act::Nothing
        }
    }
}

impl Unread {
    /// Что делает: площадка ответила читаемо (статус без зачисления) — память вида сброшена. Ошибок нет.
    pub fn readable(&mut self) {
        self.shape = None;
    }

    /// Что делает: ошибка опроса — решение (decide) и его исполнение (apply). Принимает: ядро, перевод, ошибку.
    /// Ошибок нет.
    pub async fn error(&mut self, core: &Core, leg: &Leg<'_>, e: &GatewayError) {
        if !matches!(
            e.code,
            ErrorCode::BadResponse | ErrorCode::DepositNotCredited
        ) {
            return;
        }
        let cex = super::trade_ops::kind(core, leg.to) == Ok(VenueKind::Cex);
        let at = At {
            venue: Some(&leg.to.0),
            coin: None,
        };
        let every = core
            .inner
            .deps
            .settings
            .integer("venue.status_poll_ms", at)
            .ok()
            .map(Duration::from_millis);
        let act = decide(self, e, &leg.tx, cex, Instant::now(), every);
        apply(core, leg, e, act).await;
    }
}

/// Что делает: исполнение решения: пауза площадки или кошелька получателя с учётом перевода либо карантин монеты; журнал
/// core.transfer_unread и Telegram (risk.stop / route.quarantine_in) — только если остановка новая. Сырой ответ сюда не
/// пишется (он — в строке core.transfer круга). Принимает: ядро, перевод, ошибку, действие. Ошибок нет.
pub async fn apply(core: &Core, leg: &Leg<'_>, e: &GatewayError, act: Act) {
    match act {
        Act::Nothing => {}
        Act::PauseVenue => super::transfer_unread_stop::pause(core, leg, e).await,
        Act::PauseWallet => {
            if !super::wallet_unread::pause(core, leg, e).await {
                super::transfer_unread_stop::quarantine(core, leg, e, true).await
            }
        }
        Act::Quarantine { found } => {
            super::transfer_unread_stop::quarantine(core, leg, e, found).await
        }
    }
}
