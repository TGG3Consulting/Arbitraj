//! Файл: core/settlement_cycle_gate.rs.
//! Что делает: решения прохода круга, когда автоматом круг дальше не пойдёт (вынесено из settlement_cycle.rs), —
//! сделка получает отметку settlement_stuck::FLAG, монета уходит в обычную продажу (settlement_stuck.rs):
//! - вывод монеты однозначно отклонён площадкой (запись шага в архиве попыток) — продажа здесь, как обычная сделка
//!   BSC «перевод не состоялся»;
//! - продажа круга на площадке продажи не исполнилась (ничего не продано, своей продажи в пути нет) — решение
//!   владельца 30.11.2026 «как на BSC»: продать, если выгодно, иначе режим застрявшей монеты, порог, алерт.
//!
//! Проверки выгодности после покупки нет (решение владельца 30.11.2026 «как на BSC»): монета после покупки всегда
//! выводится, решение — на площадке продажи.
//! Кто вызывает: settlement_cycle.rs (advance).
//! От чего зависит: settlement_effect.rs (refused_withdrawal), settlement_target.rs (settled), settlement_stuck.rs
//! (mark), settlement_cycle.rs (save).
//! Настройки: нет.
use super::{deal::Deal, engine::Core, settlement_cycle::Mandate, types::Side};

/// Что делает: отметка и сохранение. Принимает: ядро, сделку, причину. Возвращает: причину (сбой записи — дописан).
/// Ошибок нет.
async fn marked(core: &Core, deal: &mut Deal, e: String) -> String {
    super::settlement_stuck::mark(deal, &e);
    match super::settlement_cycle::save(core, deal).await {
        Ok(()) => e,
        Err(w) => format!("{e}; отметка не сохранена: {w}"),
    }
}

/// Что делает: вывод монеты не состоялся. Площадка однозначно отказала (запись шага в архиве попыток,
/// settlement_withdrawal.rs) — решение 220: не повторяем, отметка. Принимает: ядро, сделку, поручение, текст отказа.
/// Возвращает: текст отказа (сбой записи — дописан). Ошибок нет.
pub(super) async fn move_failed(core: &Core, deal: &mut Deal, p: &Mandate, e: String) -> String {
    let (m, d) = (&p.market, &p.direction);
    let db = &core.inner.deps.db;
    let refused = super::settlement_effect::refused_withdrawal(
        db,
        m,
        &deal.id,
        &d.buy_on,
        &d.sell_on,
        Some(&p.wallet),
    );
    if !refused.await.unwrap_or(false) {
        return e;
    }
    marked(core, deal, e).await
}

/// Что делает: продажа круга на площадке продажи вернула ошибку. Своей продажи в пути нет (записи нет или попытка
/// закрыта, settlement_target.rs settled) — монета на месте, как на BSC: отметка, обычная продажа. Продажа в пути
/// (исход неизвестен) — без отметки, проход повторится. Принимает: ядро, сделку, поручение, текст отказа.
/// Возвращает: текст отказа. Ошибок нет.
pub(super) async fn sell_failed(core: &Core, deal: &mut Deal, p: &Mandate, e: String) -> String {
    let v = &p.direction.sell_on;
    let quiet =
        super::settlement_target::settled(core, &p.market, &deal.id, &p.wallet, v, Side::Sell);
    if !quiet.await.unwrap_or(false) {
        return e;
    }
    marked(core, deal, format!("продажа круга не состоялась: {e}")).await
}

/// Что делает: продажа круга исполнилась, но ничего не продано (IOC без исполнения, решение 182 — ордер не
/// исполнился) — как на BSC: отметка, обычная продажа монеты на месте. Принимает: ядро, сделку. Возвращает: причину.
/// Ошибок нет.
pub(super) async fn sell_empty(core: &Core, deal: &mut Deal) -> String {
    let why = "ордер продажи круга не исполнился (продано 0)".to_string();
    marked(core, deal, why).await
}
