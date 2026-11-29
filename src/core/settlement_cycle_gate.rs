//! Файл: core/settlement_cycle_gate.rs.
//! Что делает: два решения прохода круга между покупкой и выводом монеты (вынесено из settlement_cycle.rs):
//! проверка выхода после покупки (до первого вывода монеты) и разбор отказа вывода монеты. В обоих случаях, когда
//! автоматом круг дальше не пойдёт, сделка получает отметку settlement_stuck::FLAG — монета уходит в продажу здесь,
//! как обычная сделка BSC «перевод не состоялся» (settlement_stuck.rs).
//! Кто вызывает: settlement_cycle.rs (advance).
//! От чего зависит: settlement_model.rs (after_buy), settlement_effect.rs (previous_withdrawal, refused_withdrawal),
//! settlement_stuck.rs (mark), settlement_cycle.rs (save).
//! Настройки: нет.
use super::{deal::Deal, engine::Core, settlement_cycle::Mandate};
use rust_decimal::Decimal;

/// Что делает: вывода монеты ещё не было — выход считается от купленного (settlement_model::after_buy); не покрывает
/// исходное вложение или худшая цена продажи ниже сохранённой — отметка и отказ. Вывод уже записан — проверки нет.
/// Принимает: ядро, сделку, поручение, купленное количество. Ошибки: отказ проверки, модель, журнал шагов, запись.
pub(super) async fn exit_after_buy(
    core: &Core,
    deal: &mut Deal,
    p: &Mandate,
    bought: Decimal,
) -> Result<(), String> {
    let (m, d) = (&p.market, &p.direction);
    let db = &core.inner.deps.db;
    let prior = super::settlement_effect::previous_withdrawal(
        db,
        m,
        &deal.id,
        &d.buy_on,
        &d.sell_on,
        Some(&p.wallet),
    );
    if prior.await.map_err(|e| e.message)?.is_some() {
        return Ok(());
    }
    let exit = super::settlement_model::after_buy(core, d, bought).await?;
    if exit.sell_limit >= p.sell_limit
        && exit.proceeds_quote - exit.other_costs_quote - exit.reserve_quote >= deal.invested
    {
        return Ok(());
    }
    let why =
        "После покупки фактический объём и текущий спрос не покрывают перевод и исходное вложение";
    // Как обычная сделка, где перевод не состоялся: монета — в продажу здесь (settlement_stuck.rs).
    super::settlement_stuck::mark(deal, why);
    super::settlement_cycle::save(core, deal).await?;
    Err(why.into())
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
    super::settlement_stuck::mark(deal, &e);
    match super::settlement_cycle::save(core, deal).await {
        Ok(()) => e,
        Err(w) => format!("{e}; отметка не сохранена: {w}"),
    }
}
