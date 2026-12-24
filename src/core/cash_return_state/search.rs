//! Файл: core/cash_return_state/search.rs
//! Что делает: решение 624 — дошёл ли вывод возврата USDT, прерванного перезапуском. Поиск — общий с переводами вне сделки
//! (cash_transfer/find.rs seek: отправитель → хеш → зачисление у получателя); здесь — круги опроса и срок. Только читает.
//! Шаг — risk.outcome_poll_s отправителя (не задан — venue.status_poll_ms), срок — больший из transfer.max_time_s получателя и
//! risk.outcome_max_s отправителя; пока секреты не разблокированы, срок не идёт. Площадка искать не умеет — сразу «не доказано».
//! Кто вызывает: restart.rs. От чего зависит: cash_transfer/find.rs, trace.rs, transfer_credit.rs (to_trading),
//! deal_return_cost.rs (fee_usd), daily_venue.rs, settings.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::cash_transfer::clue::Clue;
use crate::core::cash_transfer::find::{self, Way, end, seek};
use crate::core::deal_return_cost::{Relayed, fee_usd};
use crate::core::engine::{Core, lk};
use crate::core::transfer_credit::{Leg, to_trading};
use crate::core::types::{ChainId, DexAccountId, Transfer, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::settings::read::At;
use crate::storage::journal::Level;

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
    pub clue: Clue,
    /// Начало сделки: раньше вывода быть не могло.
    pub since: DateTime<Utc>,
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

/// Ответа ещё нет: причина; ждём ли секретов; ответа не будет.
struct Wait {
    why: String,
    locked: bool,
    never: bool,
}

impl From<String> for Wait {
    fn from(why: String) -> Self {
        Self { why, locked: false, never: false }
    }
}

struct Item {
    lost: Lost,
    started: Instant,
    last: String,
}

/// Круги поиска по списку выводов.
pub struct Rounds {
    left: Vec<Item>,
    pause: Option<Duration>,
}

impl Rounds {
    pub fn new(list: Vec<Lost>) -> Self {
        let item = |lost| Item { lost, started: Instant::now(), last: String::new() };
        Self { left: list.into_iter().map(item).collect(), pause: None }
    }

    /// Следующий круг: по одному вопросу о каждом выводе. Возвращает: выясненные (может быть пусто); None — искать нечего.
    pub async fn next(&mut self, core: &Core) -> Option<Vec<(Lost, Found)>> {
        if self.left.is_empty() {
            return None;
        }
        if let Some(p) = self.pause.take() {
            tokio::time::sleep(p).await;
        }
        let mut out = vec![];
        for mut x in std::mem::take(&mut self.left) {
            let w = match Box::pin(ask(core, &mut x.lost)).await {
                Ok(f) => {
                    out.push((x.lost, f));
                    continue;
                }
                Err(w) => w,
            };
            if crate::core::reject_shape::changed(&mut x.last, &w.why, false) {
                let text = format!("Перевод {}: дошёл ли после перезапуска, пока не выяснено — {}", x.lost.relay, w.why);
                core.inner.deps.log(Level::Info, "core.usdt_return", Some(&x.lost.from.0), text, None).await;
            }
            if w.locked {
                x.started = Instant::now();
            }
            match terms(core, &x.lost).filter(|(_, max)| !w.never && x.started.elapsed() < *max) {
                Some((step, _)) => {
                    self.pause = Some(self.pause.map_or(step, |p| p.min(step)));
                    self.left.push(x);
                }
                None => out.push((x.lost, Found::Unknown(w.why))),
            }
        }
        Some(out)
    }
}

/// Шаг и срок поиска (см. шапку). None — не заданы.
fn terms(core: &Core, x: &Lost) -> Option<(Duration, Duration)> {
    let int = |name: &str, v: &VenueId, coin: Option<&str>| {
        core.inner.deps.settings.integer(name, At { venue: Some(&v.0), coin }).ok()
    };
    let poll = int("risk.outcome_poll_s", &x.from, None).map(Duration::from_secs);
    let step = poll.or_else(|| int("venue.status_poll_ms", &x.from, None).map(Duration::from_millis))?;
    let coin = x.clue.coins.as_ref().map(|c| crate::core::coin_key::scope_id(&c.0));
    let max = int("transfer.max_time_s", &x.to, coin.as_deref()).max(int("risk.outcome_max_s", &x.from, None))?;
    Some((step, Duration::from_secs(max)))
}

/// Один вопрос о выводе. Принимает: ядро, вывод (узнанный след дописывается). Ошибки: Wait — ответа нет.
async fn ask(core: &Core, x: &mut Lost) -> Result<Found, Wait> {
    if !x.clue.known() {
        x.clue = trace::guess(core, x)?;
    }
    let key = |v: &VenueId| match &x.acc {
        Some(a) if crate::core::daily_venue::is_dex(core, &v.0) => format!("{}/{}", v.0, a.0),
        _ => v.0.clone(),
    };
    let (from, to) = (key(&x.from), key(&x.to));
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
        Ok(find::Found::NotYet) => Err(Wait::from("вывод или зачисление ещё не видны".to_string())),
        Err(e) => Err(wait(x, e)),
    }
}

/// Ошибка запроса: ждать ли дальше. По номеру перевода ищет не каждая площадка — её отказ окончателен.
fn wait(x: &Lost, e: GatewayError) -> Wait {
    let by_deal = x.clue.sent.is_none() && x.clue.tx.is_none();
    Wait {
        locked: e.code == ErrorCode::SecretsLocked,
        never: e.code == ErrorCode::NotApplicable || (by_deal && e.code == ErrorCode::BadResponse),
        why: e.message,
    }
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
    let fee = fee_usd(core, &x.from, &t.asset.ticker, sent.and_then(|s| s.fee.as_ref())).await;
    let (fee_usd, fee_note) = match fee {
        Ok(v) => (v, None),
        Err(e) => (None, Some(format!("отдельную затрату возврата не удалось оценить ({e})"))),
    };
    let out = sent.filter(|_| net).map_or(x.qty, |s| s.amount);
    Relayed { sent: out, credited: t.amount, fee_usd, fee_note }
}
