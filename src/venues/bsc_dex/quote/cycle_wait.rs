//! Файл: venues/bsc_dex/quote/cycle_wait.rs
//! Что делает: решения 564 (этап 5 DEX ↔ DEX, 4.3 проекта; К14, Б2(б), Б6) — память кругов прохода вселенной
//! (владелец — проход cycle_scan_uni.rs; одна на площадку, поле Universe.scan):
//! - kept — найденные перебором круги по каноническому ключу (шаги (пул, токен входа)): перебор инкрементальный (только
//!   через изменившиеся пулы), поэтому круги, чьи пулы не менялись, остаются здесь и считаются каждый проход — ядро
//!   видит те же сигналы, что при полном переборе; круг, у которого изменился или пропал пул, уходит из памяти и
//!   находится перебором заново (или нет). Не больше dex_dex.max_cycles готовых и столько же ждущих НА КАЖДУЮ БАЗУ
//!   (суд С-8-3, как прежний путь) — лучшие по (все стороны глубокие, курс круга);
//! - ждущий круг (S0w) — отложен НЕ из-за цены: токен не проверен на налоги, пул не допущен к котировке (сверка с
//!   квотером, крючок, проба), токен в coin.blocked, нет пути к якорю, нет кредитора с запасом, газ съел прибыль.
//!   Пересчитывается только по СВОЕМУ событию, без таймеров (проверяется в начале прохода — проход будят события
//!   пулов): поколение итогов проверок (Checks::generation — налоги, сверка, крючки, пробы), поколение настроек (снятие
//!   coin.blocked), версия графа (подключён пул — путь к якорю), новый блок (книга кредитора flash_book), цена газа
//!   ниже запомненной;
//! - seen / pending — память «пул → поколение» для registry_peer::follow (изменения рынка) и отложенные пулы (не
//!   пройденные до срока dex_dex.enum_max_ms, рёбра снимка старше реестра, нет глубины рынка — cycle_uni_graph.rs);
//!   started — был ли первый (полный) проход; no_depth / bump — ожидание глубины рынка (И1);
//! - subjects — токены и пулы ждущих кругов «проверка» — вход-фильтр проверок вселенной (pools/universe_select.rs).
//!
//! Кто вызывает: quote/cycle_scan_uni.rs, pools/universe_select.rs, parts_universe.rs (поле).
//! От чего зависит: core/types (PoolRef). Настройки: dex_dex.max_cycles_memory (memory_cap; суд С-8-5); dex_dex.max_cycles передаёт вызывающий.

use std::collections::{HashMap, HashSet};

use alloy_primitives::{Address, U256};

use crate::core::types::PoolRef;

pub use super::cycle_pick::BaseSet;

/// Почему круг ждёт.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Налоги токена не проверены.
    Tax(Address),
    /// Пул не допущен к котировке (сверка с квотером, крючок, проба газа).
    Pool(PoolRef),
    /// Токен в coin.blocked.
    Blocked(Address),
    /// Нет пути от базы к якорю USD-монеты сети.
    Anchor(Address),
    /// Нет кредитора с запасом (режим займа).
    Lender(Address),
    /// Газ съел прибыль (цена газа, wei).
    Gas(U256),
}

/// События прохода (метки ждущего круга).
#[derive(Debug, Clone, Copy, Default)]
pub struct Events {
    pub checks: u64,
    pub settings: u64,
    pub graph: u64,
    pub block: u64,
    pub gas: U256,
}

/// Круг памяти: шаги, курс и глубина (порядок), ожидание с меткой события.
#[derive(Debug, Clone)]
pub struct Kept {
    pub steps: Vec<(PoolRef, Address)>,
    pub rate: f64,
    pub deep: bool,
    pub wait: Option<(Kind, Events)>,
    /// Решение 606: ярус (cycle_uni_grade.rs mark, каждый проход): 0 — годный, 1 — ждёт сверки или пробы, BAD.
    pub tier: u8,
}

/// Решение 606: ярус круга с плохой стороной.
pub const BAD: u8 = u8::MAX;

/// Память прохода площадки.
#[derive(Default)]
pub struct Memory {
    pub kept: HashMap<Vec<u8>, Kept>,
    pub seen: HashMap<PoolRef, u64>,
    /// Отложенные пулы: (самое раннее, самое позднее) поколение снятых изменений (П3).
    pub pending: HashMap<PoolRef, (u64, u64)>,
    pub started: bool,
    /// Рыночные пулы, ждущие глубины рынка (И1), и счётчик «рынок досчитал» — к ключу кэша графа (cycle_uni_graph.rs).
    pub no_depth: HashSet<PoolRef>,
    pub bump: u64,
    /// Суд С-8-1 (Б1): базы, которые есть у кошельков «DEX ↔ DEX», по блоку чтения (quote/cycle_held.rs) — раз на блок.
    pub held: Option<(u64, super::cycle_held::Held)>,
    /// Решение 668: верхи и курсы рёбер между проходами; с какого времени ждёт пул (отложенный; круги длиннее трёх).
    pub cells: super::cycle_cells::Cells,
    pub since: HashMap<PoolRef, std::time::Instant>,
    pub far: HashMap<PoolRef, std::time::Instant>,
    /// Решение 668: итоги расчёта кругов прошлого прохода (cycle_uni_memo.rs).
    pub done: HashMap<Vec<u8>, super::cycle_uni_memo::Done>,
    /// Решение 697: пулы и монеты, без проверки которых курс баз прохода под сомнением (bases_liquid.rs asks).
    pub asks: (HashSet<PoolRef>, HashSet<Address>),
}

impl Kind {
    /// Наступило ли событие ждущего круга. Ошибок нет.
    pub fn due(&self, at: &Events, now: &Events) -> bool {
        match self {
            Kind::Tax(_) | Kind::Pool(_) => now.checks != at.checks,
            Kind::Blocked(_) => now.settings != at.settings,
            Kind::Anchor(_) => now.graph != at.graph,
            Kind::Lender(_) => now.block != at.block,
            Kind::Gas(w) => now.gas < *w,
        }
    }
}

impl Memory {
    /// Круги с изменившимся пулом — из памяти (перебор найдёт заново). Ошибок нет.
    pub fn drop_changed(&mut self, changed: &HashSet<PoolRef>) {
        self.renew(changed, |_| None);
    }

    /// Решение 668: круг с изменившимся пулом — с новым курсом и глубиной от `again`; None — из памяти. Ошибок нет.
    pub fn renew(&mut self, changed: &HashSet<PoolRef>, mut again: impl FnMut(&Kept) -> Option<(f64, bool)>) {
        self.kept.retain(|_, k| {
            if !k.steps.iter().any(|(p, _)| changed.contains(p)) {
                return true;
            }
            let new = again(k);
            if let Some((rate, deep)) = new {
                (k.rate, k.deep, k.wait) = (rate, deep, None);
            }
            new.is_some()
        });
    }

    /// Новый найденный круг (готов к расчёту; прежняя запись по ключу заменяется). Ошибок нет.
    pub fn found(&mut self, key: Vec<u8>, steps: Vec<(PoolRef, Address)>, rate: f64, deep: bool) {
        self.kept.insert(key, Kept { steps, rate, deep, wait: None, tier: 0 });
    }

    /// Готовые и ждущие с наступившим событием — к расчёту в этом проходе. Суды С-8-3, С-8-5 (П2-5, П2-6): предел — на
    /// КАЖДУЮ базу (порядок — cycle_pick.rs: ярус 606, все стороны глубокие, очередь наборов монет, курс, ключ): к расчёту — `cap` лучших на
    /// каждую базу из `b.listed` и, в режиме займа (`b.loan`), ещё `cap` общих на прочие базы займа; память держит `keep`
    /// лучших по тому же правилу (dex_dex.max_cycles_memory ≥ cap): вытесненный из расчёта круг остаётся и считается,
    /// когда лучший перед ним ухудшился. Отдельно у готовых, ждущих и (606) кругов с плохой стороной — эти не считаются;
    /// решение 668: keep — на базу, как описана настройка (раньше и общий список резался до keep). Возвращает: ключи к расчёту, лучшие первыми. Ошибок нет.
    pub fn due(&mut self, now: &Events, (cap, keep): (usize, usize), b: &BaseSet) -> Vec<Vec<u8>> {
        let order = |of: &dyn Fn(&Kept) -> bool| {
            let mut v: Vec<(&Vec<u8>, &Kept)> = self.kept.iter().filter(|(_, k)| of(k)).collect();
            let coins = |x: &(&Vec<u8>, &Kept)| x.1.steps.iter().map(|s| s.1).collect::<Vec<_>>();
            super::cycle_pick::sort(&mut v, |x| (x.1.tier, x.1.deep, x.1.rate), coins, |x, y| x.0.cmp(y.0));
            let keys = |n: usize| b.top(&v, coins, n).into_iter().map(|i| v[i].0.clone());
            (keys(keep).collect::<Vec<_>>(), keys(cap).collect::<Vec<_>>())
        };
        let (ready_keep, ready) = order(&|k| k.tier != BAD && k.wait.is_none());
        let (wait_keep, waiting) = order(&|k| k.tier != BAD && k.wait.is_some());
        let (bad_keep, _) = order(&|k| k.tier == BAD);
        let alive: HashSet<&Vec<u8>> = ready_keep.iter().chain(&wait_keep).chain(&bad_keep).collect();
        self.kept.retain(|k, _| alive.contains(k));
        let mut out: Vec<Vec<u8>> = ready;
        for k in waiting {
            if self.kept.get(&k).and_then(|x| x.wait.as_ref()).is_some_and(|(kind, at)| kind.due(at, now)) {
                out.push(k);
            }
        }
        out
    }

    /// Итог расчёта круга: None — готов (сигнал или отказ по цене), Some — ждёт события. Ошибок нет.
    pub fn settle(&mut self, key: &[u8], wait: Option<Kind>, now: &Events) {
        if let Some(k) = self.kept.get_mut(key) {
            k.wait = wait.map(|w| (w, *now));
        }
    }

    /// Ждущих кругов. Ошибок нет.
    pub fn waiting(&self) -> usize {
        self.kept.values().filter(|k| k.wait.is_some()).count()
    }

    /// Токены и пулы кругов, ждущих проверки (налоги, решение 639 — и сторона без сверки, крючка, пробы: ярус WAIT). Ошибок нет.
    pub fn subjects(&self) -> (HashSet<PoolRef>, HashSet<Address>) {
        let (mut pools, mut tokens) = self.asks.clone();
        for k in self.kept.values() {
            if k.tier == super::cycle_grade::WAIT || matches!(k.wait, Some((Kind::Tax(_) | Kind::Pool(_), _))) {
                for (p, t) in &k.steps {
                    pools.insert(p.clone());
                    tokens.insert(*t);
                }
            }
        }
        (pools, tokens)
    }
}

/// Суд С-8-5: dex_dex.max_cycles_memory — не меньше dex_dex.max_cycles. Ошибки: NotConfigured — не задана или меньше.
pub fn memory_cap(ctx: &super::super::ctx::Ctx, cap: usize) -> crate::gateway::errors::GatewayResult<usize> {
    let n = usize::try_from(ctx.int("dex_dex.max_cycles_memory")?).unwrap_or(0);
    if n < cap {
        let why = format!("dex_dex.max_cycles_memory {n} меньше dex_dex.max_cycles {cap}");
        return Err(ctx.not_set("dex_dex.max_cycles_memory", &why));
    }
    Ok(n)
}
