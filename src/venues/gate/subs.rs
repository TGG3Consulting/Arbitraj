//! Файл: venues/gate/subs.rs
//! Что делает: текущая подписка адаптера Gate на рынок — задачи соединений стаканов и обновления комиссий
//! плюс фоновое обновление справочника пар (pairs_watch.rs). Новая подписка останавливает старые задачи (без
//! дублей соединений); подписка из ядра и пересподписка из pairs_watch.rs идут строго по одной (замок gate),
//! поэтому задачи не теряются и не запускаются дважды. С первой подпиской запускается поток аккаунта (user_stream.rs,
//! решение 76) — один на адаптер. Обновление ставок комиссии (fees.rs) перезапускается только при смене списка
//! символов (решение 131); так же — фоновое обновление минимума депозита (deposit_info.rs, решение 143).
//! Кто вызывает: mod.rs (subscribe_market из контракта), pairs_watch.rs (resubscribe при смене пар).
//! От чего зависит: deposit_info.rs, market.rs, pairs.rs, pairs_watch.rs, symbols.rs, book.rs, fees.rs, ctx.rs, user_stream.rs.
//! Настройки: нет своих (venue.symbols_refresh_s читает pairs_watch.rs).

use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::core::types::{Asset, Pair};
use crate::gateway::errors::GatewayResult;
use crate::gateway::events::MarketEvent;

use super::book::Books;
use super::ctx::Ctx;
use super::deposit_addr::DepositAddrs;
use super::fees::Fees;
use super::pairs::Snapshot;
use super::symbols::Symbols;
use super::wallet::Networks;

/// Всё, что нужно для подписки. Дешёво клонируется.
#[derive(Clone)]
pub struct Parts {
    pub ctx: Ctx,
    pub symbols: Symbols,
    pub books: Books,
    pub fees: Fees,
    /// Справочник сетей и кэш адресов депозита — для фонового обновления минимума депозита (решение 143).
    pub nets: Networks,
    pub addrs: DepositAddrs,
}

/// Текущая подписка. Дешёво клонируется (общее состояние).
#[derive(Clone, Default)]
pub struct Subs {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Подписка и пересподписка — по одной.
    gate: tokio::sync::Mutex<()>,
    /// Задачи соединений стаканов и обновления комиссий.
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Фоновое обновление справочника пар текущей подписки.
    watch: Mutex<Option<JoinHandle<()>>>,
    /// Поток аккаунта (решение 76): запускается с первой подпиской и живёт, пока жив канал ядра.
    account: Mutex<Option<JoinHandle<()>>>,
    /// Обновление ставок комиссии и его список символов (решение 131): тот же список — задача не перезапускается.
    fees: Mutex<Option<(Vec<String>, JoinHandle<()>)>>,
    /// Баланс GT для скидки комиссии (решение 158): один круг на адаптер, запускается с первой подпиской.
    gt: Mutex<Option<JoinHandle<()>>>,
    /// Сведения депозита (решение 143) и тикеры их монет: тот же список — задача не перезапускается.
    deposit: Mutex<Option<(Vec<String>, JoinHandle<()>)>>,
}

impl Subs {
    /// Подписка из ядра: подписывается заново на список монет, останавливает старые задачи и прежнее обновление
    /// справочника пар, запускает новое (pairs_watch.rs) для этого списка. Ошибка — прежняя подписка остаётся.
    /// Принимает: части адаптера, пары, канал событий. Ошибки: market::subscribe (настройки, справочник пар).
    pub async fn subscribe(
        &self,
        p: &Parts,
        assets: Vec<Pair>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        let _g = self.inner.gate.lock().await;
        let snap = self.start(p, assets.clone(), out.clone()).await?;
        {
            let mut acc = self.inner.account.lock().unwrap_or_else(|e| e.into_inner());
            if acc.as_ref().is_none_or(|h| h.is_finished()) {
                *acc = Some(tokio::spawn(super::user_stream::run(
                    p.ctx.clone(),
                    out.clone(),
                )));
            }
        }
        {
            let mut gt = self.inner.gt.lock().unwrap_or_else(|e| e.into_inner());
            if gt.as_ref().is_none_or(|h| h.is_finished()) {
                *gt = Some(tokio::spawn(p.fees.gt.clone().run(p.ctx.clone())));
            }
        }
        let mut watch = self.inner.watch.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = watch.take() {
            old.abort();
        }
        *watch = Some(tokio::spawn(super::pairs_watch::run(
            self.clone(),
            p.clone(),
            assets,
            out,
            snap,
        )));
        Ok(())
    }

    /// Пересподписка тем же списком монет (справочник пар изменил набор стаканов). Фоновое обновление
    /// справочника не трогает (его и вызывает). Возвращает: новый снимок пар. Ошибки: как у subscribe.
    pub async fn resubscribe(
        &self,
        p: &Parts,
        assets: Vec<Pair>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<Snapshot> {
        let _g = self.inner.gate.lock().await;
        self.start(p, assets, out).await
    }

    /// Запускает задачи подписки и останавливает прежние (вызывать под замком gate).
    /// Возвращает: снимок пар. Ошибки: market::subscribe — тогда прежние задачи остаются.
    async fn start(
        &self,
        p: &Parts,
        assets: Vec<Pair>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<Snapshot> {
        // Решение 770: депозит — монета, а не пара: у монеты с двумя парами один запрос. Порядок — ядра.
        let mut coins: Vec<Asset> = vec![];
        for p in &assets {
            if !coins.contains(p.asset()) {
                coins.push(p.asset().clone());
            }
        }
        let tickers: Vec<String> = coins.iter().map(|a| a.ticker.clone()).collect();
        let (new, snap, syms) =
            super::market::subscribe(&p.ctx, &p.symbols, &p.books, assets, out).await?;
        let mut tasks = self.inner.tasks.lock().unwrap_or_else(|e| e.into_inner());
        for old in tasks.drain(..) {
            old.abort();
        }
        *tasks = new;
        // Решение 131: круг ставок комиссии (/spot/batch_fee пачками, venue.fee_requests_per_sec) начинается заново только при
        // новом списке символов или упавшей задаче; иначе пересподписка оставляла бы поздние символы без ставки.
        let mut fees = self.inner.fees.lock().unwrap_or_else(|e| e.into_inner());
        let same = fees
            .as_ref()
            .is_some_and(|(list, h)| *list == syms && !h.is_finished());
        if !same {
            if let Some((_, old)) = fees.take() {
                old.abort();
            }
            let h = tokio::spawn(p.fees.clone().refresh_loop(p.ctx.clone(), syms.clone()));
            *fees = Some((syms, h));
        }
        // Решение 143: минимум депозита Gate — только из адреса депозита; круг по монетам подписки, перезапуск — как у
        // комиссий, только при новом списке монет или упавшей задаче.
        let mut dep = self.inner.deposit.lock().unwrap_or_else(|e| e.into_inner());
        let same = dep
            .as_ref()
            .is_some_and(|(list, h)| *list == tickers && !h.is_finished());
        if !same {
            if let Some((_, old)) = dep.take() {
                old.abort();
            }
            let h = tokio::spawn(super::deposit_info::refresh_loop(
                p.ctx.clone(),
                p.nets.clone(),
                p.addrs.clone(),
                coins,
            ));
            *dep = Some((tickers, h));
        }
        Ok(snap)
    }
}
