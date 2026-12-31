//! Файл: core/cash_return_state/search.rs
//! Что делает: решение 624 — один вопрос о том, дошёл ли вывод возврата USDT. Поиск — общий с переводами вне сделки
//! (cash_transfer/find.rs seek: отправитель → хеш → зачисление у получателя). Только читает. Круги и срок — rounds.rs.
//! Кто вызывает: rounds.rs, restart/press.rs. От чего зависит: cash_transfer/find.rs, trace.rs, transfer_credit.rs (to_trading),
//! deal_return_cost.rs (fee_usd), daily_venue.rs, registry_sync.rs. Настройки: venue.enabled.

use std::sync::Mutex;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::cash_return_parts::Spot;
use crate::core::cash_transfer::clue::Clue;
use crate::core::cash_transfer::find::{self, Way, end, seek};
use crate::core::deal_return_cost::{Relayed, fee_usd};
use crate::core::engine::{Core, lk};
use crate::core::transfer_credit::{Leg, to_trading};
use crate::core::types::{ChainId, DexAccountId, Transfer, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError};

use super::trace;

/// Вывод части возврата, чей итог неизвестен.
#[derive(Debug, Clone)]
pub struct Lost {
    pub deal: String,
    /// ID перегона «<сделка>u…».
    pub relay: String,
    pub from: VenueId,
    pub to: VenueId,
    pub acc: Option<DexAccountId>,
    /// Сеть монеты сделки: по ней выбрана сеть биржа ↔ биржа.
    pub chain: Option<ChainId>,
    /// Сумма вывода и сумма части.
    pub qty: Decimal,
    pub part: Decimal,
    /// Решение 770: номер части на площадке; None — первая.
    pub no: Option<u32>,
    /// Решение 770: валюта вывода (cash_return_drift.rs own); None — основная валюта площадки.
    pub cur: Option<String>,
    pub clue: Clue,
    /// Начало сделки: раньше вывода быть не могло.
    pub since: DateTime<Utc>,
    /// Когда бот последний раз писал о сделке до перезапуска: день вывода, пока площадка не назвала точного времени.
    pub last: DateTime<Utc>,
}

impl Lost {
    /// Место части. Ошибок нет.
    pub fn spot(&self) -> Spot {
        Spot { at: self.from.clone(), no: self.no }
    }

    /// Когда ушёл вывод.
    pub fn at(&self) -> DateTime<Utc> {
        self.clue.sent.as_ref().map_or(self.last, |t| t.updated_at)
    }
}

/// Чем кончился вывод.
#[derive(Debug, Clone)]
pub enum Found {
    Credited(Relayed),
    /// Отправитель вывод отклонил или он откатился: деньги у отправителя.
    Back(String),
    /// Не доказано ни то, ни другое.
    Unknown(String),
}

/// Ответа ещё нет.
pub struct Wait {
    pub why: String,
    /// Идёт ли срок поиска: площадка ответила или выключена (ответа не будет). Справочник ещё не загружен, пароль не введён,
    /// нет связи — вопроса площадка не получила, срок стоит.
    pub counts: bool,
    /// Спрашивать больше незачем: площадка искать не умеет или подходит несколько выводов.
    pub never: bool,
    /// Секреты заперты: ответа не будет, пока не введут пароль.
    pub locked: bool,
    /// Ни ID, ни хеша не записано, а искать по номеру перевода площадка не умеет: о выводе не узнать никак.
    pub blind: bool,
}

/// Один вопрос о выводе. Принимает: ядро, вывод (узнанный след дописывается). Ошибки: Wait — ответа нет.
pub async fn ask(core: &Core, x: &mut Lost) -> Result<Found, Wait> {
    let off = [&x.from, &x.to].into_iter().any(|v| !crate::core::registry_sync::enabled(core, v));
    if !x.clue.known() {
        x.clue = trace::guess(core, x).map_err(|why| Wait { why, counts: off, never: false, locked: false, blind: false })?;
    }
    let key = |v: &VenueId| match &x.acc {
        Some(a) if crate::core::daily_venue::is_dex(core, &v.0) => format!("{}/{}", v.0, a.0),
        _ => v.0.clone(),
    };
    let (from, to) = (key(&x.from), key(&x.to));
    // Ни ID, ни хеша, ни своего ID запроса — остаётся номер перевода.
    let c = &x.clue;
    if c.sent.is_none() && c.tx.is_none() && c.ask.as_ref().is_some_and(|a| a.1.client_id.is_none()) {
        let from = end(core, &from).await.map_err(|e| wait(e, off))?;
        if !from.finds_withdrawal_by_transfer() {
            let why = format!("{}: искать вывод по номеру перевода площадка не умеет", x.from.0);
            return Err(Wait { why, counts: true, never: true, locked: false, blind: true });
        }
    }
    let way = Way { id: &x.relay, from: &from, to: &to };
    let seen = Mutex::new(x.clue.clone());
    let save = |new: &Clue| {
        trace::keep(core, &x.relay, |c| *c = new.clone());
        *lk(&seen) = new.clone();
    };
    let got = Box::pin(seek(core, &way, x.clue.clone(), save)).await;
    x.clue = lk(&seen).clone();
    match got {
        Ok(find::Found::Credited(t)) => Ok(Found::Credited(credited(core, x, &to, *t).await)),
        Ok(find::Found::Back(why)) => Ok(Found::Back(why)),
        Ok(find::Found::NotYet) => {
            let why = "ждём хеш вывода или зачисление".into();
            Err(Wait { why, counts: true, never: false, locked: false, blind: false })
        }
        Err(e) => Err(wait(e, off)),
    }
}

/// Ошибка запроса. Сбой часов, неразобранный ответ и прочее — временное; окончателен только NotApplicable. Принимает: ошибку,
/// выключена ли одна из площадок. Ошибок нет.
fn wait(e: GatewayError, off: bool) -> Wait {
    use ErrorCode as C;
    let unheard = matches!(
        e.code,
        C::SecretsLocked | C::VenueNotConnected | C::Timeout | C::Unreachable | C::RateLimited
    );
    let (never, locked) = (e.code == C::NotApplicable, e.code == C::SecretsLocked);
    Wait { counts: off || !unheard, never, locked, blind: false, why: e.message }
}

/// Зачислено: досыл на торговый счёт и итог перегона, как у обычного возврата (cash_return.rs relay_try). Ошибок нет.
async fn credited(core: &Core, x: &Lost, to: &str, t: Transfer) -> Relayed {
    let leg = Leg {
        deal: &x.relay,
        from: &x.from,
        to: &x.to,
        asset: &t.asset,
        network: t.network.clone(),
        tx: x.clue.tx.clone().unwrap_or_default(),
        started: x.since,
    };
    if let Ok(gw) = end(core, to).await {
        to_trading(core, &leg, &gw, &t).await;
    }
    let sent = x.clue.sent.as_deref();
    let net = core.inner.deps.gw.get(&x.from).await.is_ok_and(|g| g.use_net_withdrawal_budget());
    let fee = fee_usd(core, &x.relay, &x.from, &t.asset.ticker, sent.and_then(|s| s.fee.as_ref())).await;
    let (fee_usd, fee_note) = match fee {
        Ok(v) => (v, None),
        Err(e) => (None, Some(format!("отдельную затрату возврата не удалось оценить ({e})"))),
    };
    let out = sent.filter(|_| net).map_or(x.qty, |s| s.amount);
    Relayed { sent: out, credited: t.amount, fee_usd, fee_note }
}
