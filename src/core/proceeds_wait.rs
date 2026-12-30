//! Файл: core/proceeds_wait.rs
//! Что делает: решение 770, П8.1 — сделка, у которой монеты проданы, а для выручки (или вложенного) нет K, закрывается сама, когда K валюты
//! появился. Остановил такую сделку ledger.rs finish_paused и записал причину закрытия (Deal.cash.closing).
//! - событие, а не таймер: новый K биржи или число человека (cash_rate_job.rs publish), запуск бота — тот же вызов после подъёма сохранённых K,
//!   и сама остановка — K мог прийти, пока сделка сохранялась;
//! - закрытие — обычное (ledger::finish): сумма переводится один раз (proceeds_ledger.rs reprice), итог, день, возврат выручки, уведомление;
//!   записанный в снимок K не меняется. K и теперь нет — сделка ждёт дальше, её не трогают;
//! - захват — под замком учёта (claim::take_empty): человек нажал «Продано вручную» раньше — закрывает он; второй раз сделка не закроется.
//!
//! - пауза направления не ставится: её поставила остановка (критик П8.1, О2);
//! - sums — записанная выручка словами: карточка её показывает, а «Продано вручную» принимает только 0 — иначе она вошла бы дважды (О1).
//!
//! Списка валют нет ни у одной биржи — вызова нет. Сделку с монетами, взятую человеком и старую запись без снимка валют не трогает.
//! Кто вызывает: cash_rate_job.rs, ledger.rs (wake); manual_feed.rs, manual_own/{sold, sold_text}.rs (sums). От чего зависит: unsettled.rs (незаконченные сделки), manual_own/claim.rs, proceeds_ledger.rs,
//! ledger.rs, sell_slip.rs, manual.rs (экран).
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::manual_own::claim;

/// Ждёт ли сделка только K: остановлена при закрытии, монет нет. Ошибок нет.
fn waits(d: &Deal) -> bool {
    d.step == Step::Halted && claim::coins(d) <= Decimal::ZERO && d.cash.as_ref().is_some_and(|c| c.closing.is_some())
}

/// Выручка сделки, ждущей K: «100 USDC на Poloniex». None — сделка его не ждёт. Ошибок нет.
pub fn sums(d: &Deal) -> Option<String> {
    let one = |p: &super::proceeds_ledger::CashPart| {
        format!("{} на {}", crate::notify::human::amount(p.raw, &p.quote), crate::notify::human::venue(&p.venue.0))
    };
    waits(d).then(|| d.cash_parts.iter().map(one).collect::<Vec<_>>().join(", "))
}

/// Что делает: закрывает своими задачами сделки, ждавшие K, который уже есть. Не ждёт их. Принимает: ядро. Ошибок нет.
pub(super) fn wake(core: &Core) {
    let ids = super::unsettled::ids(core);
    let found: Vec<Deal> = {
        let deals = lk(&core.inner.deals);
        ids.iter().filter_map(|id| deals.get(id)).filter(|d| waits(d)).cloned().collect()
    };
    for mut d in found {
        super::proceeds_ledger::reprice(core, &mut d);
        if super::proceeds_ledger::has_unpriced(&d) {
            continue;
        }
        let core = core.clone();
        // Тип задачи назван: закрытие само зовёт wake.
        let job: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move { close(&core, &d.id).await });
        tokio::spawn(job);
    }
}

/// Закрывает одну сделку. Ошибок нет: её уже закрыл или взял человек — ничего.
async fn close(core: &Core, id: &str) {
    let Some(mut deal) = claim::take_empty(core, id) else {
        return;
    };
    let was = deal.cash.as_ref().and_then(|c| c.closing.clone()).unwrap_or_default();
    super::ledger::finish_paused(core, &mut deal, Step::Closed, &format!("{was}; K валюты получен"), false).await;
    super::manual::publish(core);
    super::sell_slip::after_close(core, &deal).await;
}
