//! Файл: core/withdraw_recovery/go.rs
//! Что делает: решение 695 — монеты сделки на месте: захват и продолжение готовым путём проекта.
//! - Захват: под замками deals → alerts (порядок manual_own/claim.rs) проверяется, что сделка ждёт и алерт сверки её, алерт снимается, шаг —
//!   «застряла». Второе нажатие, событие и «Продано вручную» алерта уже не найдут; успел человек — ничего не ведём.
//! - До любых запросов захват пишется в базу: не записан — алерт и шаг возвращаются, продажи нет; перезапуск после записи — остановлена.
//! - Продолжение — обычный «Перегон» (relay.rs run_as): здесь в плюс — продажа здесь (решение 417), иначе сравнение всех площадок, исходная
//!   среди них. Метка «вывод отклонён» для этого снимается ОДИН раз за сделку, отметка — готовая Deal.withdraw_closed (решение 685): по ней
//!   второй отказ снова ведёт в сверку, метка остаётся, и дальше только продажа здесь. Второй вывод не состоялся по другой причине (частота
//!   запросов) — предел отдельно от отказов площадки, Deal.withdraw_spent (withdraw_refused.rs): кнопкам человека он не мешает. Автоматом выводов не больше двух.
//! - «Перегона» отсюда нет (режим, предел, пауза, нет целей) — продажа здесь по порогу (relay_here.rs).
//!
//! Кто вызывает: withdraw_recovery/pass.rs. От чего зависит: ledger.rs (save_now), manual.rs, relay.rs, relay_here.rs, return_again.rs (job),
//! sell_loop.rs, withdraw_closed.rs (Mark, parked), coin_ride.rs, gateway/cash_signer.rs. Настройки: нет.

use crate::core::coin_key::CoinKey;
use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::sell_loop::{Job, hop};
use crate::core::types::StuckAlert;
use crate::core::withdraw_closed::{Mark, parked};
use crate::core::{coin_ride, ledger, manual, relay, relay_here, return_again};
use crate::notify::human as hu;

/// Захваченная сделка и что вернуть, если база не приняла запись.
struct Taken {
    alert: (StuckAlert, Deal),
    before: Deal,
    deal: Deal,
}

/// Захват (шапка). Принимает: ядро, id алерта, сделку, по которой решали (количество то же). Возвращает: None — её ведёт другой. Ошибок нет.
fn claim(core: &Core, id: &str, seen: &Deal) -> Option<Taken> {
    let mut deals = lk(&core.inner.deals);
    let d = deals.get_mut(&seen.id)?;
    let mut alerts = lk(&core.inner.alerts);
    let ours = alerts.get(id).is_some_and(|(a, _)| a.deal_id == seen.id && a.balance_recovery.is_some());
    if !ours || d.step != Step::WaitingHuman || d.qty != seen.qty || d.at != seen.at {
        return None;
    }
    let alert = alerts.remove(id)?;
    let before = d.clone();
    let place = hu::venue(&d.at.0);
    parked(d);
    if d.withdraw_closed.is_none() {
        d.withdraw_refused.retain(|v| *v != before.at);
        d.withdraw_closed = Some(Box::new(Mark { again: true, until: None }));
        d.withdraw_retried = true;
        d.note(format!("Монеты сделки на месте ({place}, Spot) — ведём её дальше: один раз снова сравниваем площадки (решение 695)"));
    } else {
        d.note(format!("Монеты сделки на месте ({place}, Spot) — вывод уже пробовали снова, продаём здесь (решение 695)"));
    }
    Some(Taken { alert, before, deal: d.clone() })
}

/// Захват не записан: сделка снова ждёт с тем же алертом, если её никто не взял. Ошибок нет.
fn give_back(core: &Core, t: Taken) {
    let mut deals = lk(&core.inner.deals);
    let Some(d) = deals.get_mut(&t.before.id).filter(|d| d.step == Step::Stuck) else {
        return;
    };
    *d = t.before;
    lk(&core.inner.alerts).insert(t.alert.0.id.clone(), t.alert);
}

/// Захват и продолжение (шапка). Принимает: ядро, id алерта, сделку, по которой решали, ключ счёта старого круга (None — обычная сделка).
/// Возвращает: текст ответа, не дожидаясь продажи. Ошибки: захват не записан в базу.
pub(super) async fn onward(core: &Core, id: &str, seen: &Deal, signer: Option<&str>) -> Result<String, String> {
    let Some(taken) = claim(core, id, seen) else {
        return Ok("Проверка уже завершена: сделку ведёт другое действие".into());
    };
    if let Some(e) = ledger::save_now(core, &seen.id).await {
        give_back(core, taken);
        manual::publish(core);
        return Err(format!("Продолжение не сохранено, сделка ждёт как прежде: {e}"));
    }
    manual::persist(core).await;
    let first = taken.before.withdraw_closed.is_none();
    run(core, taken.deal, first, signer.map(str::to_owned));
    Ok(format!("Сделка {}: монеты на месте, бот ведёт её дальше — итог придёт отдельно", seen.id))
}

/// Ведёт сделку своей задачей: кнопка отвечает сразу, признак ручной команды не переходит. Монета свободна — задача её держит; занята —
/// продолжаем без этого, как любой остаток. Не-async: будущее собирается в куче, круг типов «отказ → сверка → продолжение» разорван. Ошибок нет.
#[inline(never)]
fn run(core: &Core, deal: Deal, first: bool, signer: Option<String>) {
    let key = CoinKey::of(deal.held_asset());
    let held = coin_ride::take(core, &key);
    let c = core.clone();
    let work: Job = Box::pin(async move {
        if first && relay::possible(&c, &deal) {
            hop(return_again::job(&c, deal, true)).await;
        } else {
            let why = "после отказа вывода монеты на месте, перегона отсюда нет";
            Box::pin(relay_here::sell_here(&c, deal, why)).await;
        }
        if held {
            coin_ride::free_active(&c, &key);
        }
    });
    match signer {
        Some(s) => tokio::spawn(crate::gateway::cash_signer::scope(s, work)),
        None => tokio::spawn(work),
    };
}
