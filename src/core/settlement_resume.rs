//! Файл: core/settlement_resume.rs.
//! Что делает: после холодного старта запускает один экземпляр ранее принятого денежного маршрута.
//! Кто вызывает: запуск ядра после чтения сделок из ledger.sqlite.
//! От чего зависит: опубликованный справочник и записи мандата с исходным кошельком.
//! Деньги не двигались — закрытие без денег (settlement_untouched.rs); ожидание справочника — строка журнала с паузой
//! usdt.return_retry_s.
//! Настройки: реквизиты и условия повтора читаются исполнителем; usdt.return_retry_s — пауза строки ожидания.
use super::{
    coin_key::CoinKey,
    engine::{Core, lk},
    settlement_cycle::{FIELD, Mandate},
};
use crate::storage::journal::Level;
pub(super) fn resume(core: &Core) {
    let list: Vec<_> = lk(&core.inner.deals)
        .values()
        .filter(|d| d.is_open() && d.plan.get(FIELD).is_some())
        .cloned()
        .collect();
    for d in list {
        let c = core.clone();
        // Решение 502: продолжение денежного маршрута сделки — путь сделки, класс Trade (как restart_resolve.rs).
        tokio::spawn(crate::gateway::urgency::scope(crate::gateway::urgency::Urgency::Trade, async move {
            let key = CoinKey::of(&d.direction.asset);
            if !super::coin_ride::take_settlement(&c, &key) {
                return;
            }
            let g = super::ride_guard::RideGuard {
                core: c,
                key,
                slot: super::ride_guard::Slot {
                    seat: super::coin_ride::Seat::Alone,
                    boarded: None,
                },
            };
            let res = match serde_json::from_value::<Mandate>(d.plan[FIELD].clone()) {
                Ok(p) => {
                    let mut d = d;
                    // П.3 аудита: деньги по сделке не двигались — закрыть без денег сразу, справочник не нужен.
                    let why = "прервана перезапуском до первого денежного шага";
                    if super::settlement_untouched::close_if_untouched(&g.core, &mut d, why).await {
                        return;
                    }
                    // Фоновые синхронизации каталогов начинают работу позже восстановления ledger. Настроенные
                    // попытки не расходуются на заведомо пустое состояние нового процесса. Пока справочника нет —
                    // причина повторяется в журнал с паузой usdt.return_retry_s (та же, что у повторов follow);
                    // не задана — одна строка, ожидание по событиям ядра.
                    let every = super::usdt_return_retry::plan(&g.core, &p.market.cex)
                        .map(|r| r.every)
                        .filter(|t| !t.is_zero());
                    let mut events = g.core.subscribe();
                    let mut next = Some(tokio::time::Instant::now());
                    loop {
                        let net =
                            super::engine::rd(&g.core.inner.networks).contains_key(&p.market.cex);
                        let coin = super::engine::rd(&g.core.inner.tickers)
                            .pos
                            .contains_key(&p.direction.asset);
                        if net && coin {
                            break;
                        }
                        let now = tokio::time::Instant::now();
                        if next.is_some_and(|t| now >= t) {
                            let missing = match (net, coin) {
                                (false, false) => "сети биржи и целевой монеты",
                                (false, true) => "сети биржи",
                                _ => "целевой монеты",
                            };
                            g.core
                                .inner
                                .deps
                                .log(
                                    Level::Info,
                                    "core.settlement_restore",
                                    Some(&p.market.cex.0),
                                    format!(
                                        "{}: ожидается справочник {missing} ({} на {}); сделка продолжится, когда он появится",
                                        d.id, p.direction.asset.ticker, p.market.cex.0
                                    ),
                                    None,
                                )
                                .await;
                            // Пауза не задана — строка одна, дальше только ожидание событий ядра.
                            next = every.map(|t| now + t);
                        }
                        let ev = match next {
                            Some(t) => tokio::select! {
                                ev = events.recv() => Some(ev),
                                _ = tokio::time::sleep_until(t) => None,
                            },
                            None => Some(events.recv().await),
                        };
                        if matches!(
                            ev,
                            Some(Err(tokio::sync::broadcast::error::RecvError::Closed))
                        ) {
                            return;
                        }
                    }
                    Box::pin(crate::gateway::quote_stage::settlement_if(
                        true,
                        super::settlement_run::follow(&g.core, d, &p),
                    ))
                    .await
                }
                Err(e) => Err(format!(
                    "Не удалось прочитать сохранённое расчётное поручение: {e}"
                )),
            };
            if let Err(e) = res {
                g.core
                    .inner
                    .deps
                    .log(Level::Error, "core.settlement_pending", None, e, None)
                    .await;
            }
        }));
    }
}
