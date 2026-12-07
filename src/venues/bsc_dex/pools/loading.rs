//! Файл: venues/bsc_dex/pools/loading.rs
//! Что делает: какие пулы подписки найдены и проверены, но их состояние ещё не прочитано (решение 61), и сообщение
//! ядру списка их монет (MarketEvent::PoolsLoading — полный список, только при изменении). Так ядро отличает «пулы
//! найдены, загружаются» от «пула с USDT нет». Пул уходит из списка, когда прочитан или окончательно не прочитался
//! (dex.pool_load_retries исчерпаны — дальше он «недостоверен», а не «загружается»); исключённый из сделок (ban) не
//! считается. Новая подписка (пулы сняты с подписки, resubscribe.rs) — новый список (parts.rs: Pools на подписку),
//! его первая отправка заменяет прежний у ядра.
//! Живой бот 29.11.2026 (base_dex, f9c83908): пул, исчерпавший dex.pool_load_retries по отметке неудач решения 339
//! (load_spent.rs), «загружается» не считается — ни в pending, ни в stuck_only, ни в reading, ни в списке ядру — где бы
//! он ни ждал следующего чтения (очередь повтора на паузе, приём пачки после переподключения, новая подписка). Кроме
//! «застрявшего» (ждёт незаданную настройку): он в stuck_only, reading и списке ядру — как раньше, но монету в pending
//! не держит (живой бот 29.11.2026, rest_15): иначе монета, у которой все пулы ждут незаданную dex.* вида, вечно висела
//! «пулы монеты ещё загружаются». Вместо этого — причина «ждёт настройку <имя> у пула X» (awaiting; check/tax_pass.rs).
//! Кто вызывает: pools/market.rs (стартовые пачки), attach.rs (найденные позже), reload.rs (прочитан / не прочитан).
//! От чего зависит: listen.rs (Pools: канал событий ядра), load_spent.rs, gateway/events.rs.
//! Настройки: через load_spent.rs — dex.pool_load_retries (читается, своих нет).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use alloy_primitives::Address;

use crate::core::types::PoolRef;
use crate::gateway::events::MarketEvent;

use super::discover::Found;
use super::listen::Pools;

/// Пулы, ждущие первого чтения, по подписке. Дешёво клонируется; на новую подписку — новый (parts.rs).
#[derive(Clone, Default)]
pub struct Loading {
    inner: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// Пул → (монета, «застрял»: имя незаданной настройки, которую пул ждёт и без которой не читается; None — читается).
    pools: HashMap<PoolRef, (Address, Option<String>)>,
    /// Последний отправленный ядру список монет.
    sent: Option<BTreeSet<Address>>,
}

impl Loading {
    /// Пулы ждут первого чтения. Ошибок нет.
    pub fn add<'a>(&self, list: impl IntoIterator<Item = &'a Found>) {
        let mut s = self.inner.lock().unwrap_or_else(|x| x.into_inner());
        for f in list {
            s.pools.insert(f.reference.clone(), (f.coin, None));
        }
    }

    /// Сколько пулов монеты ещё ждут первого чтения (исключённые из сделок, окончательно не прочитанные —
    /// load_spent.rs — и «застрявшие» — ждут незаданную настройку, awaiting — не считаются). Принимает: окружение,
    /// адрес монеты. Ошибок нет.
    pub fn pending(&self, p: &Pools, coin: Address) -> usize {
        let limit = super::load_spent::limit(p);
        let s = self.inner.lock().unwrap_or_else(|x| x.into_inner());
        s.pools
            .iter()
            .filter(|(r, (c, stuck))| *c == coin && stuck.is_none() && counts(p, r, false, limit))
            .count()
    }

    /// «Застрявший» пул монеты и настройка, которую он ждёт (первый по порядку ссылки — итог стабилен между
    /// проходами). None — у монеты таких нет. Принимает: окружение, монету. Ошибок нет.
    pub fn awaiting(&self, p: &Pools, coin: Address) -> Option<(PoolRef, String)> {
        let s = self.inner.lock().unwrap_or_else(|x| x.into_inner());
        s.pools
            .iter()
            .filter(|(r, (c, _))| *c == coin && p.ctx.index.banned(r).is_none())
            .filter_map(|(r, (_, stuck))| stuck.as_ref().map(|w| (r.clone(), w.clone())))
            .min_by(|a, b| format!("{:?}", a.0).cmp(&format!("{:?}", b.0)))
    }

    /// Все ли ждущие пулы монеты «застряли» (ждут незаданную настройку). Нет ждущих — false. Такая монета сводку
    /// первого прохода не держит (check/tax_wait.rs), монета с реально читающимися пулами — держит. Ошибок нет.
    pub fn stuck_only(&self, p: &Pools, coin: Address) -> bool {
        let limit = super::load_spent::limit(p);
        let s = self.inner.lock().unwrap_or_else(|x| x.into_inner());
        let mut mine = s
            .pools
            .iter()
            .filter(|(r, (c, stuck))| *c == coin && counts(p, r, stuck.is_some(), limit))
            .peekable();
        mine.peek().is_some() && mine.all(|(_, (_, stuck))| stuck.is_some())
    }

    /// Читается ли сейчас хоть один пул (ждёт первого чтения, не застрял, не исключён из сделок). Пока читается —
    /// сводки первого прохода сверки с квотером и крючков не отправляются (check/fresh.rs). Ошибок нет.
    pub fn reading(&self, p: &Pools) -> bool {
        let limit = super::load_spent::limit(p);
        let s = self.inner.lock().unwrap_or_else(|x| x.into_inner());
        s.pools
            .iter()
            .any(|(r, (_, stuck))| stuck.is_none() && counts(p, r, false, limit))
    }

    /// Пул «застрял» (ждёт незаданную настройку `setting`) или снова читается (None). Флаг сменился — сигнал «пул готов»: сводки
    /// первого прохода (налоги — check/tax_wait.rs, квотер и крючки — check/fresh.rs) пересчитываются сразу, а не по
    /// таймеру цикла. Пула нет в списке — ничего. Ошибок нет.
    pub fn stuck(&self, p: &Pools, r: &PoolRef, stuck: Option<String>) {
        let changed = match self
            .inner
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .pools
            .get_mut(r)
        {
            Some(e) if e.1 != stuck => {
                // Смена «застрял / читается» — сигнал; смена только имени настройки — без сигнала.
                let flip = e.1.is_some() != stuck.is_some();
                e.1 = stuck;
                flip
            }
            _ => false,
        };
        if changed {
            p.signals.pool_ready();
        }
    }

    /// Пул прочитан или окончательно не прочитался. Ошибок нет.
    pub fn done(&self, r: &PoolRef) {
        self.inner
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .pools
            .remove(r);
    }

    /// Сообщает ядру список монет, если он изменился с прошлого раза. Пулы, исключённые из сделок проверкой «кто
    /// меняет» (directory ban), не считаются: они больше не грузятся для торговли; окончательно не прочитанные
    /// (load_spent.rs) — тоже: они «недостоверны», а не «загружаются». Канал полон — ждём места
    /// (send().await), отправка не теряется. Ошибок нет: канал закрыт — слушать некому.
    pub async fn publish(&self, p: &Pools) {
        let limit = super::load_spent::limit(p);
        let now: BTreeSet<Address> = {
            let s = self.inner.lock().unwrap_or_else(|x| x.into_inner());
            s.pools
                .iter()
                .filter(|(r, (_, stuck))| counts(p, r, stuck.is_some(), limit))
                .map(|(_, (c, _))| *c)
                .collect()
        };
        if self
            .inner
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .sent
            .as_ref()
            == Some(&now)
        {
            return;
        }
        let ev = MarketEvent::PoolsLoading {
            venue: p.ctx.venue(),
            coins: now.iter().copied().collect(),
        };
        // Пулы монет дочитались (или брошены) — монеты, ждущие своих пулов, проверяются сразу (check/tax_cycle.rs).
        p.signals.pool_ready();
        // Закрытый канал — ядру больше не нужно; список всё равно считается отправленным.
        let _ = p.out.send(ev).await;
        self.inner.lock().unwrap_or_else(|x| x.into_inner()).sent = Some(now);
    }
}

/// Что делает: считается ли пул списка «загружается»: не исключён из сделок (directory ban) и не окончательно не
/// прочитан (load_spent.rs; «застрявший» — ждёт незаданную настройку — считается как раньше). Принимает: окружение,
/// ссылку, флаг «застрял», предел load_spent::limit. Ошибок нет.
fn counts(p: &Pools, r: &PoolRef, stuck: bool, limit: Option<u64>) -> bool {
    p.ctx.index.banned(r).is_none() && (stuck || !super::load_spent::spent_at(p, r, limit))
}
