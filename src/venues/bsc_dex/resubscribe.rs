//! Файл: venues/bsc_dex/resubscribe.rs
//! Что делает: подписка на рынок и её пересборка на лету: задачи текущей подписки (при новой — старые
//! останавливаются, без дублей соединений), последний список монет и канал событий ядра; изменение настроек
//! промежуточных монет (dex.intermediate_enabled, dex.intermediate_tokens — решение 52) пересобирает подписку с тем же
//! списком, чтобы новые адреса искались сразу, без перезапуска (выключение действует и без пересборки — pools/mids.rs).
//! Кто вызывает: mod.rs (subscribe_market, watch_settings).
//! От чего зависит: parts.rs, pools/market.rs, settings/live.rs (Watch).
//! При подписке очередь кошелька восстанавливается из SQLite (wallet/queue_store.rs); остановленная — событие ядру.
//! С подпиской живут задачи событий баланса — по одной на кошелёк (wallet/events.rs, решение 76; решение 132: у
//! каждого кошелька своя очередь и свои события). Изменение кошельков или маппинга пересобирает подписку.
//! Настройки: dex.intermediate_*, dex.native_ticker, dex.native_wrapped, dex.router (TASKS, решение 270 п. 1);
//! venue.price_assets, venue.quote_asset — решение 276 (ревью): занятые тикеры подписи промежуточной без биржи
//! (pools/mid_dex.rs busy); их смена пересобирает подписку ТОЛЬКО при dex.intermediate_dex_priced = да (rebuild_on),
//! флаг нет/не задан — ни пересборки, ни записи журнала, как до решения 276. Решение 295: dex.multi_pair [DEX] — смена
//! вида ссылки многомонетных пулов (Contract ↔ Multi) пересобирает подписку (справочник, реестр, пачки).
//! Книги и ленты одной сети (Ryze и Hanji — Base; Fermi и Tokenlon — Ethereum) запускаются по chainId профиля сети
//! (settings/evm_profiles.rs BASE_MAINNET, ETHEREUM_MAINNET), очищаются по списку запущенных (Started).

use std::sync::{Arc, Mutex};

use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::core::types::Asset;
use crate::gateway::errors::GatewayResult;
use crate::gateway::events::MarketEvent;
use crate::settings::live::{Change, Watch};
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::parts::Parts;
use super::pools;

/// Последняя подписка: монеты и канал событий ядра.
type Last = Option<(Vec<Asset>, mpsc::Sender<MarketEvent>)>;

/// Аудит 28.11.2026 (rest_18, M): какие книги / ленты одной сети запущены текущей подпиской — очистка (stop, замена
/// подписки) идёт по этому списку, а не по сети площадки в момент очистки (сеть могла смениться на лету).
#[derive(Clone, Copy, Default)]
struct Started {
    /// Ryze и Hanji (Base).
    base_books: bool,
    /// Fermi (Ethereum).
    eth_books: bool,
}

/// Состояние подписки. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Subs {
    /// Сериализует замену лент, горячую пересборку и остановку по пустому списку.
    change: Arc<tokio::sync::Mutex<()>>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
    last: Arc<Mutex<Last>>,
    /// Запущенные книги одной сети (Started).
    started: Arc<Mutex<Started>>,
    /// Задачи кошельков (события баланса, решение 132) и окружение слушателей, из которого они собраны.
    pub(super) wallet_tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
    pub(super) pools: Arc<Mutex<Option<super::pools::listen::Pools>>>,
}

impl Subs {
    /// Подписывает на рынок: запуск задач, остановка прежних, запоминание списка. Ошибки: как у pools/market.rs.
    pub async fn subscribe(
        &self,
        p: &Parts,
        assets: Vec<Asset>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        let _change = self.change.lock().await;
        if assets.is_empty() {
            self.stop(p).await;
            return Ok(());
        }
        self.subscribe_locked(p, assets, out).await
    }

    /// Останавливает задачи до очистки токенов и пулов. Вызывается под change, запрос к RPC не требуется.
    async fn stop(&self, p: &Parts) {
        let last = self.last.lock().unwrap_or_else(|x| x.into_inner()).take();
        let started = std::mem::take(&mut *self.started.lock().unwrap_or_else(|x| x.into_inner()));
        self.pools.lock().unwrap_or_else(|x| x.into_inner()).take();
        let mut tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|x| x.into_inner()));
        tasks.append(&mut *self.wallet_tasks.lock().unwrap_or_else(|x| x.into_inner()));
        for t in &tasks {
            t.abort();
        }
        for t in tasks {
            let _ = t.await;
        }
        // Этап 2б (Г-11): подписки на рынок больше нет — вселенная переходит на свои голову и ленту (universe_link.rs).
        p.market_link.clear();
        if let Some((_, out)) = last {
            super::hashflow::feed::clear(p, &out).await;
            super::native_rfq::book::clear(p, &out).await;
            super::tokenlon::book::clear(p, &out).await;
            super::gladius::book::clear(p, &out).await;
            super::raindex::book::clear(p, &out).await;
            if started.base_books {
                super::ryze::book::clear(p, &out).await;
                super::hanji::feed::clear(p, &out).await;
            }
            if started.eth_books {
                super::fermi::markets::clear(p, &out).await;
            }
        }
        p.registry.retain(|_| false);
        p.tokens.set(&[]);
        p.mids.set(vec![]);
    }

    /// Запускает подписку при удержанном change. Проверка сети предшествует первому рыночному запросу.
    async fn subscribe_locked(
        &self,
        p: &Parts,
        assets: Vec<Asset>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        super::node::chain_id::check_start(&p.ctx).await?;
        let pools = p.pools(out.clone());
        let mut new = pools::market::subscribe(&pools, &p.scanned, &p.wake, assets.clone()).await?;
        // Владелец предыдущего опроса должен завершиться до запуска нового издателя в тот же канал.
        self.wallets(p, Some(pools.clone())).await;
        let old = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|x| x.into_inner()));
        for task in &old {
            task.abort();
        }
        for task in old {
            let _ = task.await;
        }
        // Этап 2б (Г-11, Б1 п. 2): голова и лента новой подписки — вселенной (общие; universe_link.rs).
        p.market_link.publish(&pools);
        let last = self.last.lock().unwrap_or_else(|x| x.into_inner()).clone();
        let started = std::mem::take(&mut *self.started.lock().unwrap_or_else(|x| x.into_inner()));
        if let Some((_, previous)) = last {
            super::hashflow::feed::clear(p, &previous).await;
            super::native_rfq::book::clear(p, &previous).await;
            super::tokenlon::book::clear(p, &previous).await;
            super::gladius::book::clear(p, &previous).await;
            super::raindex::book::clear(p, &previous).await;
            if started.base_books {
                super::ryze::book::clear(p, &previous).await;
                super::hanji::feed::clear(p, &previous).await;
            }
            if started.eth_books {
                super::fermi::markets::clear(p, &previous).await;
            }
        }
        // Книги одной сети — по chainId профиля сети (settings/evm_profiles.rs), без литералов в адаптере; очистка — по
        // Started (что запущено), а не по сети в момент очистки.
        use crate::settings::evm_profiles::{BASE_MAINNET, ETHEREUM_MAINNET};
        let eth_books = p.ctx.chain_id() == Some(ETHEREUM_MAINNET);
        let base_books = p.ctx.chain_id() == Some(BASE_MAINNET);
        if eth_books {
            new.push(tokio::spawn(super::tokenlon::book::run(p.clone(),out.clone())));
            new.push(tokio::spawn(super::fermi::markets::run(
                p.clone(),
                out.clone(),
            )));
        }
        if base_books {
            new.push(tokio::spawn(super::ryze::book::run(p.clone(),assets.clone(),out.clone())));
            new.push(tokio::spawn(super::hanji::feed::run(
                p.clone(),
                out.clone(),
            )));
        }
        new.push(tokio::spawn(super::send::legacy_tip::run(p.ctx.clone())));
        new.push(tokio::spawn(super::exec::atomic_tip::warm(p.ctx.clone())));
        new.push(tokio::spawn(super::native_rfq::book::run(
            p.clone(),
            out.clone(),
        )));
        new.push(tokio::spawn(super::gladius::book::run(
            p.clone(),
            out.clone(),
        )));
        new.push(tokio::spawn(super::raindex::book::run(
            p.clone(),
            out.clone(),
        )));
        new.push(tokio::spawn(super::hashflow::feed::run(
            p.clone(),
            out.clone(),
        )));
        *self.started.lock().unwrap_or_else(|x| x.into_inner()) = Started {
            base_books,
            eth_books,
        };
        let mut tasks = self.tasks.lock().unwrap_or_else(|x| x.into_inner());
        *tasks = new;
        *self.last.lock().unwrap_or_else(|x| x.into_inner()) = Some((assets, out));
        Ok(())
    }

    /// Следит за изменениями dex.intermediate_* и пересобирает подписку тем же списком. Работает, пока жива рассылка
    /// изменений. Ошибки пересборки — в журнал.
    pub fn watch(&self, p: Parts, rx: broadcast::Receiver<Change>) -> JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            let mut w = Watch::new(
                rx,
                vec![
                    "dex.intermediate_".into(),
                    "dex.native_ticker".into(),
                    // Решение 270: смена обёртки на лету меняет, какой WETH() нативный, — список пересобирается.
                    "dex.native_wrapped".into(),
                    // TASKS (решение 270 п. 1): смена роутера меняет список WETH() роутеров — пересборка (rebuild_on: точно).
                    "dex.router".into(),
                    // Решение 276 (ревью): занятые тикеры подписи промежуточной без биржи (pools/mid_dex.rs busy).
                    "venue.price_assets".into(),
                    "venue.quote_asset".into(),
                    // Решение 295: режим «все пары многомонетного пула» — другой вид ссылки и другие записи реестра.
                    "dex.multi_pair".into(),
                ],
            )
            // Аудит нескольких сетей: правки другой площадки DEX подписку этой не пересобирают.
            .scoped(p.ctx.scope_filter());
            // Решение 132: кошельки или маппинг изменились — пересобираются только задачи кошельков (пулы не трогаем).
            let mut acc = p.ctx.settings.accounts().subscribe();
            loop {
                let c = tokio::select! {
                    c = w.next() => match c {
                        Some(c) => c,
                        None => return,
                    },
                    r = acc.changed() => match r {
                        Ok(()) => {
                            let _change = me.change.lock().await;
                            me.wallets(&p, None).await;
                            continue;
                        }
                        Err(_) => return,
                    },
                };
                let name = c.name;
                if !rebuild_on(&p.ctx, &name) {
                    continue;
                }
                let _change = me.change.lock().await;
                let last = me.last.lock().unwrap_or_else(|x| x.into_inner()).clone();
                let Some((assets, out)) = last else { continue };
                let msg = match me.subscribe_locked(&p, assets, out).await {
                    Ok(()) => (
                        Level::Info,
                        format!("{name} изменена — подписка DEX пересобрана"),
                    ),
                    Err(e) => (
                        Level::Error,
                        format!("{name} изменена, подписка не пересобрана: {}", e.message),
                    ),
                };
                p.ctx.log(msg.0, "dex.intermediate", msg.1, None).await;
            }
        })
    }
}

/// Решение 276 (ревью): настройки, нужные только подписи промежуточной без биржи (pools/mid_dex.rs busy).
const LABEL_ONLY: [&str; 2] = ["venue.price_assets", "venue.quote_asset"];

/// Пересобирать ли подписку на изменение настройки name (имя уже прошло префиксы Watch). Принимает: окружение, имя.
/// Возвращает: false — имя из LABEL_ONLY (тем же сравнением по префиксу, что у Watch), а dex.intermediate_dex_priced
/// не «да» (нет, не задана или не читается); иначе true — прежнее слежение (dex.intermediate_*, dex.native_ticker,
/// dex.native_wrapped) не меняется. Ошибок нет.
pub fn rebuild_on(ctx: &Ctx, name: &str) -> bool {
    // Префикс «dex.router» в Watch — только сама dex.router (не dex.router_mode / _runtime_hash / _exact_tokens).
    if name.starts_with("dex.router") {
        return name == "dex.router";
    }
    !LABEL_ONLY.iter().any(|p| name.starts_with(p))
        || matches!(ctx.flag("dex.intermediate_dex_priced"), Ok(true))
}
