//! Файл: venues/bsc_dex/check/tax_progress.rs
//! Что делает: решение 583 (часть C, суд п. 3; Н8) — ход пробы налогов в журнал. Раньше первый проход на Ethereum шёл
//! часами молча: одна сводка в конце (tax_cycle.rs settle). Теперь атомарные счётчики (в Checks, общие для прохода) и
//! задача-сводка раз в check.progress_log_s — запись Info dex.check_progress, только если что-то изменилось:
//! монет X/Y (проход больше одной монеты); пулов — проба прошла, откат, налоги пула не измерены, помехи узла и окружения,
//! не задана настройка; с диска, снято свежей пробой (Б1), тождество не совпало (часть A); ждут — пулы «ждёт»
//! отобранных кругов (check/probe_want.rs); новых отказов сверки (бит fail, pools/quoter_marks.rs — всплеск после
//! старта, Н8); кошелёк «пробы» (имя, адрес), исполнитель кошелька и его сверенная версия (закрывает гипотезу о v5).
//! Решение 583 (B, требование судьи 19.12): и число замеров налогов старше tax.max_age_s и «на сроке» (до срока меньше
//! запаса — время прохода × check.recheck_reserve_k, check/tax_age_due.rs tally); время проб монет (timed, avg_ms).
//! Задача живёт, пока жив цикл налогов (Guard снимает её при отмене цикла — пересподписка) и счётчики (Weak).
//! Кто вызывает: check/tax_cycle.rs (start), check/tax_pass.rs (coins), check/taxes.rs (pool), check/quoter_one.rs
//! (fail_new), check/facts_* (часть A: disk, dropped, identity).
//! От чего зависит: check/state.rs (Checks::progress, want), wallet/signer.rs, ctx_wallet.rs (exec_info), storage/journal.
//! Настройки: check.progress_log_s [площадка DEX] — не задана: сводки нет (счётчики идут).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Weak};
use std::time::Duration;

use crate::storage::journal::Level;

use super::super::pools::listen::Pools;

/// Имя настройки периода сводки.
pub const NAME: &str = "check.progress_log_s";

/// Итог пробы пула для счётчика.
#[derive(Clone, Copy)]
pub enum Pool {
    Ok,
    Failed,
    Unmeasured,
    Env,
    Config,
    /// Часть A: факт поднят с диска (проба пропущена), снят свежей пробой (Б1), тождество не совпало.
    Disk,
    Dropped,
    Identity,
}

/// Счётчики хода пробы площадки.
#[derive(Default)]
pub struct Progress {
    total: AtomicU64,
    done: AtomicU64,
    pools: [AtomicU64; 8],
    fails: AtomicU64,
    /// Б2, М11 критики: время проб монет, мс, их число (среднее — с учётом H) и монет с хоть одной пробой (не с диска).
    probe_ms: AtomicU64,
    probed: AtomicU64,
    tried: AtomicU64,
}

impl Progress {
    /// Начало прохода больше одной монеты: всего монет, посещено 0. Ошибок нет.
    pub fn pass(&self, total: usize) {
        self.total.store(total as u64, Relaxed);
        self.done.store(0, Relaxed);
    }

    /// Монета прохода больше одной монеты посещена. Ошибок нет.
    pub fn coin(&self) {
        self.done.fetch_add(1, Relaxed);
    }

    /// Итог пробы пула. Ошибок нет.
    pub fn pool(&self, k: Pool) {
        self.pools[k as usize].fetch_add(1, Relaxed);
    }

    /// У монеты — первая проба пула (check/taxes_one.rs). Ошибок нет.
    pub fn try_coin(&self) {
        self.tried.fetch_add(1, Relaxed);
    }
    /// Монет, у которых была хоть одна проба (за процесс). Ошибок нет.
    pub fn tried(&self) -> u64 {
        self.tried.load(Relaxed)
    }

    /// Пробы `coins` монет заняли `ms`; монет нет (все с диска) — среднее прежнее. Ошибок нет.
    pub fn timed(&self, ms: u64, coins: u64) {
        if coins > 0 {
            self.probe_ms.fetch_add(ms, Relaxed);
            self.probed.fetch_add(coins, Relaxed);
        }
    }

    /// Пачка из `len` монет заняла `ms`, пробованных в ней `tried` — им их доля времени (М13): иначе одна из трёх
    /// получила бы время всей пачки, и среднее (с учётом параллельности) было бы втрое больше. Ошибок нет.
    pub fn batch(&self, ms: u64, tried: u64, len: u64) {
        self.timed(ms * tried / len.max(1), tried);
    }

    /// Среднее время пробы монеты, мс (по всем пачкам процесса); None — проб ещё не было. Ошибок нет.
    pub fn avg_ms(&self) -> Option<u64> {
        let n = self.probed.load(Relaxed);
        (n > 0).then(|| self.probe_ms.load(Relaxed) / n)
    }

    /// Новый отказ стороны сверкой (бит fail). Ошибок нет.
    pub fn fail_new(&self) {
        self.fails.fetch_add(1, Relaxed);
    }

    /// Снимок счётчиков: [всего, посещено, 8 пулов, отказы сверки]. Ошибок нет.
    fn snap(&self) -> Vec<u64> {
        let mut v = vec![self.total.load(Relaxed), self.done.load(Relaxed)];
        v.extend(self.pools.iter().map(|x| x.load(Relaxed)));
        v.push(self.fails.load(Relaxed));
        v
    }
}

/// Задача-сводка; при сбросе (отмена цикла налогов) — снимается.
pub struct Guard(tokio::task::JoinHandle<()>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Запуск задачи-сводки цикла налогов. Принимает: окружение. Возвращает: Guard (держит цикл). Ошибок нет.
pub fn start(p: &Pools) -> Guard {
    let weak = Arc::downgrade(&p.checks.progress_arc());
    Guard(tokio::spawn(run(p.clone(), weak)))
}

/// Сводка раз в check.progress_log_s, пока счётчики живы; не задана — ждёт её задания. Ошибок нет.
async fn run(p: Pools, weak: Weak<Progress>) {
    let mut watch = p.ctx.watch(vec![NAME.to_string()]);
    let mut last: Vec<u64> = Vec::new();
    loop {
        let Ok(s) = p.ctx.int(NAME) else {
            if watch.next().await.is_none() {
                return;
            }
            continue;
        };
        tokio::time::sleep(Duration::from_secs(s)).await;
        let Some(prog) = weak.upgrade() else { return };
        let mut now = prog.snap();
        drop(prog);
        // Решение 583 (B): истёкшие замеры и замеры, которым до tax.max_age_s меньше запаса (check/tax_age_due.rs).
        let lim = super::tax_age_due::limits(&p.ctx, &p.checks, now[0] as usize);
        let age = lim.map(|l| super::tax_age_due::tally(&p.checks, l, chrono::Utc::now()));
        now.extend(age.map(|(a, b)| [a, b]).into_iter().flatten());
        if now != last {
            p.ctx.log(Level::Info, "dex.check_progress", line(&p, &now), None).await;
            last = now;
        }
    }
}

/// Текст сводки по снимку счётчиков. Ошибок нет.
fn line(p: &Pools, v: &[u64]) -> String {
    let wait = p.checks.want().wait().pools.len();
    let wallet = match super::super::wallet::signer::address(&p.ctx) {
        Ok(a) => format!("«{}» {a:#x}", p.ctx.wallet_name()),
        Err(e) => format!("не готов: {}", e.message),
    };
    let exec = match p.ctx.exec_info() {
        Some((x, Some(v))) => format!("{x:#x} {}", v.label()),
        Some((x, None)) => format!("{x:#x} версия не сверена"),
        None => "не задан".into(),
    };
    let age = match v.get(11..13) {
        Some([gone, soon]) => format!(
            "; налоги: старше tax.max_age_s {gone}, на сроке (до срока меньше запаса — время прохода × check.recheck_reserve_k) {soon}"
        ),
        _ => String::new(),
    };
    format!(
        "Проверка налогов, ход: монет {}/{}; пулов: проба прошла {}, откат {}, налоги пула не измерены {}, помехи {}, \
         не задана настройка {}; с диска {}, снято свежей пробой {}, тождество не совпало {}; ждут (пулы отобранных \
         кругов) {wait}; новых отказов сверки {}; кошелёк пробы {wallet}, исполнитель {exec}{age}",
        v[1], v[0], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10]
    )
}

/// Строка газа пула для экрана «Монеты» (pools/depth_facts.rs details): «газ: покупка X / продажа Y (проба)» или
/// «газ: не измерен»; сторона без замера — «—». Принимает: факты пула. Ошибок нет.
pub fn gas_line(f: &super::state::PoolFacts) -> String {
    let g = |x: Option<u64>| x.map_or_else(|| "—".to_string(), |v| v.to_string());
    if f.gas_buy.is_none() && f.gas_sell.is_none() {
        return "газ: не измерен".into();
    }
    use super::facts_use::Origin;
    let src = match f.origin {
        Some(Origin::Probe { at, block }) => format!("проба, блок {block}, {}", at.format("%Y-%m-%d %H:%M:%S UTC")),
        Some(Origin::Disk { at, block, expires }) => format!(
            "диск, блок {block}, {}, действует до {}",
            at.format("%Y-%m-%d %H:%M:%S UTC"),
            expires.format("%H:%M:%S UTC")
        ),
        None => "проба".into(),
    };
    format!("газ: покупка {} / продажа {} ({src})", g(f.gas_buy), g(f.gas_sell))
}
