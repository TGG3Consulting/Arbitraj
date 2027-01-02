//! Файл: core/cash_swap/resolve.rs
//! Что делает: решение 770, проект 6.5 и 6.6 — ордер обмена отправлен, а итога нет.
//! - Живой процесс только ищет: его запрос может ещё быть в пути, поэтому нового ордера он не ставит, сколько бы ни прошло. Спрашивает биржу по номеру ордера и своему
//!   ID раз в risk.outcome_poll_s (не задана — venue.order_poll_ms). Не нашёл за risk.outcome_max_s (не задана — дважды) — зовёт человека и ищет дальше.
//! - После перезапуска ордер прежнего процесса без номера можно признать несуществующим. Нужны все условия: биржа называет сроки (order_proof); счёт тот же, что при
//!   отправке; вышел срок, в который биржа ещё приняла бы запрос, — от более позднего: отправка или запуск этого процесса; после него два ответа подряд «ордера нет»
//!   (find_order), полученные, пока биржа ещё помнит такие ID. Тогда обмен идёт заново. Хоть одного нет — человек, а поиск продолжается.
//!
//! Сбой чтения, лимит и неясный ответ — не «нет»: счёт ответов начинается сначала. Ключ сменён — на другом счёте ничего не спрашиваем.
//! Кто вызывает: run.rs; Hunt и ask — ещё wallet.rs. От чего зависит: gateway/contract.rs (find_order, resolve_trade, order_proof, swap_account), outcome_resolve.rs (definitive), send.rs.
//! Настройки: risk.outcome_poll_s, risk.outcome_max_s, venue.order_poll_ms (по бирже).

use std::time::{Duration, Instant};

use chrono::{DateTime, TimeDelta, Utc};

use crate::core::cash_return_state::{Account, Change, Swap};
use crate::core::engine::Core;
use crate::core::types::VenueId;
use crate::gateway::contract::Venue;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::order_proof::{OrderFound, OrderProof};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::run::{Key, LOG, Local, call, client, edit, read, rest, same};
use super::wake::Event;
use super::send;

/// Что бот делает, пока человек не решил.
pub(super) const SEARCH: &str = "бот ищет ордер дальше, нового не ставит";

/// Поиск одного ордера.
pub(super) struct Hunt {
    started: Instant,
    /// Ордер прежнего процесса, и пока можно доказать, что его не было.
    provable: bool,
    /// Почему доказать нельзя: тогда человека зовём сразу после первого «не найден».
    hopeless: Option<String>,
    /// Ответов «нет» подряд после срока.
    absent: u32,
    /// Сколько раз не нашли.
    pub(super) missed: u32,
    last: String,
}

/// Ищет ордер `sent`, пока шаг не сменится. `past` — его отправил прежний процесс. Возвращает: true — обмен идёт дальше; false — искать нечем, решает человек.
/// Ошибок нет.
pub(super) async fn follow(core: &Core, key: &Key, sent: &Change, past: bool, local: &mut Local) -> bool {
    let mut hunt = Hunt { provable: past, ..Hunt::new() };
    // Отметка — до ордера (её взяла попытка), а после перезапуска — до первого вопроса: смена правил, пока ордер искали, не теряется.
    let ticket = local.ticket.take().unwrap_or_else(|| send::ticket(core, sent));
    // Ордер этого процесса адаптер только что искал сам: первый вопрос — после паузы.
    let mut now = past;
    loop {
        if !std::mem::replace(&mut now, false) {
            rest(core, &sent.at).await;
        }
        let Some(c) = read(core, key).filter(|c| same(c, sent)) else { return true };
        let Swap::Sent { req, pending, order_id, at, window_ms, account, .. } = &c.step else { return true };
        let x = match core.inner.deps.gw.get(&c.at).await {
            Ok(x) => x,
            Err(e) => {
                hunt.lost(core, key, &c, &e).await;
                continue;
            }
        };
        match whose(x.as_ref(), account.as_ref(), client(&c.step).unwrap_or_default()) {
            Whose::Same => {}
            Whose::Locked => continue,
            Whose::Other => {
                ask(core, key, &c, "ключ биржи сменён после отправки ордера — на другом счёте его не найти", "верните прежний ключ или решите сами").await;
                let (s, on) = (&core.inner.swaps, [Event::Secrets]);
                let ticket = s.ticket(&on);
                // Ключ могли вернуть, пока писали.
                if matches!(whose(x.as_ref(), account.as_ref(), client(&c.step).unwrap_or_default()), Whose::Other) {
                    s.until(&ticket, &on, None).await;
                }
                now = true;
                continue;
            }
            Whose::Unknown if hunt.provable => hunt.give_up("на каком счёте стоял ордер, неизвестно"),
            Whose::Unknown => {}
        }
        if hunt.provable && order_id.is_none() {
            let asked = Utc::now();
            let proof = x.order_proof();
            let answer = match proof {
                Some(_) => x.find_order(pending, *at).await,
                None => Err(GatewayError::new(ErrorCode::NotApplicable, None, "биржа не называет, сколько принимает запрос и помнит ID")),
            };
            match (answer, proof) {
                (Ok(OrderFound::There(id)), _) => {
                    // Дальше — по номеру: поиск по своему ID у части бирж живёт два часа.
                    send::named(core, key, &c, &id).await;
                    now = true;
                    continue;
                }
                (Ok(OrderFound::Absent), Some(p)) => match hunt.no_order(&p, *at, *window_ms, core.inner.swaps.born, asked) {
                    Absent::Proven => {
                        local.same_id = p.same_id.then(|| req.client_id.clone()).flatten();
                        again(core, key, &c).await;
                        return true;
                    }
                    Absent::Early => continue,
                    Absent::Late => hunt.give_up("биржа уже не помнит такие ID ордеров"),
                },
                (Err(e), _) if e.code == ErrorCode::NotApplicable => hunt.give_up(&e.message),
                (Err(e), _) => {
                    hunt.absent = 0;
                    hunt.failed(core, key, &c, &e).await;
                    if hunt.over(core, &c.at) {
                        ask(core, key, &c, &format!("биржа не отвечает об ордере: {}", e.message), SEARCH).await;
                    }
                    continue;
                }
                (Ok(OrderFound::Absent), None) => {}
            }
        }
        let by = order_id.as_ref().map_or_else(|| (**pending).clone(), |id| pending.with_ref(id));
        match x.resolve_trade((**req).clone(), &by).await {
            Ok(Some(r)) => {
                if let Some(stop) = send::settled(core, key, &c, &r, local).await {
                    send::rest(core, key, &ticket, stop).await;
                }
                return true;
            }
            Ok(None) => hunt.missed += 1,
            Err(e) if crate::core::outcome_resolve::definitive(&e) => {
                let stop = send::rejected(core, key, &c, &e, local).await;
                local.answered();
                send::rest(core, key, &ticket, stop).await;
                return true;
            }
            Err(e) if e.code == ErrorCode::NotApplicable => {
                ask(core, key, &c, &e.message, "автоматически его не найти — проверьте ордер на бирже").await;
                return false;
            }
            Err(e) => hunt.failed(core, key, &c, &e).await,
        }
        if let Some(why) = hunt.hopeless.clone().filter(|_| hunt.missed > 0) {
            ask(core, key, &c, &why, SEARCH).await;
        } else if hunt.over(core, &c.at) {
            ask(core, key, &c, "биржа ордер не находит", SEARCH).await;
        }
    }
}

/// Чей счёт сейчас у адаптера.
pub(super) enum Whose {
    Same,
    Other,
    /// Биржа счёт не называет или при отправке он не записан.
    Unknown,
    /// Секреты закрыты: узнаем позже.
    Locked,
}

pub(super) fn whose(x: &dyn Venue, was: Option<&Account>, id: &str) -> Whose {
    match (x.swap_account(), was) {
        (Ok(print), Some(was)) if Account::of(&print, id) == *was => Whose::Same,
        (Ok(_), Some(_)) => Whose::Other,
        (Err(e), _) if e.code == ErrorCode::SecretsLocked => Whose::Locked,
        (Err(_), Some(_)) => Whose::Other,
        (_, None) => Whose::Unknown,
    }
}

/// Что значит ответ «ордера нет».
pub(super) enum Absent {
    /// Рано или это первый такой ответ.
    Early,
    Proven,
    /// Биржа таких ID уже не помнит: ответ ничего не значит.
    Late,
}

impl Hunt {
    /// Поиск ордера, о котором доказывать нечего. Ошибок нет.
    pub(super) fn new() -> Hunt {
        Hunt { started: Instant::now(), provable: false, hopeless: None, absent: 0, missed: 0, last: String::new() }
    }

    /// Доказать нельзя: дальше обычный поиск, человека — после первого «не найден». Ошибок нет.
    fn give_up(&mut self, why: &str) {
        self.provable = false;
        self.hopeless = Some(why.to_string());
    }

    /// Биржа ответила «ордера нет». Принимает: её сроки, когда отправлен, записанное окно подписи, запуск процесса, когда спросили. Ошибок нет.
    pub(super) fn no_order(&mut self, p: &OrderProof, sent: DateTime<Utc>, window: Option<u64>, born: DateTime<Utc>, asked: DateTime<Utc>) -> Absent {
        let ms = |x: u64| TimeDelta::milliseconds(i64::try_from(x).unwrap_or(i64::MAX / 2));
        // Память считаем до ответа, а не до вопроса: пока биржа отвечала, срок мог выйти.
        if Utc::now() >= sent + ms(p.memory_ms) {
            return Absent::Late;
        }
        // Окно — большее из записанного и нынешнего: настройку могли уменьшить после отправки.
        let window = window.unwrap_or_default().max(p.window_ms);
        if asked < sent.max(born) + ms(window) + ms(p.lead_ms) {
            self.absent = 0;
            return Absent::Early;
        }
        self.absent += 1;
        if self.absent < 2 { Absent::Early } else { Absent::Proven }
    }

    /// Сбой запроса: в журнал — один раз на причину. Вопрос до биржи не дошёл — не попытка. Ошибок нет.
    pub(super) async fn failed(&mut self, core: &Core, key: &Key, c: &Change, e: &GatewayError) {
        if !matches!(e.code, ErrorCode::SecretsLocked | ErrorCode::Unreachable | ErrorCode::RateLimited | ErrorCode::VenueNotConnected) {
            self.missed += 1;
        }
        if crate::core::reject_shape::changed(&mut self.last, &e.message, e.code == ErrorCode::RateLimited) {
            let text = format!("Сделка {}: ордер обмена {} на {} пока не выяснен — {}", key.deal, client(&c.step).unwrap_or_default(), c.at.0, e.message);
            core.inner.deps.log(Level::Warn, LOG, Some(&c.at.0), text, None).await;
        }
    }

    /// Спросить об ордере не вышло: как failed, а вышел срок — человек. Площадки нет — тоже попытка: сама она может и не появиться. Ошибок нет.
    pub(super) async fn lost(&mut self, core: &Core, key: &Key, c: &Change, e: &GatewayError) {
        self.failed(core, key, c, e).await;
        self.missed += u32::from(e.code == ErrorCode::VenueNotConnected);
        if self.over(core, &c.at) {
            ask(core, key, c, &format!("об ордере не спросить: {}", e.message), SEARCH).await;
        }
    }

    /// Пора звать человека: вышел risk.outcome_max_s, а без него — не нашли дважды. Ошибок нет.
    pub(super) fn over(&self, core: &Core, v: &VenueId) -> bool {
        let max = core.inner.deps.settings.integer("risk.outcome_max_s", At { venue: Some(&v.0), coin: None });
        max.map_or(self.missed >= 2, |max| self.started.elapsed() >= Duration::from_secs(max))
    }
}

/// Зовёт человека — один раз на ордер; поиск идёт дальше. Ошибок нет.
pub(super) async fn ask(core: &Core, key: &Key, c: &Change, why: &str, next: &str) {
    if !matches!(&c.step, Swap::Sent { ask: None, .. }) {
        return;
    }
    let text = why.to_string();
    let put = edit(core, key, c, |d, x| {
        if let Swap::Sent { ask, .. } = &mut x.step {
            d.note(format!("Обмен на {}: исход ордера неизвестен — {text}", crate::notify::human::venue(&x.at.0)));
            *ask = Some(text);
        }
    });
    if put.await.is_some() {
        call(core, key, c, why, next).await;
    }
}

/// Ордера не было — обмен идёт заново. Ошибок нет.
async fn again(core: &Core, key: &Key, c: &Change) {
    edit(core, key, c, |d, x| {
        d.note(format!("Обмен на {}: ордер до перезапуска на биржу не попал — ставим заново", crate::notify::human::venue(&x.at.0)));
        x.step = Swap::Ready { why: None };
    })
    .await;
    send::idle(core, c);
    let text = format!("Сделка {}: ордера обмена {} на {} не было — биржа ответила «нет» дважды после срока запроса", key.deal, client(&c.step).unwrap_or_default(), c.at.0);
    core.inner.deps.log(Level::Info, LOG, Some(&c.at.0), text, None).await;
}
