//! Файл: venues/bsc_dex/node/head_poll.rs (модуль heads::head_poll)
//! Что делает: решение 616 (Ф1 решения 579) — один опрос узла на две головы площадки. В режиме П (Площадка без рынка)
//! живут Parts.heads и голова вселенной (Universe.heads); раньше каждая опрашивала eth_blockNumber сама. Теперь:
//! - ведущая (Parts.heads, задача Площадки — run_lead) опрашивает узел и после каждого круга отдаёт ведомой номер и время
//!   блока: сперва время, потом номер — читатель новой головы не идёт за временем к узлу лишний раз;
//! - ведомая (голова вселенной), пока ведущая работает (led), узел не опрашивает и тревогу «блок не растёт» не шагает;
//!   ведущая остановилась (выход из П, отмена задачи) — отметка снята сторожем Lead, ведомая со следующего круга (не позже
//!   bsc.blocks_poll_ms) опрашивает сама, как раньше;
//! - Ambient (хеш и время latest одним вызовом): хеш нужен реестру любой из двух голов — вызов один, получают обе;
//! - тревога (node/head_stall.rs) у пары одна — общий Stall: своя голова вселенной вне П тоже шлёт «блок не растёт» и отбой,
//!   а начатая одной головой тревога снимается другой; одновременно шагает только та, что опрашивает.
//!
//! Одиночная голова (рынок, тесты) — прежний опрос. Отдача — под сторожем Follow: ведомая без своей задачи (служба
//! вселенной не идёт) ничего не получает, её свежесть не подделывается.
//! Кто вызывает: node/heads.rs (run — poll, led, follow), place_pools.rs (run_lead), parts_universe.rs (paired).
//! От чего зависит: ctx.rs, node/{rpc, head_age, head_stall}.rs, pools/registry.rs (Ambient).
//! Настройки: нет своих.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use alloy_primitives::U64;
use chrono::Utc;
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::super::ctx::Ctx;
use super::super::super::pools::registry::Registry;
use super::super::super::quote::white_state;
use super::super::head_age::{BlockTime, time_of_new_head};
use super::super::rpc;
use super::{Head, Heads};

/// Связь голов площадки (поле Heads.pair): у одиночной пусто. Дешёво клонируется.
#[derive(Clone, Default)]
pub(super) struct Pair {
    /// Ведомая голова (ставится один раз — Heads::paired).
    follower: Arc<OnceLock<Heads>>,
    /// Ведущая работает задачей Площадки (run_lead).
    leading: Arc<AtomicUsize>,
    /// Ведомая: отметка её ведущей. None — голова не ведомая.
    lead: Option<Arc<AtomicUsize>>,
    /// У ведомой идёт своя задача (Heads::run).
    running: Arc<AtomicUsize>,
}

/// Отметка «задача идёт»: снимается при любом конце, в том числе отмене задачи. Счёт, а не да/нет: отменённая задача
/// прежнего сеанса может закончиться позже старта новой.
pub(super) struct Mark(Arc<AtomicUsize>);

impl Mark {
    fn on(flag: &Arc<AtomicUsize>) -> Mark {
        flag.fetch_add(1, Ordering::AcqRel);
        Mark(flag.clone())
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Heads {
    /// Та же голова со своим замком чтения времени блока (решение 640-а, uni_runtime.rs): память и подписчики общие. Ошибок нет.
    pub(in crate::venues::bsc_dex) fn apart(&self) -> Heads {
        Heads { flight: Arc::default(), ..self.clone() }
    }

    /// Что делает: ведомая голова этой (вселенная площадки): свой реестр, общая тревога. Принимает: реестр вселенной.
    /// Возвращает: ведомую (повторный вызов — она же). Ошибок нет.
    pub(crate) fn paired(&self, registry: Registry) -> Heads {
        let make = || Heads {
            stall: self.stall.clone(),
            pair: Pair { lead: Some(self.pair.leading.clone()), ..Default::default() },
            ..Heads::with_registry(registry)
        };
        self.pair.follower.get_or_init(make).clone()
    }

    /// Что делает: Heads::run ведущей (задача Площадки в П): пока идёт, ведомая узел не опрашивает. Ошибок нет.
    pub async fn run_lead(self, ctx: Ctx) {
        let _lead = Mark::on(&self.pair.leading);
        self.run(ctx).await;
    }

    /// Что делает: отметка «задача этой головы идёт» на время run. Ошибок нет.
    pub(super) fn follow(&self) -> Mark {
        Mark::on(&self.pair.running)
    }

    /// Что делает: эту голову сейчас ведёт другая (узел опрашивает она). Ошибок нет.
    pub(super) fn led(&self) -> bool {
        self.pair.lead.as_ref().is_some_and(|l| l.load(Ordering::Acquire) > 0)
    }

    /// Что делает: круг ведомой. Номера ещё нет (задача только что пошла) — один свой опрос сразу, а не ожидание круга
    /// ведущей: иначе круги и обмен до одного bsc.blocks_poll_ms отказывали бы «нет данных о блоках». Сбой — молча: номер
    /// отдаст ведущая, о сбоях узла пишет она. Ошибок нет.
    pub(super) async fn led_round(&self, ctx: &Ctx, every: std::time::Duration) {
        if self.latest().is_none() {
            let _ = self.poll(ctx).await;
        }
        tokio::time::sleep(every).await;
    }

    /// Что делает: ведомая, которой отдавать (эта голова ведёт, у ведомой идёт задача). Ошибок нет.
    fn fed(&self) -> Option<&Heads> {
        let f = (self.pair.leading.load(Ordering::Acquire) > 0).then(|| self.pair.follower.get())??;
        (f.pair.running.load(Ordering::Acquire) > 0).then_some(f)
    }

    /// Что делает: реестр этой головы с подписанными Ambient-рынками. Ошибок нет.
    fn ambient(&self) -> Option<&Registry> {
        self.registry.as_ref().filter(|r| r.watches_ambient())
    }

    /// Что делает: один круг опроса — номер блока (или latest целиком для Ambient) и отдача ведомой. Ошибки: узел.
    pub(super) async fn poll(&self, ctx: &Ctx) -> GatewayResult<()> {
        let fed = self.fed();
        if self.ambient().or_else(|| fed?.ambient()).is_none() {
            let n = rpc::call_unpaced::<U64>(ctx, "eth_blockNumber", json!([])).await?;
            if self.observe(n.to()) {
                time_of_new_head(self, ctx, n.to()).await;
            }
            if let Some(f) = fed {
                f.take(self);
            }
            return Ok(());
        }
        let both = || std::iter::once(self).chain(fed);
        let latest = json!(["latest", false]);
        match rpc::call_unpaced::<white_state::Head>(ctx, "eth_getBlockByNumber", latest).await {
            Ok(h) => both().for_each(|x| x.take_latest(&h)),
            Err(e) => {
                both().filter_map(Heads::ambient).for_each(|r| {
                    r.ambient_head(None);
                });
                return Err(e);
            }
        }
        Ok(())
    }

    /// Что делает: новая голова ведущей — ведомой: время раньше номера; не новее своей — ничего. Ошибок нет.
    fn take(&self, lead: &Heads) {
        if let Some((n, t)) = lead.time_raw() {
            self.remember_time(n, t);
        }
        if let Some(h) = lead.latest()
            && self.latest().is_none_or(|mine| mine.number < h.number)
        {
            self.tx.send_replace(Some(h));
        }
    }

    /// Что делает: блок latest целиком. Реестр с Ambient — смена хеша решает (реорг того же номера — тоже новая голова);
    /// без него — как номер из опроса, но время уже известно. Ошибок нет.
    fn take_latest(&self, head: &white_state::Head) {
        let (number, secs) = (head.number.to(), head.timestamp.to::<u64>());
        let time = BlockTime { secs, millis: secs.saturating_mul(1000) };
        let Some(reg) = self.ambient() else {
            self.remember_time(number, time);
            self.observe(number);
            return;
        };
        if reg.ambient_head(Some((number, head.hash))) {
            *self.time.lock().unwrap_or_else(|p| p.into_inner()) = Some((number, time));
            let received_at =
                self.latest().filter(|h| h.number >= number).map_or_else(Utc::now, |h| h.received_at);
            self.tx.send_replace(Some(Head { number, received_at }));
        }
    }
}
