//! Файл: gateway/exit_scope.rs
//! Что делает: решение 247, п. В (Тигран 10.11: согласовано; независимое ревью: пороги ВХОДА закрывали ВЫХОД — после
//! покупки налог выше tax.max_sell_pct, влияние крючка выше hooks.max_impact_*_pct или проверка налогов «не прошла»,
//! котировки продажи нет → сделка Halted, кнопка тоже Halted) — признак задачи «продажа выхода из позиции»: монета уже
//! куплена, продать её нужно, пороги входа (отсев монет и пулов для новой сделки) к ней не применяются — продажа идёт по
//! измеренному выходу (проба/симуляция перед отправкой, пере-замер при откате minOut). Ставит ядро (core/trade_ops.rs:
//! котировка продажи сделки и сама продажа), читает адаптер DEX (quote/pool_tax.rs, quote/select.rs, quote/direct.rs).
//! Ядро о площадках не знает, адаптер — о ядре: признак живёт здесь, в шлюзе (как patience.rs exec_scope).
//! Дополнение 10.11 к 247/252 (t78, Тигран: согласовано): у признака — id сделки, чьи монеты продаются (None — продажа
//! не сделки или id не передан): адаптер DEX берёт для продажи ЭТОЙ сделки налоги, перепроверенные кошельком сделки
//! (venues/bsc_dex/check/deal_taxes.rs), остальные — общие.
//! Решение 496: номер ступени цены газа повторной продажи выхода (RUNG) — сколько раз продажа выхода этой сделки не
//! вошла в блок и была отменена (Deal.exit_misses). Ставит ядро вокруг котировки и ордера продажи сделки (rung_scope),
//! читает адаптер DEX (rung: exec/tx_fee.rs, quote/mod.rs — лестница к send.exit_gas_cap_gwei). Что это за число и
//! какая у ступени цена, шлюз не знает. Вне признака — 0 (обычная цена).
//! Решение 497 (M1): ручная операция — manual_scope (адаптер DEX note_manual: нужная цена газа выше потолка), подтверждение
//! газа — uncapped_scope / take_uncapped (первая отправка), carry — в задачу tokio.
//! Кто вызывает: core/trade_ops.rs (scope, rung_scope), core/sell.rs (rung_scope), venues/bsc_dex/quote/* (is_exit,
//! rung), venues/bsc_dex/exec/tx_fee.rs (rung), venues/bsc_dex/check/deal_taxes.rs (deal).
//! От чего зависит: tokio (task_local).
//! Настройки: нет.

use std::future::Future;

tokio::task_local! {
    /// Продажа выхода из позиции (котировка или исполнение) и id её сделки (None — не передан).
    static EXIT: Option<String>;
    /// Решение 496: номер ступени цены газа повторной продажи выхода (0 — первая попытка, обычная цена).
    static RUNG: u32;
    /// Решение 497 (M1): ручная операция человека — адаптер пишет сюда (потолок, нужная цена) газа в wei, если нужная
    /// цена выше потолка send.exit_gas_cap_gwei (вопрос «Продать?»).
    static MANUAL: std::cell::Cell<Option<(u128, u128)>>;
    /// Решение 497 (M1): человек подтвердил газ выше потолка — действует на все отправки этой ручной команды (первая и
    /// остаток — одна операция человека); «Нет» на повторный вопрос снимает признак для следующих (uncapped_handle).
    static UNCAPPED: std::sync::Arc<std::sync::atomic::AtomicBool>;
}

/// Решение 497 (M1): выполняет работу как ручную операцию (замер газа выше потолка). Возвращает: итог работы и
/// (потолок, нужная цена) wei, если адаптер записал превышение. Ошибок нет.
pub async fn manual_scope<F: Future>(work: F) -> (F::Output, Option<(u128, u128)>) {
    MANUAL
        .scope(std::cell::Cell::new(None), async move {
            let out = work.await;
            (out, MANUAL.with(|c| c.get()))
        })
        .await
}

/// Решение 497 (M1): ручная ли операция (идёт замер). Ошибок нет.
pub fn manual_active() -> bool {
    MANUAL.try_with(|_| ()).is_ok()
}

/// Решение 497 (M1): записать превышение потолка (потолок, нужная цена — wei). Вне ручной области — ничего. Ошибок нет.
pub fn note_manual(cap: u128, need: u128) {
    let _ = MANUAL.try_with(|c| c.set(Some((cap, need))));
}

/// Решение 497 (M1): выполняет работу с подтверждённым газом выше потолка — на первую отправку. Ошибок нет.
pub async fn uncapped_scope<F: Future>(work: F) -> F::Output {
    UNCAPPED.scope(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)), work).await
}

/// Решение 497 (M1): подтверждение ещё не использовано (для замера: вопроса нет). Ошибок нет.
pub fn uncapped_pending() -> bool {
    UNCAPPED.try_with(|a| a.load(std::sync::atomic::Ordering::Acquire)).unwrap_or(false)
}

/// Решение 497 (M1, доделка шага 10): признак подтверждения команды для трекера отправки — Some, пока подтверждение
/// действует; трекер ставит false по «Нет» (следующие отправки команды — с потолком). Ошибок нет.
pub fn uncapped_handle() -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
    UNCAPPED.try_with(|a| a.clone()).ok().filter(|a| a.load(std::sync::atomic::Ordering::Acquire))
}

/// Решение 497 (M1): перенести подтверждение в задачу tokio (задачи task-local не наследуют). Принимает: работу.
/// Возвращает: работу, которая выполнится в той же области подтверждения. Ошибок нет.
pub fn carry<F: Future>(work: F) -> impl Future<Output = F::Output> {
    let flag = UNCAPPED.try_with(|a| a.clone()).ok();
    async move {
        match flag {
            Some(a) => UNCAPPED.scope(a, work).await,
            None => work.await,
        }
    }
}

/// Выполняет работу как продажу выхода. Принимает: id сделки (None — не сделки или не известен), работу.
/// Возвращает: её итог. Ошибок нет.
pub async fn scope<F: Future>(deal: Option<&str>, work: F) -> F::Output {
    EXIT.scope(deal.map(str::to_string), work).await
}

/// Идёт ли продажа выхода. Вне признака — нет (расчёты, покупка, циклы, сухая сделка, предпроверка). Ошибок нет.
pub fn is_exit() -> bool {
    EXIT.try_with(|_| ()).is_ok()
}

/// Id сделки продажи выхода. None — вне признака или id не передан. Ошибок нет.
pub fn deal() -> Option<String> {
    EXIT.try_with(|d| d.clone()).ok().flatten()
}

/// Выполняет работу со ступенью цены газа продажи выхода (решение 496). Принимает: номер ступени (число подтверждённых
/// отмен продажи выхода этой сделки; 0 — обычная цена), работу. Возвращает: её итог. Ошибок нет. Работа — в куче: ордер продажи
/// дальше проходит через замок счёта и замер шагов, и каждый копировал бы его (решение 671).
pub fn rung_scope<F: Future>(n: u32, work: F) -> impl Future<Output = F::Output> {
    RUNG.scope(n, Box::pin(work))
}

/// Номер ступени цены газа продажи выхода. Вне признака — 0. Ошибок нет.
pub fn rung() -> u32 {
    RUNG.try_with(|n| *n).unwrap_or(0)
}
