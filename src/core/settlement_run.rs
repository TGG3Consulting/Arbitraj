//! Файл: core/settlement_run.rs.
//! Что делает: сохраняет допуск полного денежного маршрута и ведёт единственного исполнителя сделки.
//! Кто вызывает: обычный исполнитель после предпроверки и загрузка журнала при старте.
//! От чего зависит: маппинг, исходные реквизиты, лимит капитала и подтверждение каждой операции.
//! Отказ прохода до первого движения денег — закрытие без денег (settlement_untouched.rs), как BSC до покупки.
//! Повторы исчерпаны или не заданы, либо проход отметил безнадёжность — settlement_stuck.rs (позиция застрявшей
//! монеты, ожидание с заметкой при неизвестном исходе или остановка без повтора; живые GPS/KOR/MOEW 29.11.2026).
//! Конверсия USDC → USDT не прошла по нашей цене (отметка settlement_convert_miss.rs) — остановка сразу, без повторов.
//! Исполненная конверсия вышла за средства этапа (settlement_cash.rs OVER) — остановка сразу, без повторов.
//! Настройки: пороги прибыли, лимиты сделки и интервал повторной сверки.
use super::{
    coin_key::CoinKey,
    costs::Calc,
    deal::{Deal, Step},
    engine::{Core, lk},
    settlement_accounts::Accounts,
    settlement_cycle::{self, FIELD, Mandate},
    settlement_market::Market,
    types::DexAccountId,
};
use crate::storage::journal::Level;

pub(super) fn pending(core: &Core, key: &CoinKey) -> bool {
    lk(&core.inner.deals).values().any(|d| {
        d.is_open() && d.plan.get(FIELD).is_some() && CoinKey::of(&d.direction.asset) == *key
    })
}

pub(super) async fn begin(
    core: &Core,
    m: &Market,
    plan: &Calc,
    wallet: &DexAccountId,
    decided: chrono::DateTime<chrono::Utc>,
    (slot, snapshot): (
        Option<super::withdraw_limit::Slot>,
        Option<super::withdraw_recovery::Snapshot>,
    ),
) -> Result<(), String> {
    let d = &plan.direction;
    m.ensure(core)?;
    super::executor::buy_gate(core)?;
    super::risk::can_open(core, d)?;
    let accounts = Accounts::read(core, m, wallet).await?;
    let model = crate::gateway::quote_stage::final_scope(super::settlement_model::evaluate(
        core, d, plan.qty,
    ))
    .await?;
    super::settlement_entry::thresholds(core, &model, plan.spend_max)?;
    if model.wallet != *wallet || model.buy_limit > plan.buy_worst {
        return Err("Кошелёк или предельная цена покупки изменились до открытия".into());
    }
    for (a, b) in [(&d.buy_on, &d.sell_on), (&d.sell_on, &d.buy_on)] {
        if let Some(e) = super::transfers::poll_missing(core, a, b) {
            return Err(e);
        }
    }
    let free = super::limits::free_now(core, &m.cex, None, &m.quote).await?;
    let held = super::usdt_hold::held(core, &m.cex, None).amount;
    if free
        .checked_sub(held)
        .is_none_or(|available| available < model.capital_quote)
    {
        return Err("Исходный свободный остаток после резерва меньше потребности круга".into());
    }
    let mandate = Mandate {
        market: m.clone(),
        direction: d.clone(),
        wallet: wallet.clone(),
        accounts: accounts.binding(),
        target_cex: super::venue_ticker::ticker_on(core, &d.asset, &m.cex),
        target_dex: super::venue_ticker::ticker_on(core, &d.asset, &m.dex),
        qty: plan.qty,
        buy_limit: model.buy_limit,
        sell_limit: model.sell_limit,
        quote_cap: model.capital_quote,
        leg: model.leg,
    };
    let mut data = serde_json::to_value(plan).map_err(|e| e.to_string())?;
    data[FIELD] = serde_json::to_value(&mandate).map_err(|e| e.to_string())?;
    let mut deal = {
        // Резерв одного исходного счёта и одного кошелька распределяется атомарно между монетами.
        static OPEN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        let busy = lk(&core.inner.deals).values().any(|d| {
            d.is_open()
                && d.plan.get(FIELD).is_some_and(|v| {
                    v.pointer("/accounts/cex").and_then(|v| v.as_str())
                        == data[FIELD]
                            .pointer("/accounts/cex")
                            .and_then(|v| v.as_str())
                        || (v.pointer("/market/evm_chain_id")
                            == data[FIELD].pointer("/market/evm_chain_id")
                            && v.pointer("/accounts/wallet")
                                == data[FIELD].pointer("/accounts/wallet"))
                })
        });
        if busy {
            return Err("Ранее принятое поручение удерживает расчётный счёт или кошелёк".into());
        }
        super::ledger::open(core, d, data, model.profit_quote, Some(wallet.clone()))
    };
    deal.decided_at = Some(decided);
    // Решение 515: снимок Spot/Funding до покупки (не ждём его: не готов или старше 3 с — None), как обычная ветка.
    deal.withdrawal_balance_before =
        snapshot.and_then(|s| super::withdraw_recovery::take_snapshot(core, &deal, s));
    deal.note(format!(
        "Расчёт через {} и {}, предел списания {} {}",
        m.asset.ticker, m.quote, mandate.quote_cap, m.quote
    ));
    if let Some(s) = slot {
        super::withdraw_limit::bind(core, &deal.id, s);
    }
    if let Err(e) = settlement_cycle::save(core, &deal).await {
        // Сделка уже в учёте памяти: денег не двигали — закрыть без денег, иначе она держала бы бронь и замок счёта.
        super::settlement_untouched::close_if_untouched(core, &mut deal, &e).await;
        return Err(e);
    }
    if let Some(check) = &plan.sigma_check {
        check.enqueue(core, plan.at, &deal.id, 0);
    }
    follow(core, deal, &mandate).await
}

pub(super) async fn follow(core: &Core, mut deal: Deal, p: &Mandate) -> Result<(), String> {
    let mut repeats = 0;
    loop {
        let retry =
            super::usdt_return_retry::plan(core, &p.market.cex).filter(|r| !r.every.is_zero());
        let exhausted = retry.as_ref().is_none_or(|r| repeats >= r.max);
        let outcome = async {
            if super::dex_account::of_direction(&core.inner.deps, &p.direction)
                .await?
                .as_ref()
                != Some(&p.wallet)
            {
                return Err("Изменился маппинг исходного кошелька".into());
            }
            let accounts = Accounts::read(core, &p.market, &p.wallet).await?;
            accounts
                .run(
                    core,
                    p,
                    Box::pin(crate::gateway::quote_stage::final_scope(
                        settlement_cycle::advance(core, &mut deal, p, exhausted),
                    )),
                )
                .await
        }
        .await;
        match outcome {
            Ok(()) => {
                if let Some(plan) = deal.plan.as_object_mut() {
                    plan.remove("settlement_pending");
                }
                super::ledger::finish(
                    core,
                    &mut deal,
                    Step::Closed,
                    "На исходной бирже подтверждена выручка в валюте учёта",
                )
                .await;
                // Решение арбитра 28.11.2026: выделенный остаток монеты — продажа застрявшей монеты BSC (вне круга).
                super::settlement_rest::run(core, &deal).await;
                return Ok(());
            }
            Err(reason) => {
                // Решение владельца 30.11.2026 (T-SETTLE-IOC): конверсия не прошла по нашей цене — сразу «Ручное
                // управление», без повторов (settlement_convert_miss.rs).
                if super::settlement_convert_miss::halt_if_marked(core, &mut deal).await {
                    return Ok(());
                }
                // Живая TOSHI 30.11.2026: ордер конверсии уже исполнен, но вышел за средства этапа (настоящее
                // превышение, не шум float — шум убран, gateway/pair_amount.rs) — повтор сверит тот же итог, ждать нечего:
                // сразу «Ручное управление» с цифрами (settlement_cash.rs OVER).
                if super::settlement_cash::over(&reason) {
                    let why = format!(
                        "{reason} — автоматом не продолжить, решает человек (Ручное управление)"
                    );
                    super::ledger::finish(core, &mut deal, Step::Halted, &why).await;
                    return Ok(());
                }
                // Как BSC до покупки: денег не двигали — сделка закрывается без денег (settlement_untouched.rs).
                if super::settlement_untouched::close_if_untouched(core, &mut deal, &reason).await {
                    return Ok(());
                }
                let text = format!("Сверка денежного маршрута {}: {reason}", deal.id);
                if deal.plan.get("settlement_pending").and_then(|v| v.as_str())
                    != Some(reason.as_str())
                {
                    deal.plan["settlement_pending"] = serde_json::Value::String(reason);
                    deal.note(text.clone());
                    settlement_cycle::save(core, &deal).await?;
                    core.inner
                        .deps
                        .log(
                            Level::Warn,
                            "core.settlement_pending",
                            Some(&p.market.cex.0),
                            &text,
                            None,
                        )
                        .await;
                }
                // Живые GPS/KOR/MOEW 29.11.2026: раньше по исчерпании повторов сделка оставалась открытой молча.
                // Теперь — позиция застрявшей монеты, ожидание с заметкой или остановка (settlement_stuck.rs).
                let text = deal
                    .plan
                    .get("settlement_pending")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned();
                let how = (exhausted, retry.is_some());
                if super::settlement_stuck::take(core, &mut deal, p, &text, how).await {
                    return Ok(());
                }
                let Some(retry) = retry else { return Ok(()) };
                repeats += 1;
                tokio::time::sleep(retry.every).await;
            }
        }
    }
}
