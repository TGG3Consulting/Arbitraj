//! Файл: venues/bsc_dex/place_tasks.rs (модуль resubscribe::place::place_tasks)
//! Что делает: решение 579, этап 1 (проект nocex/design.md §1, §2, §5) — исполнение переходов автомата Площадки
//! (place.rs step) под Subs.change:
//! - attach / detach (venue.rs attach_place, detach_place — от ядра, core/place_attach.rs);
//! - список монет (resubscribe.rs subscribe): переключатель между прежними `stop` / `subscribe_locked` (тела — без
//!   изменений, под сторожем) и Площадкой;
//! - вход в П: канал ядра и Pools П (place_pools.rs), `Heads::run` головы Parts.heads, `legacy_tip::run`,
//!   `atomic_tip::warm`, книги по chainId (как resubscribe.rs:150-184; Ryze — без монет рынка), задачи кошельков
//!   `wallets(p, Some(Pools П))` (повторный Halted ядру — Н4: учёт ядра не меняется, auto_release — по хешу);
//! - выход из П (place_pools.rs leave): abort + await задач, очистка книг по Started П тем же кодом, что у stop; при
//!   передаче подписке кошельки остаются (их пересобирает subscribe_locked), при остановке — гаснут;
//! - передача П → Р: Err подписки (до задач рынка, pools/market.rs:46-66) — задачи П снова, Parts.tokens — прежние П
//!   (Н2: market.rs:46 ставит рыночный список до ошибки).
//!
//! Запись журнала venue.heads — одна на переход (И4). Cancel-safety: вызовы ядра — задачей (core/place_attach.rs), не
//! select; std-замки через await не держатся; abort `Heads::run` безопасен.
//! Кто вызывает: place.rs, resubscribe.rs, venue.rs.
//! От чего зависит: resubscribe.rs (Subs: change, stop, subscribe_locked, wallets), place.rs, place_pools.rs, книги
//! (hashflow, native_rfq, tokenlon, gladius, raindex, ryze, hanji, fermi), send/legacy_tip.rs, exec/atomic_tip.rs.
//! Настройки: venue.enabled [площадка DEX] — только чтение («жива»).

use tokio::sync::mpsc;

use crate::core::types::Asset;
use crate::gateway::errors::GatewayResult;
use crate::gateway::events::MarketEvent;
use crate::settings::evm_profiles::{BASE_MAINNET, ETHEREUM_MAINNET};
use crate::storage::journal::Level;
use crate::venues::bsc_dex::parts::Parts;

use super::super::{Started, Subs};
use super::{Act, Ev, Note, handed, step, subscribed};

impl Subs {
    /// Что делает: прикрепить Площадку (ядро). Принимает: состояние адаптера, канал ядра, cexless. Ошибок нет.
    pub async fn attach_place(&self, p: &Parts, out: mpsc::Sender<MarketEvent>, cexless: bool) -> GatewayResult<()> {
        let _change = self.change.lock().await;
        let live = alive(p);
        let (act, note, old) = {
            let mut r = self.place.run.lock().unwrap_or_else(|x| x.into_inner());
            let same_out = r.out.as_ref().is_some_and(|o| o.same_channel(&out));
            let old = r.out.replace(out);
            let (act, note) = step(&mut r.state, Ev::Attach { cexless, live, same_out });
            (act, note, old)
        };
        match act {
            Act::Start => self.enter(p, true).await,
            Act::Restart => {
                // Книги П очищаются в прежнем канале (их события ушли туда).
                self.leave(p, false, old).await;
                self.enter(p, true).await;
            }
            _ => {}
        }
        self.after(p, note).await;
        Ok(())
    }

    /// Что делает: открепить Площадку (DEX выключена). Принимает: состояние адаптера. Ошибок нет.
    pub async fn detach_place(&self, p: &Parts) -> GatewayResult<()> {
        let _change = self.change.lock().await;
        let (act, note) = step(&mut self.place.run.lock().unwrap_or_else(|x| x.into_inner()).state, Ev::Detach);
        if act == Act::Stop {
            self.leave(p, true, self.place_out()).await;
        }
        self.after(p, note).await;
        Ok(())
    }

    /// Что делает: список монет ядра при удержанном change — переключатель (см. шапку). Принимает: состояние, монеты,
    /// канал ядра. Ошибки: как у прежнего subscribe_locked (Р не меняется; П — «возвращена»).
    pub(in crate::venues::bsc_dex) async fn list_locked(
        &self,
        p: &Parts,
        assets: Vec<Asset>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        let ev = if assets.is_empty() { Ev::Empty { live: alive(p) } } else { Ev::List };
        let (act, note) = step(&mut self.place.run.lock().unwrap_or_else(|x| x.into_inner()).state, ev);
        let res = match act {
            Act::StopMarket { then_p } => {
                self.stop(p).await;
                if then_p {
                    self.enter(p, true).await;
                }
                Ok(())
            }
            Act::Market => {
                let r = self.subscribe_locked(p, assets, out).await;
                subscribed(&mut self.place.run.lock().unwrap_or_else(|x| x.into_inner()).state, r.is_ok());
                r
            }
            Act::Handover => return self.handover(p, assets, out).await,
            _ => Ok(()),
        };
        self.after(p, note).await;
        res
    }

    /// Что делает: передача П → Р (см. шапку). Ошибки: как у subscribe_locked — Площадка возвращена.
    async fn handover(&self, p: &Parts, assets: Vec<Asset>, out: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        self.leave(p, false, self.place_out()).await;
        let kept: Vec<Asset> = p.tokens.all().into_iter().map(|t| Asset { chain: None, ticker: t.ticker, contract: Some(t.address) }).collect();
        let r = self.subscribe_locked(p, assets, out).await;
        if r.is_err() {
            p.tokens.set(&kept);
            self.enter(p, false).await;
        }
        let note = handed(&mut self.place.run.lock().unwrap_or_else(|x| x.into_inner()).state, r.is_ok());
        self.after(p, Some(note)).await;
        r
    }

    /// Что делает: вход в П — канал ядра, Pools П, задачи; `wallets` — и задачи кошельков. Ошибок нет.
    async fn enter(&self, p: &Parts, wallets: bool) {
        let Some(out) = self.place_out() else { return };
        let pools = super::place_pools::build(p, out.clone());
        let eth_books = p.ctx.chain_id() == Some(ETHEREUM_MAINNET);
        let base_books = p.ctx.chain_id() == Some(BASE_MAINNET);
        let mut new = vec![tokio::spawn(p.heads.clone().run(p.ctx.clone()))];
        if eth_books {
            new.push(tokio::spawn(crate::venues::bsc_dex::tokenlon::book::run(p.clone(), out.clone())));
            new.push(tokio::spawn(crate::venues::bsc_dex::fermi::markets::run(p.clone(), out.clone())));
        }
        if base_books {
            new.push(tokio::spawn(crate::venues::bsc_dex::ryze::book::run(p.clone(), vec![], out.clone())));
            new.push(tokio::spawn(crate::venues::bsc_dex::hanji::feed::run(p.clone(), out.clone())));
        }
        new.push(tokio::spawn(crate::venues::bsc_dex::send::legacy_tip::run(p.ctx.clone())));
        new.push(tokio::spawn(crate::venues::bsc_dex::exec::atomic_tip::warm(p.ctx.clone())));
        new.push(tokio::spawn(crate::venues::bsc_dex::native_rfq::book::run(p.clone(), out.clone())));
        new.push(tokio::spawn(crate::venues::bsc_dex::gladius::book::run(p.clone(), out.clone())));
        new.push(tokio::spawn(crate::venues::bsc_dex::raindex::book::run(p.clone(), out.clone())));
        new.push(tokio::spawn(crate::venues::bsc_dex::hashflow::feed::run(p.clone(), out.clone())));
        {
            let mut r = self.place.run.lock().unwrap_or_else(|x| x.into_inner());
            r.tasks = new;
            r.started = Started { base_books, eth_books };
        }
        if wallets {
            self.wallets(p, Some(pools)).await;
        }
    }

    /// Что делает: Площадка этой подписки (режим, состояние — экраны и этап 2, тесты). Ошибок нет.
    pub fn place(&self) -> super::Place {
        self.place.clone()
    }

    /// Что делает: зеркало режима и запись журнала venue.heads о переходе. Ошибок нет.
    async fn after(&self, p: &Parts, note: Option<Note>) {
        self.place.mirror(&self.place.run.lock().unwrap_or_else(|x| x.into_inner()).state);
        if let Some(n) = note {
            let level = if n == Note::Returned { Level::Warn } else { Level::Info };
            p.ctx.log(level, "venue.heads", text(n), None).await;
        }
    }
}

/// Что делает: «жива» — venue.enabled своей площадки сейчас (не задана — нет). Ошибок нет.
fn alive(p: &Parts) -> bool {
    p.ctx.flag("venue.enabled").unwrap_or(false)
}

/// Что делает: текст записи журнала venue.heads (проект §2). Принимает: запись. Ошибок нет.
pub fn text(n: Note) -> &'static str {
    match n {
        Note::StartedNoCex => "Площадка: запущена (бирж сети нет)",
        Note::StartedAfterStop => "Площадка: запущена (после остановки подписки)",
        Note::Handed => "Площадка: передана подписке",
        Note::Returned => "Площадка: возвращена (подписка на рынок не удалась)",
        Note::Stopped => "Площадка: остановлена",
        Note::NotStarted => "Площадка не запущена: у сети есть биржи — ждёт подписку",
    }
}
