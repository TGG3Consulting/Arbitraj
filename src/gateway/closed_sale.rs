//! Файл: gateway/closed_sale.rs
//! Что делает: решение 670 — ход закрытой продажи монеты в Ethereum: сколько попыток не вошло, с какого времени и блока, и почему адаптер
//! вернул её ядру. Продажа, которую нечем отправить (нет готового строителя) или чей подписанный билет не вошёл, возвращается
//! ошибкой QueueHalted — «не подписано, ждать»: у неё в ядре уже есть ожидание, которое не тратит повторы
//! stuck.unsent_retries_max. Отличает её от остановленной очереди кошелька запись здесь (take).
//! Память процесса: после перезапуска счёт начинается заново, а ждала ли сделка строителя — в её учёте (Deal.builder_wait).
//! Кто вызывает: venues/bsc_dex/closed/{path, sale, signed}.rs (пишут), core/queue_wait.rs (take). Зависимостей и настроек нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Почему продажа вернулась ядру.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Нет ни одного готового строителя: ждать его.
    NoBuilder,
    /// Подписанный билет источника не вошёл в блок: нужна новая котировка, сразу.
    Missed,
}

/// Счёт невходов.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub tries: u32,
    pub secs: u64,
    /// Блоков с первой попытки.
    pub blocks: u64,
}

struct Row {
    began: Instant,
    block: u64,
    tries: u32,
    blocks: u64,
    why: Option<Why>,
}

/// Дольше — запись забытой сделки, при следующей записи убирается.
const KEEP: Duration = Duration::from_secs(86_400);

static ROWS: LazyLock<Mutex<HashMap<String, Row>>> = LazyLock::new(Default::default);

fn rows() -> MutexGuard<'static, HashMap<String, Row>> {
    ROWS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Попытка продажи сделки не вошла. Принимает: сделку, блок попытки, текущий блок. Возвращает: счёт с первой попытки. Ошибок нет.
pub fn missed(deal: &str, block: u64, head: u64) -> Count {
    let mut m = rows();
    m.retain(|_, r| r.began.elapsed() < KEEP);
    let r = m.entry(deal.into()).or_insert_with(|| Row { began: Instant::now(), block, tries: 0, blocks: 0, why: None });
    r.block = if r.tries == 0 { block } else { r.block };
    r.tries += 1;
    r.blocks = head.saturating_sub(r.block);
    Count { tries: r.tries, secs: r.began.elapsed().as_secs(), blocks: r.blocks }
}

/// Сколько блоков было у счёта на прошлой записи (0 — записей нет). Ошибок нет.
pub fn last(deal: &str) -> u64 {
    rows().get(deal).map_or(0, |r| r.blocks)
}

/// Продажа возвращается ядру с причиной `why`. Ошибок нет.
pub fn hand(deal: &str, why: Why) {
    let mut m = rows();
    m.retain(|_, r| r.began.elapsed() < KEEP);
    m.entry(deal.into()).or_insert_with(|| Row { began: Instant::now(), block: 0, tries: 0, blocks: 0, why: None }).why = Some(why);
}

/// Почему адаптер вернул продажу; отметка снимается, счёт остаётся. None — остановлена очередь кошелька. Ошибок нет.
pub fn take(deal: &str) -> Option<Why> {
    rows().get_mut(deal).and_then(|r| r.why.take())
}

/// Продажа вошла или кончилась иначе — счёт с нуля. Ошибок нет.
pub fn done(deal: &str) {
    rows().remove(deal);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_survives_the_core_and_reason_is_taken_once() {
        assert_eq!(take("д670"), None);
        assert_eq!((missed("д670", 10, 11).tries, missed("д670", 11, 13).blocks), (1, 3));
        hand("д670", Why::NoBuilder);
        assert_eq!((take("д670"), take("д670")), (Some(Why::NoBuilder), None));
        assert_eq!(missed("д670", 20, 20).tries, 3);
        done("д670");
        assert_eq!(missed("д670", 20, 21), Count { tries: 1, secs: 0, blocks: 1 });
        done("д670");
    }
}
