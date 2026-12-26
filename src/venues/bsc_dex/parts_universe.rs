//! Файл: venues/bsc_dex/parts_universe.rs
//! Что делает: решения 563, 570, 572 (этап 2 DEX ↔ DEX, 4.1, 4.1.4, 4.1.4а проекта) — сборка вселенной пулов площадки:
//! - Universe — отдельный реестр вселенной (peer = рыночный реестр: засев без запросов к узлу), свои Tokens (засеяны
//!   рыночными) и Checks (peer = рыночные итоги), состояние службы для журнала и экрана (UniStatus);
//! - service_ctx — окружение служб: клон окружения площадки со СВОЕЙ очередью (Pace::default(), Ctx.service = Some),
//!   своим резервным узлом (Failover::default() — сбой пачки служб не переводит рынок на резервный узел, Д1) и тем же
//!   счётчиком уступки (Ctx.urgent — Arc площадки, Н13). Пробуждение (gate) — одно на площадку (решение 636): привратник
//!   у службы один, а окружений служб несколько (служба, сеанс слушателей, касса). Сырой журнал узла службы не пишут
//!   (Н14, node/rpc_rec.rs);
//! - trade_ctx — окружение сделки и котировки цикла вселенной: окружение площадки (Parts.ctx) — рыночная очередь
//!   (service = None), класс Trade (В3): сделка цикла не стоит в очереди служб. Из окружения служб его не строить:
//!   копия делила бы очередь служб (Pace — Arc).
//!
//! - этап 2б: свои голова (Heads::with_registry(реестр вселенной) — и Ambient, Г-9), «данные отстают», промежуточные,
//!   очереди проверок, вход-фильтр, изменившиеся пулы, курсы предотбора (поля Universe); связь с рынком и котировка
//!   циклов на вселенной — universe_link.rs.
//!
//! Решение 667: настройки обоих окружений — глазами кругов (Ctx::circle). Рыночные поля Parts не меняются; вселенная создаётся один раз на площадку при первом запуске службы (Parts.universe).
//! Решение 693 (Parts.alone — так собран бот): рынок бирж вселенной не виден. Реестр и проверки засева пусты, токены — свои и якорь,
//! голова, лента, цена газа, очередь узла и счётчик уступки — свои; прежнего пути кругов по рынку нет (cycle_parts.rs).
//!
//! Кто вызывает: pools/universe*.rs (служба), venue_universe.rs (Venue::dex_universe), universe_link.rs,
//! tests/dexdex_*.rs.
//! От чего зависит: parts.rs, ctx.rs, ctx_service.rs, pools/registry_peer.rs, check/state_peer.rs, tokens_universe.rs,
//! node/heads.rs, node/events_lag.rs, pools/{mids, only, universe_screen}.rs, check/recheck.rs.
//! Настройки: нет.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use serde::Serialize;

use crate::core::types::PoolRef;

use super::check::state::Checks;
use super::ctx::Ctx;
use super::ctx_service::ServiceQueue;
use super::node::events_lag::EventsLag;
use super::node::heads::Heads;
use super::parts::Parts;
use super::pools::mids::Mids;
use super::pools::only::Selected;
use super::pools::registry::Registry;
use super::tokens::Tokens;

/// Состояние службы вселенной (журнал dex.universe, экран вселенной — этап 7).
#[derive(Debug, Clone, Default, Serialize)]
pub struct UniStatus {
    /// Почему служба не работает или что не загружено (не задана настройка, нет cpu.threads_max, ошибка узла).
    pub reason: Option<String>,
    /// Старые пулы по менеджерам позиций: какие виды обходятся, какие пропущены и почему (universe_import.rs).
    pub import: Option<String>,
    /// Засеяно из рынка (пулов peer) / своих пулов в реестре вселенной.
    pub seeded: usize,
    pub own: usize,
    /// Найдено в SQLite по видам: (вид, источник, найдено, место чтения, всего — у перечисления).
    pub found: Vec<(String, String, usize, u64, Option<u64>)>,
    /// Этап 2б: предотбор (universe_screen.rs) — подключено к слушателям вселенной / спит (ликвидность ниже порога) /
    /// не оценено (нет курса ни одного токена) / не оценивается (этап 2в: нативная валюта V4 — С11, нет настройки
    /// читателя вида — universe_state.rs); голова и лента — общие с рынком или свои; разбужено событием добавления
    /// ликвидности (этап 2в, universe_wake.rs).
    pub attached: usize,
    pub asleep: usize,
    pub unpriced: usize,
    pub singletons: usize,
    /// Решение 579, этап 3 (A5): острова — после прохода волн курса нет ни у одного токена; спят (universe_island.rs).
    pub islands: usize,
    /// Решение 579, этап 3 (pg 4): проход всех пар по видам — (вид, монет компоненты, место, всего блоков круга).
    pub pairs: Vec<(String, usize, u64, u64)>,
    pub shared_head: bool,
    pub woken: usize,
    /// Пробуждения (universe_wake.rs): ключей не взято сверх предела отложенных (пул оценит следующее событие
    /// добавления ликвидности) / ждёт в отложенных (канал пробуждения был полон).
    pub wake_dropped: usize,
    pub wake_waiting: usize, pub recheck: super::pools::universe_asleep_lap::Recheck, // решение 669: перепроверка спящих
}

/// Вселенная площадки (дешёво клонируется).
#[derive(Clone)]
pub struct Universe {
    pub reg: Registry,
    pub tokens: Tokens,
    pub checks: Checks,
    pub status: Arc<RwLock<UniStatus>>,
    /// Служба запущена (venue_universe.rs — один раз на площадку).
    pub started: Arc<AtomicBool>,
    /// Этап 2б: своя голова (Heads::with_registry(реестр вселенной) — и Ambient, Г-9) и своя отметка «данные отстают» —
    /// работают только без рыночной подписки.
    pub heads: Heads,
    pub gas: super::quote::gas::GasPrice, // Цена газа площадки: прогрев у вселенной без рынка (решение 640-а).
    pub lag: EventsLag,
    /// Промежуточные вселенной (не dex.intermediate_tokens рынка) и очереди «Перепроверить» её проверок.
    pub mids: Mids,
    pub wake: super::check::recheck::Recheck,
    pub selected: Selected, // Вход-фильтр проверок вселенной (Н7, pools/only.rs).
    /// Решение 639: проход нашёл круг, ждущий проверки пула или токена вне отбора (pools/universe_select_wait.rs).
    pub waits: Arc<super::pools::universe_select_wait::Waits>,
    /// Пулы вселенной, изменившиеся с прошлого прохода (universe_kick.rs пишет, перебор забирает — take_changed).
    pub changed: Arc<Mutex<HashSet<PoolRef>>>,
    /// Сеанс слушателей вселенной идёт со СВОЕЙ головой (рыночной подписки нет) — котировка циклов на вселенной.
    pub own: Arc<AtomicBool>,
    /// Суд С-8-4: служба вселенной работает (сеанс начат, universe_session.rs); готовность её требует.
    pub running: Arc<AtomicBool>,
    /// Суд С-8-4: задачи текущего сеанса (ручки отмены; пусто — сеанса нет) — для экрана и проверки «без сирот».
    pub session: Arc<Mutex<Vec<tokio::task::AbortHandle>>>,
    pub alive: Arc<tokio::sync::Mutex<()>>, // Сеанс жив: новый ждёт, пока сброшен прежний (640-6, pools/universe_live.rs run).
    pub prices: super::pools::universe_screen::Prices, // Курсы токенов предотбора — переживают пересборку сеанса.
    /// Этап 5 (решение 564): память кругов прохода вселенной (найденные, ждущие S0w, следы изменений рынка) — владелец
    /// проход quote/cycle_scan_uni.rs; замок tokio (держится в проходе через ожидания узла).
    pub scan: Arc<tokio::sync::Mutex<super::quote::cycle_wait::Memory>>,
    /// Этап 2в (П2): отложенные ключи пробуждения спящих — переживают пересборку сеанса и смену настроек.
    pub wake_later: super::pools::universe_wake_defer::Later,
    /// Решение 616: очередь хода — держит проход волн (pools/universe_old.rs Turn).
    pub turn: Arc<super::pools::universe_old::Turn>,
    /// Решение 616: старые пулы, не оценённые предотбором, — что уже в очереди и когда база перечитана.
    pub unrated: super::pools::universe_queue::Queue,
    /// Решение 579, этап 3: касса DEX ↔ DEX — остатки токенов вселенной на кошельках списка (place_cash.rs).
    pub cash: super::place_cash::Cash,
    /// Решение 636: пробуждение ждущих уступки — общее у всех окружений служб площадки (будит привратник службы).
    pub gate: Arc<tokio::sync::Notify>,
    /// Решение 693: вселенная без рынка бирж (Parts.alone) и её очередь узла для котировок и сделок кругов, резервный узел
    /// и счётчик уступки: службы вселенной уступают только своим сделкам. Не alone — те же, что у площадки.
    pub alone: bool,
    pub pace: super::node::pace::Pace,
    pub failover: super::node::failover::Failover,
    pub urgent: super::ctx_service::Urgent,
}

/// Ячейка вселенной в Parts: пусто до первого запуска службы.
pub type Slot = Arc<OnceLock<Universe>>;

impl Universe {
    /// Состояние (копия). Ошибок нет.
    pub fn status(&self) -> UniStatus {
        self.status.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Правка состояния. Ошибок нет.
    pub fn note(&self, f: impl FnOnce(&mut UniStatus)) {
        f(&mut self.status.write().unwrap_or_else(|p| p.into_inner()));
    }

    /// Изменившиеся пулы с прошлого вызова (для перебора кругов, 4.3). Ошибок нет.
    pub fn take_changed(&self) -> HashSet<PoolRef> {
        std::mem::take(&mut *self.changed.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

impl Parts {
    /// Вселенная площадки: при первом вызове — засев рыночным реестром, итогами и токенами (только чтение рынка). Ошибок
    /// нет.
    pub fn universe(&self) -> Universe {
        self.universe
            .get_or_init(|| {
                // Решение 693: alone — рынок для вселенной пуст, как в экземпляре без бирж.
                let alone = self.alone;
                let (reg, market) = if alone {
                    (Registry::universe_alone(self.ctx.place.id, &self.registry), Checks::default())
                } else {
                    (Registry::universe(self.ctx.place.id, Some(self.registry.clone())), self.checks.clone())
                };
                let c = &self.ctx;
                Universe {
                    alone,
                    pace: if alone { Default::default() } else { c.pace.clone() },
                    failover: if alone { Default::default() } else { c.failover.clone() },
                    urgent: if alone { Default::default() } else { c.urgent.clone() },
                    heads: self.heads.paired(reg.clone()), // Решение 616: в П опрашивает Parts.heads.
                    gas: if alone { Default::default() } else { self.gas.clone() },
                    checks: Checks::with_market(market, reg.clone()),
                    reg,
                    tokens: Tokens::universe(self.market_tokens(), &[]),
                    status: Default::default(),
                    started: Default::default(),
                    lag: Default::default(),
                    mids: Default::default(),
                    wake: Default::default(),
                    selected: Default::default(),
                    waits: Default::default(),
                    changed: Default::default(),
                    own: Default::default(),
                    running: Default::default(),
                    session: Default::default(),
                    alive: Default::default(),
                    prices: Default::default(),
                    scan: Default::default(),
                    wake_later: Default::default(),
                    turn: Default::default(),
                    unrated: Default::default(),
                    cash: super::place_cash::of(self.ctx.place.id),
                    gate: Default::default(),
                }
            })
            .clone()
    }

    /// Окружение служб вселенной (см. шапку). Ошибок нет.
    pub fn service_ctx(&self) -> Ctx {
        let u = self.universe();
        let service = Some(ServiceQueue { gate: u.gate, ..Default::default() });
        Ctx { service, urgent: u.urgent, ..service_of(&self.ctx) }
    }

    /// Монеты рынка для засева токенов вселенной. None — вселенная без рынка (решение 693). Ошибок нет.
    pub fn market_tokens(&self) -> Option<&Tokens> {
        (!self.alone).then_some(&self.tokens)
    }

    /// Окружение сделки и котировки цикла вселенной: рыночная очередь (решение 693: у вселенной без рынка — своя), без
    /// признака служб (В3); признак «вселенная»
    /// (С-2г-2) — её пулы видят карты вселенной. Ошибок нет.
    pub fn trade_ctx(&self) -> Ctx {
        let u = self.universe();
        Ctx { universe: true, pace: u.pace, failover: u.failover, urgent: u.urgent, ..self.ctx.circle() }
    }
}

/// Окружение служб из окружения `c`: своя очередь и резервный узел, тот же счётчик уступки, своё пробуждение (636). Ошибок нет.
pub fn service_of(c: &Ctx) -> Ctx {
    Ctx {
        pace: Default::default(),
        failover: Default::default(),
        service: Some(ServiceQueue::default()),
        universe: true,
        ..c.circle()
    }
}
