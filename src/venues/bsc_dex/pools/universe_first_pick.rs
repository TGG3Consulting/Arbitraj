//! Файл: venues/bsc_dex/pools/universe_first_pick.rs
//! Что делает: решение 635 — когда вселенной повторить отбор кругов для проверок (universe_select.rs run). Обычно — не чаще
//! dex.quoter_check_s. Но граф наполняется с нуля, и отбор на первых пулах оставил бы остальные без проверок (налоги,
//! сверка — значит, и без кругов) на весь этот срок. Поэтому у сеанса есть СТАРТОВАЯ ФАЗА — пока не подключено найденное
//! первым проходом волн (universe_queue.rs ready) или идёт первое чтение пулов (loading.rs reading). В ней раз в
//! dex.verify_retry_s смотрим:
//! - прошлый отбор не удался (например, снимка фонового графа ещё нет) — повтор;
//! - СВОИХ пулов вселенной стало хотя бы вдвое больше, чем при прошлом отборе, — повтор, пуст он был или нет (рыночные
//!   пулы не в счёт: их круги уже отобраны, и сумма от прироста своих не удваивается);
//! - фаза кончилась — последний повтор (не удался — ещё раз), дальше обычный период.
//!
//! При фоновом графе (dex.graph_background = да) повтор ждёт снимка, который эти пулы уже учёл, — иначе отбор прошёл бы на
//! старом графе. Повторов — логарифм числа пулов. Чаще dex.verify_retry_s не бывает: отбор с новыми монетами перезапускает цикл налогов
//! (список монет цикла общий с рынком и на ходу не растёт). Не задана или не меньше периода — фазы нет, обычный период.
//! Кто вызывает: pools/universe_select.rs (run).
//! От чего зависит: ctx.rs, parts_universe.rs (Universe), pools/{graph_read, listen (Pools), loading, registry,
//! universe_queue}.rs.
//! Настройки: dex.verify_retry_s [площадка DEX]; период (dex.quoter_check_s) передаёт вызывающий.

use std::time::Duration;

use tokio::time::Instant;

use super::super::parts_universe::Universe;
use super::graph_read;
use super::listen::Pools;

/// Своих пулов у вселенной. Ошибок нет.
pub fn own(u: &Universe) -> usize {
    u.reg.snapshot().len()
}

/// Отбирать не из чего: нет ни своих пулов, ни рыночных. Ошибок нет.
pub fn nothing(u: &Universe) -> bool {
    own(u) == 0 && u.reg.peer().is_none_or(|m| m.snapshot().is_empty())
}

/// Граф отбора учёл реестр версии `v`: без фонового графа отбор строит граф сам; с ним — нужен снимок не старше или без
/// неопубликованных отметок: в версии есть и записи рынка, а они фоновый граф вселенной не будят (635-4). Ошибок нет.
fn covered(u: &Universe, p: &Pools, v: u64) -> bool {
    let bg = u.reg.graph_cache().bg();
    !graph_read::active(&p.ctx, &u.reg) || bg.load().is_some_and(|s| s.version >= v || bg.changes.lag().is_none())
}

/// Стартовая фаза сеанса (см. шапку).
#[derive(Default)]
pub struct Phase {
    /// Условия конца наступили — прошлый отбор был последним, если удался.
    last: bool,
    over: bool,
    /// Отбор пора повторить на графе не старше этой версии реестра; своих пулов в ней.
    need: Option<(u64, usize)>,
    /// Своих пулов у вселенной было в графе прошлого отбора.
    seen: usize,
}

impl Phase {
    /// Перед отбором: свои пулы идут в счёт, только если граф отбора их уже учёл. Снимок фонового графа старше (служба
    /// только что пошла, снимок ещё пустой) — счёт прежний, и отбор повторится, когда снимок их учтёт. Ошибок нет.
    pub fn picking(&mut self, u: &Universe, p: &Pools) {
        let (v, n) = (u.reg.version(), own(u));
        if covered(u, p, v) {
            self.seen = n;
        }
    }

    /// Ждёт следующего отбора. Принимает: вселенную, её Pools, не удался ли прошлый отбор, период. Возвращает: true —
    /// отбирать сразу; false — период прошёл, ждать события вселенной (пришедшее раньше не потеряно — Notify хранит
    /// разрешение). Ошибок нет.
    pub async fn next(&mut self, u: &Universe, p: &Pools, failed: bool, period: Duration) -> bool {
        self.over |= self.last && !failed && self.need.is_none();
        let gap = p.ctx.int("dex.verify_retry_s").ok().map(Duration::from_secs);
        let Some(gap) = gap.filter(|g| !self.over && !g.is_zero() && *g < period) else {
            tokio::time::sleep(period).await;
            return false;
        };
        let began = Instant::now();
        while began.elapsed() < period {
            tokio::time::sleep(gap).await;
            if failed {
                return true;
            }
            let end = u.unrated.ready() && !p.loading.reading(p);
            let (v, n) = (u.reg.version(), own(u));
            if self.need.is_none() && (end || n >= self.seen.saturating_mul(2).max(1)) {
                (self.need, self.last) = (Some((v, n)), end);
            }
            if let Some((_, n)) = self.need.filter(|x| covered(u, p, x.0)) {
                (self.need, self.seen) = (None, n);
                return true;
            }
        }
        false
    }
}
