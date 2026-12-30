//! Файл: core/manual_return.rs
//! Что делает: «Вернуть боту» (решение 37): монеты человека возвращаются в учёт по реальному свободному
//! балансу площадки (не больше взятого), вложенное — пропорционально; дальше — продажа по общим правилам
//! (sell.rs). Плюс данные экрана «Ручное управление» для api.
//! Кто вызывает: core/commands.rs; api (Core::manual).
//! От чего зависит: manual.rs, manual_own/claim.rs (запись «Беру на себя»), manual_halted.rs (on_hand — реальный баланс), manual_wait.rs (решение 405: ожидание окончания
//! сделок монеты и список ожиданий экрана), deal.rs, ledger.rs, sell.rs.
//! Настройки: risk.min_bnb_balance — через native.rs (газовая монета на DEX, dex.gas_ticker, — сверх резерва на газ,
//! решение 62).

use rust_decimal::Decimal;

use crate::core::types::{ManualHolding, StuckAlert};

use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// «Вернуть боту»: количество — реальный свободный баланс монеты на площадке (не больше взятого);
/// вложенное — пропорционально. Возвращает: текст. Ошибки: нет записи, баланс не получен или нулевой.
pub async fn return_to_bot(core: &Core, holding_id: &str) -> Result<String, String> {
    let found = lk(&core.inner.holdings).get(holding_id).map(|(h, _)| h.clone());
    let h = found.ok_or(format!("записи {holding_id} нет"))?;
    // Решение 118 (Я-2): по монете одна сделка — идёт другая, возврат подождёт (монеты остаются у человека).
    let key = super::coin_key::CoinKey::of(&h.asset);
    if !super::coin_ride::take(core, &key) {
        // Решение 405 (ответ Тиграна на ревью Н3): не отказ — ждём окончания идущих сделок монеты (manual_wait.rs).
        let old = format!(
            "по {} сейчас идёт другая сделка — «Вернуть боту» после её окончания",
            h.asset.ticker
        );
        return super::manual_wait::defer(core, &key, &h.asset.ticker, old);
    }
    // Решение 587: запись снимается под замком — «Продано вручную» и «Вернуть боту» не ведут сделку вдвоём; ошибка — назад.
    let r = match super::manual_own::claim::take_holding(core, holding_id) {
        Ok((h, old)) => {
            let r = Box::pin(return_locked(core, h.clone(), old.clone())).await;
            if r.is_err() {
                super::manual_own::claim::give_back(core, h, old);
                // Решение 770: K мог прийти, пока записи не было, — оценка прежней сделки ждала бы следующего.
                super::proceeds_wait::wake(core);
            }
            r
        }
        Err(e) => Err(e),
    };
    if r.is_err() {
        super::coin_ride::free_active(core, &key);
    }
    r
}

/// «Вернуть боту» под замком монеты: замок снимается, когда продажа закончится (или при ошибке — вызывающим).
async fn return_locked(core: &Core, h: ManualHolding, old: Deal) -> Result<String, String> {
    let key = super::coin_key::CoinKey::of(&h.asset);
    // Реальный свободный баланс (BNB на DEX — сверх резерва и газа продажи, решение 62) — manual_halted::on_hand.
    let (qty, gas_note) =
        super::manual_halted::on_hand(core, &old, &h.venue, &h.asset, h.qty).await?;
    let share = if h.qty.is_zero() {
        Decimal::ZERO
    } else {
        qty / h.qty
    };
    let mut deal = Deal::new(
        format!("{}r", old.id),
        old.direction.clone(),
        old.plan.clone(),
        old.plan_profit_usd,
    );
    deal.at = h.venue.clone();
    deal.position_asset = old.position_asset.clone();
    // Решение 132: «Вернуть боту» — тем же кошельком DEX, что и исходная сделка.
    deal.dex_account = super::dex_account::of(core, &old)?;
    // Решение 770: деньги — по сети прежней сделки: открытая прежней сборкой после «Беру на себя» её не меняет.
    deal.cash_net = old.cash_net.clone();
    // Решение 770: доля вложенного — в той же валюте сети; валюты и K — прежнего входа. Не учтённая комиссия остаётся не учтённой.
    deal.cash = old.cash.clone();
    deal.uncounted = old.uncounted.clone();
    deal.qty = qty;
    deal.invested = old.invested * share;
    deal.spent = old.spent * share;
    // Решение 257: статьи затрат — той же долей.
    deal.cost_items = super::deal_book::share(&old.cost_items, share);
    deal.step = Step::Selling;
    deal.note(format!(
        "«Вернуть боту»: {qty} по реальному балансу (было взято {})",
        h.qty
    ));
    if let Some(n) = gas_note {
        deal.note(n);
    }
    // Решение 53: доля предварительного убытка «Беру на себя» переходит к сделке «Вернуть боту».
    let mut old = old;
    // Решение 770: выручка, ждущая K, — той же долей (критик П5.2, М3).
    super::proceeds_ledger::carry(&mut old, &mut deal, share);
    super::daily::transfer(core, &mut old, &mut deal, share).await;
    super::ledger::save(core, &old).await;
    super::manual::persist(core).await;
    super::ledger::save(core, &deal).await;
    let text = crate::notify::human::Msg::new(crate::notify::human::OK, "Монеты возвращены боту")
        .kv(
            "Монеты",
            format!(
                "{} {} на {}",
                crate::notify::human::qty(qty),
                h.asset.ticker,
                crate::notify::human::venue(&h.venue.0)
            ),
        )
        .line("Бот продаст их по общим правилам")
        .id(&deal.id)
        .render();
    core.inner
        .deps
        .notify("manual.returned", Some(&h.venue.0), &text)
        .await;
    let c = core.clone();
    tokio::spawn(async move {
        super::sell::sell_or_stuck(&c, deal).await;
        super::coin_ride::free_active(&c, &key);
    });
    Ok(text)
}

impl Core {
    /// Экран «Ручное управление» (GET /api/manual): алерты, монеты человека, остановленные сделки, «USDT не вернулись»
    /// (usdt, решение 163) и записи с кнопками
    /// (records, решение 156: core/manual_feed.rs).
    pub fn manual(&self) -> serde_json::Value {
        let alerts: Vec<StuckAlert> = lk(&self.inner.alerts)
            .values()
            .filter(|(a, _)| a.visible())
            .map(|(a, _)| a.clone())
            .collect();
        let holdings: Vec<ManualHolding> = lk(&self.inner.holdings)
            .values()
            .map(|(h, _)| h.clone())
            .collect();
        // Решение 100: остановленные сделки, ждущие разбора («Продать сейчас», «Продано вручную»).
        let halted = self.halted();
        // Решение 156: записи с кнопками — экран рисует кнопки из них (те же, что уходят в Telegram).
        let records = self.manual_records();
        // Решение 163: закрытые сделки, чьи USDT не вернулись (manual_cash.rs).
        let usdt = self.usdt_not_returned();
        // Решение 405 (ответ Тиграна на ревью Н3): ручные действия, ждущие окончания сделок монеты (manual_wait.rs).
        let waits = super::manual_wait::list(self);
        // Решение 405 (ревью 4, Н2): резерв возвратов USDT по площадкам и кошелькам (cash_return_hold_view.rs).
        let reserves = super::cash_return_hold_view::rows(self);
        serde_json::json!({
            "alerts": alerts, "holdings": holdings, "halted": halted, "usdt": usdt, "records": records,
            "waits": waits, "reserves": reserves
        })
    }
}
