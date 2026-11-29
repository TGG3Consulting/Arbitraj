//! Файл: venues/bsc_dex/check/tax_wait.rs
//! Что делает: решения цикла налогов (check/tax_cycle.rs) без ввода-вывода (решение 63):
//! - кого из ждущих проверить сейчас: по сигналу «пул готов» — ждущих
//!   глубокого пула (Why::NoPool, Why::Shallow — решение 73), у которых он появился, и ждущих
//!   своих пулов (Why::Loading), у которых пулы дочитаны или брошены либо уже есть пул для пробы (loading_holds,
//!   уточнение решения 63 от 29.11.2026); без сигнала — только последних (сигнал мог
//!   прийти, пока шла проверка); на каждом шаге цикла (due_now) — то же, что по сигналу: сигнал «пул готов», пришедший,
//!   пока цикл проверял другие монеты, теряется (notify_waiters), а пулы от поиска по фабрикам приходят позже первого
//!   прохода (живой бот 28.11.2026, base_dex);
//! - кого повторить через tax.retry_s: сбой узла и ждущих глубокого пула, у которых глубина не считается (due_retry, Б3);
//! - кого проверить при изменении настроек: ждущих «не задана настройка» (due_config);
//! - сводка первого прохода: когда у всех монет, кроме тех, чьи пулы застряли (ждут незаданную настройку), была первая
//!   проверка — одна сводка; «пулы застряли: N» — отдельным числом. Монеты с реально читающимися пулами сводку держат;
//!   держит её и неоконченный первый проход справочника (С2, directory/boot.rs), счётчики — по последнему итогу монеты.
//!
//! Кто вызывает: check/tax_cycle.rs, tests/bsc_dex_tax_wait.rs.
//! От чего зависит: check/tax_pass.rs (Pass, Res, Why).
//! Настройки: нет.

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;

use super::tax_pass::{Pass, Res, Why};

/// Ждущая монета: адрес, тикер, почему ждёт.
pub type Waiting = (Address, String, Why);

/// Кого проверить сейчас. Принимает: ждущих, был ли сигнал «пул готов», сколько пулов монеты ещё грузится, есть ли у
/// монеты ГЛУБОКИЙ пул (решение 73: достоверный, но мелкий пробу не даст). Возвращает: (адрес, тикер) по порядку
/// ждущих. Ошибок нет.
pub fn due(
    waiting: &[Waiting],
    signal: bool,
    pending: impl Fn(Address) -> usize,
    has_deep: impl Fn(Address) -> bool,
) -> Vec<(Address, String)> {
    waiting
        .iter()
        .filter(|(a, _, w)| match w {
            Why::Loading => !loading_holds(pending(*a), || has_deep(*a)),
            Why::NoPool | Why::Shallow => signal && has_deep(*a),
            _ => false,
        })
        .map(|(a, t, _)| (*a, t.clone()))
        .collect()
}

/// Что делает: держат ли монету её недочитанные пулы (Why::Loading). Решение 63 (уточнение, живой бот 29.11.2026,
/// base_dex): монета ждёт свои пулы, только пока у неё нет пула для пробы; есть прочитанный достоверный пул, годный для
/// пробы (tax_deep.rs has_deep — ровно отбор пробы taxes_util.rs probe_pools), — проверяется сразу, проба идёт через
/// него, медленные пулы монету не держат. Принимает: сколько пулов монеты ещё загружается (loading.rs pending), есть ли
/// у неё пул для пробы (вызывается, только когда пулы ещё грузятся). Возвращает: true — ждать. Ошибок нет.
pub fn loading_holds(pending: usize, has_deep: impl FnOnce() -> bool) -> bool {
    pending > 0 && !has_deep()
}

/// Кого проверить на каждом шаге цикла налогов, до ожидания сигнала (check/tax_cycle.rs): то же, что по сигналу «пул
/// готов» (`due` с signal = true) — ждущие своих пулов, у которых они дочитаны, и ждущие глубокого пула (Why::NoPool,
/// Why::Shallow), у которых он уже есть.
/// Почему не только по сигналу (живой бот 28.11.2026, base_dex, сборка e9907a2f): «пул готов» — Notify::notify_waiters
/// (pools/progress.rs), он будит только того, кто ждёт в эту минуту, разрешение не хранится. Пулы, найденные поиском по
/// фабрикам после первого прохода (3025 пулов, «Новый пул» ×2946), дочитывались, пока цикл проверял монеты по прошлому
/// сигналу; их сигналы терялись, а шаг цикла раньше брал без сигнала только Why::Loading — WETH и cbBTC (промежуточные,
/// Why::NoPool с первого прохода) 20 минут оставались «налоги промежуточной монеты не проверены» до ручного
/// «Перепроверить». Состояние реестра смотрится здесь на каждом шаге — пропущенный сигнал больше ничего не теряет.
/// Монета, только что получившая Why::NoPool / Why::Shallow, глубокого пула в тот же миг не имеет (tax_pass.rs: та же
/// проверка has_valid / deep), поэтому лишних кругов нет. Ошибок нет.
pub fn due_now(
    waiting: &[Waiting],
    pending: impl Fn(Address) -> usize,
    has_deep: impl Fn(Address) -> bool,
) -> Vec<(Address, String)> {
    due(waiting, true, pending, has_deep)
}

/// Кого повторить через tax.retry_s (ревью арбитра 28.11.2026, Б3): ждущих сбоя узла (Why::Node) и ждущих глубокого
/// пула (Why::NoPool, Why::Shallow), у которых глубина сейчас не считается (`unknown` — tax_deep.rs Deep::Unknown: нет
/// курса промежуточной монеты и т. п.). Такой монете `due` / `due_now` не помогут (глубокого пула нет, has_deep — нет),
/// «пул готов» на ней ничего не меняет, а помеха — не вердикт: раньше она ждала полного прохода tax.recheck_interval_s.
/// Монета без пулов (Why::NoPool) глубину «не считается» не получает (tax_deep.rs: нет достоверных пулов — Deep::No).
/// Принимает: ждущих, «глубина не считается». Возвращает: (адрес, тикер) по порядку ждущих. Ошибок нет.
pub fn due_retry(waiting: &[Waiting], unknown: impl Fn(Address) -> bool) -> Vec<(Address, String)> {
    waiting
        .iter()
        .filter(|(a, _, w)| match w {
            Why::Node => true,
            Why::NoPool | Why::Shallow => unknown(*a),
            _ => false,
        })
        .map(|(a, t, _)| (*a, t.clone()))
        .collect()
}

/// Кого проверить, когда отметка «данные пулов отстают» (решение 72) снята (`busy` — стоит ли она сейчас): всех
/// ждущих Why::Lag. Проверяется на каждом шаге цикла, а не только по сигналу — снятие до постановки в ожидание не
/// теряется. Ошибок нет.
pub fn due_lag(waiting: &[Waiting], busy: bool) -> Vec<(Address, String)> {
    if busy {
        return Vec::new();
    }
    waiting
        .iter()
        .filter(|(_, _, w)| *w == Why::Lag)
        .map(|(a, t, _)| (*a, t.clone()))
        .collect()
}

/// Кого проверить при изменении настроек `changed` (имена, пачка схлопнута — settings_wait::drain): ждущих «не задана
/// настройка» (Why::Config), чья незаданная настройка (`names` — по монете, имена из ошибки хранилища) среди изменённых
/// — сразу, а не через полный проход tax.recheck_interval_s. Посторонние изменения перепроверок не вызывают (ревью #65:
/// иначе 30 изменений подряд — 30 проходов по всем ждущим). Закрытые секреты (ключ кошелька проб, ключ узла) — имя
/// secrets_wait::KEY: tax_cycle.rs зовёт due_config с набором {KEY} при разблокировке (решение 449, общее правило). Ошибок нет.
pub fn due_config(
    waiting: &[Waiting],
    names: &HashMap<Address, Vec<String>>,
    changed: &HashSet<String>,
) -> Vec<(Address, String)> {
    waiting
        .iter()
        .filter(|(a, _, w)| {
            *w == Why::Config
                && names
                    .get(a)
                    .is_some_and(|n| n.iter().any(|x| changed.contains(x)))
        })
        .map(|(a, t, _)| (*a, t.clone()))
        .collect()
}

/// Сводка первого прохода.
#[derive(Debug, Default)]
pub struct First {
    /// Монеты без первой проверки.
    pub left: HashSet<Address>,
    /// С2: последний итог каждой проверенной монеты до отправки сводки (поздние пулы дают перепроверку — в сводку идёт
    /// она, а не «ждут (нет пула)» стартового прохода).
    last: HashMap<Address, Res>,
    pub sent: bool,
}

impl First {
    /// Новая сводка: все монеты без первой проверки. Ошибок нет.
    pub fn new(coins: impl IntoIterator<Item = Address>) -> Self {
        Self {
            left: coins.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Учитывает проход (как tally_when с оконченным первым проходом справочника). Ошибок нет.
    pub fn tally(&mut self, pass: &Pass, stuck: impl Fn(Address) -> bool) -> Option<[usize; 5]> {
        self.tally_when(pass, stuck, true)
    }

    /// Учитывает проход. Сводку держат монеты без первой проверки, КРОМЕ тех, чьи пулы застряли (все их ждущие пулы
    /// ждут незаданную настройку — pools/loading.rs stuck_only): монеты с реально читающимися пулами держат. С2 (арбитр
    /// 28.11.2026): сводку держит и неоконченный первый проход справочника (`ready` — directory/boot.rs complete:
    /// индексатор и поиск по фабрикам, их монеты обработаны) — иначе она уходила при нуле пулов (живой бот 28.11.2026,
    /// base_dex); счётчики — по последнему итогу монеты до отправки.
    /// Принимает: проход, «застряли ли пулы монеты», окончен ли первый проход справочника. Возвращает: счётчики сводки
    /// [прошли, не прошли, ждут, не задана настройка, пулы застряли], если её пора отправить (один раз), иначе None.
    /// Ошибок нет.
    pub fn tally_when(
        &mut self,
        pass: &Pass,
        stuck: impl Fn(Address) -> bool,
        ready: bool,
    ) -> Option<[usize; 5]> {
        if self.sent {
            return None;
        }
        for (a, r) in &pass.done {
            if self.left.remove(a) || self.last.contains_key(a) {
                self.last.insert(*a, *r);
            }
        }
        if !ready || !self.left.iter().all(|a| stuck(*a)) {
            return None;
        }
        self.sent = true;
        let mut c = [0usize; 4];
        for r in self.last.values() {
            c[match r {
                Res::Ok => 0,
                Res::Failed => 1,
                Res::Wait => 2,
                Res::Config => 3,
            }] += 1;
        }
        Some([c[0], c[1], c[2], c[3], self.left.len()])
    }
}
