//! Файл: venues/bsc_dex/universe_link.rs
//! Что делает: решения 563, 570 (этап 2б DEX ↔ DEX; 4.1.4 проекта «Голова и лента», Г-11, Б1 п. 2, В3):
//! - MarketLink / LinkCell (поле Parts.market_link) — голова и лента рыночной подписки: подписка на рынок публикует их
//!   после старта (resubscribe.rs — publish) и снимает при остановке (clear). Служба вселенной при опубликованной связи
//!   берёт ОБЩИЕ голову и ленту (своих не заводит — нагрузка на узел не удваивается; свои фильтры в ту же ленту), без
//!   связи (экземпляр без бирж) — свои (Universe.heads, Universe.lag, лента Feed::with_lag). Пересоздание подписки на
//!   рынок (новая лента) — служба пересобирает сеанс слушателей на новую ленту;
//! - quoting_of — окружение котировки и сделки цикла на вселенной: реестр, итоги, токены и промежуточные вселенной,
//!   ОЧЕРЕДЬ — рыночная (trade_ctx: класс Trade, не очередь служб — В3);
//! - cycle_quoting / cycle_env — котировка и окружение отправки циклов DEX ↔ DEX (venue.rs dex_cycles, dex_cycle_quote,
//!   dex_cycle_trade, dex_dry_cycle):
//!   этап 5 — служба вселенной идёт (live: свой сеанс или включённый и запущенный фоновый граф вселенной) — на
//!   вселенной в ОБОИХ экземплярах
//!   (голова своя при Universe.own, иначе рыночная; с биржами — засев рыночным реестром, глубина peer-пулов из книги
//!   рынка — Rates::new_split, З1); служба не идёт — Parts::quoting(), как раньше (суд С-5-1, Б1).
//!
//! - cex_configured — режим «с биржами / без бирж» по конфигурации (суд по review-2b, небл.).
//! - этап 7 (суд С-7-1, Б1): live — ещё и «вселенная готова считать» (universe_ready.rs).
//!
//! Кто вызывает: resubscribe.rs, pools/universe_live.rs, venue.rs.
//! От чего зависит: parts.rs, parts_universe.rs, universe_ready.rs, node/{heads, receipts, events_lag}.rs, pools/listen.rs,
//! quote/mod.rs.
//! Настройки: нет.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::watch;

use super::node::events_lag::EventsLag;
use super::node::heads::Heads;
use super::node::receipts::Feed;
use super::parts::Parts;
use super::parts_universe::Universe;
use super::pools::listen::Pools;
use super::quote::Quoting;

/// Голова и лента рыночной подписки (Б1 п. 2): у вселенной в экземпляре с биржами — общие.
#[derive(Clone)]
pub struct MarketLink {
    pub heads: Heads,
    pub feed: Feed,
    pub lag: EventsLag,
}

/// Ячейка связи с рыночной подпиской (Parts.market_link): None — подписки на рынок нет. Дешёво клонируется.
#[derive(Clone)]
pub struct LinkCell(Arc<watch::Sender<Option<MarketLink>>>, Arc<watch::Sender<u64>>);

impl Default for LinkCell {
    fn default() -> Self {
        LinkCell(Arc::new(watch::channel(None).0), Arc::new(watch::channel(0).0))
    }
}

impl LinkCell {
    /// Подписка на рынок стартовала — её голова и лента (resubscribe.rs). Ошибок нет.
    pub fn publish(&self, p: &Pools) {
        self.0.send_replace(Some(MarketLink {
            heads: p.heads.clone(),
            feed: p.feed.clone(),
            lag: p.lag.clone(),
        }));
    }

    /// Подписка на рынок остановлена (пустой список монет). Ошибок нет.
    pub fn clear(&self) {
        self.0.send_replace(None);
    }

    /// Решение 622: та же связь, но сеанс вселенной собирается заново (пулы сняты, resubscribe_reread.rs). Ошибок нет.
    pub fn poke(&self) {
        self.0.send_modify(|_| {});
        self.1.send_modify(|n| *n += 1);
    }

    /// Только poke: вселенная без рынка (решение 693) связь не слушает, а снятые пулы перечитать должна. Ошибок нет.
    pub fn pokes(&self) -> watch::Receiver<u64> {
        self.1.subscribe()
    }

    /// Текущая связь. Ошибок нет.
    pub fn get(&self) -> Option<MarketLink> {
        self.0.borrow().clone()
    }

    /// Изменения связи (служба вселенной пересобирает сеанс). Ошибок нет.
    pub fn watch(&self) -> watch::Receiver<Option<MarketLink>> {
        self.0.subscribe()
    }
}

/// Суд по review-2b (небл.): биржи сети включены по КОНФИГУРАЦИИ — есть биржа шлюза (виды площадок от ядра) с
/// venue.enabled = да и строкой маппинга на этой сети (accounts row_at, решение 540). None — виды площадок ядро ещё не
/// сообщило. Режим вселенной — по этому, а не по моменту появления подписки на рынок (universe_live.rs). Ошибок нет.
pub fn cex_configured(ctx: &super::ctx::Ctx) -> Option<bool> {
    let s = &ctx.settings;
    let acc = s.accounts();
    let on = |c: &str| {
        let at = crate::settings::read::At { venue: Some(c), coin: None };
        s.flag("venue.enabled", at).unwrap_or(false)
    };
    Some(s.venue_kinds().cexes()?.iter().any(|c| acc.row_at(c, ctx.place.id).is_some() && on(c)))
}

/// Этап 5 (суды С-5-1 Б1, С-5-2 П1–П2): путь вселенной для циклов — свой сеанс (own, экземпляр без бирж) или фоновый
/// граф вселенной ВКЛЮЧЁН и запущен её сеансом (graph_read::active: dex.graph_background = да и владелец — снимок без
/// построения в проходе) И вселенная готова считать (суд С-7-1, Б1 — universe_ready.rs: заданы enum_*, верх входа,
/// есть якорь; переход — одна запись в журнал). Иначе проход циклов — прежним путём, граф вселенной не строится.
/// Ошибок нет.
pub fn live(ctx: &super::ctx::Ctx, u: &Universe) -> bool {
    (u.own.load(Ordering::Acquire) || super::pools::graph_read::active(ctx, &u.reg))
        && super::universe_ready::ready(ctx, u)
}

impl Parts {
    /// Котировка циклов DEX ↔ DEX (см. шапку файла): вселенная со своей головой — на вселенной, иначе рыночная. Ошибок нет.
    pub fn cycle_quoting(&self) -> Quoting {
        // Этап 5 (решение 564; суд С-5-1, Б1): служба вселенной идёт (live) — котировка и сделка циклов на вселенной в
        // обоих экземплярах (с биржами — засев рыночным реестром, голова рыночная); не идёт — прежний путь (рынок).
        match self.universe.get() {
            Some(u) if live(&self.ctx, u) => self.quoting_of(u, u.own.load(Ordering::Acquire)),
            _ => self.quoting(),
        }
    }

    /// Окружение отправки сделки цикла: при котировке на вселенной (своя голова) — голова вселенной (рыночная голова без
    /// подписки на рынок не опрашивается), иначе Parts::env(), как раньше. Ошибок нет.
    pub fn cycle_env(&self) -> super::exec::txs::Env {
        let mut e = self.env();
        e.ctx = e.ctx.circle(); // решение 667: чаевые и пределы — пары «DEX ↔ DEX»
        if let Some(u) = self.universe.get()
            && u.own.load(Ordering::Acquire)
        {
            e.heads = u.heads.clone();
        }
        e
    }

    /// Окружение котировки и сделки цикла на вселенной `u`: голова и «отстают» — свои (`own`) или рыночные; очередь —
    /// рыночная (trade_ctx, В3). Ошибок нет.
    pub fn quoting_of(&self, u: &Universe, own: bool) -> Quoting {
        let mut q = self.quoting();
        q.ctx = self.trade_ctx();
        q.reg = u.reg.clone();
        q.checks = u.checks.for_exit(self.ctx.account.as_deref());
        q.tokens = u.tokens.pin_anchor(&self.ctx); // 579 эт. 3 (A9): якорь — закреплённый, по настройкам сейчас.
        q.mids = u.mids.clone();
        if own {
            q.heads = super::uni_runtime::heads(&u.heads); // Решение 640-а.
            q.lag = u.lag.clone();
        }
        if u.alone {
            q.gas = u.gas.clone(); // Решение 693: своя голова — своя память цены газа, рыночную не сбивает.
        }
        q
    }
}
