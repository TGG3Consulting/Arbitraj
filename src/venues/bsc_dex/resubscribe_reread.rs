//! Файл: venues/bsc_dex/resubscribe_reread.rs (модуль resubscribe::place::reread)
//! Что делает: решение 622 (К23) — адрес в записи кошелька не совпал с адресом ключа: всё, что площадка прочитала до
//! пароля, снимается сразу, потом читается заново уже под адресом ключа.
//! - drop_reads: задачи подписки остановлены, реестр рынка и реестр вселенной DEX ↔ DEX пусты — пулов, прочитанных под
//!   чужим адресом, нет; чтение, начатое раньше, итог не отдаст (эпоха адреса, pools/load_epoch.rs). Запросов нет;
//! - затем тот же список монет подписывается снова (своей задачей) до успеха: пауза — dex.verify_retry_s, не задана —
//!   feed.stale_after_ms (без неё подписка невозможна, node/heads.rs poll_every); правка любой настройки — повтор сразу.
//!   Ядро само не повторит: для него площадка подписана (core/sub_state.rs). Рынок остановили или подписали без нас —
//!   повтор прекращается. Сеанс вселенной собирается заново (связь с рынком).
//!
//! До конца drop_reads подписи на этой площадке нет (wallet/read_address.rs settled).
//! Кто вызывает: venue.rs (wallet_address_moved ← api/wallet_address.rs).
//! От чего зависит: resubscribe.rs (stop, change, last), place_tasks.rs (list_locked), universe_link.rs, parts_universe.rs.
//! Настройки: dex.verify_retry_s, feed.stale_after_ms [площадка DEX] — только чтение.

use std::time::Duration;

use tokio::sync::mpsc;

use crate::core::types::Asset;
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::Subs;
use super::Mode;
use crate::venues::bsc_dex::parts::Parts;
use crate::venues::bsc_dex::settings_wait;

impl Subs {
    /// Что делает: снять прочитанное и прочитать заново (см. шапку). Принимает: состояние адаптера. Возвращает
    /// управление, когда снято; чтение — фоном. Ошибок нет: сбой повторного чтения — в журнал.
    pub async fn reread(&self, p: &Parts) {
        let Some((assets, out)) = self.drop_reads(p).await else {
            return;
        };
        let (me, p) = (self.clone(), p.clone());
        tokio::spawn(async move { me.again(&p, assets, out).await });
    }

    /// Что делает: снимает прочитанное. Возвращает: последнюю подписку на рынок; None — рынка нет. Ошибок нет.
    async fn drop_reads(&self, p: &Parts) -> Option<(Vec<Asset>, mpsc::Sender<MarketEvent>)> {
        let _change = self.change.lock().await;
        let last = self.last.lock().unwrap_or_else(|x| x.into_inner()).clone();
        if last.is_some() {
            self.stop(p).await;
        } else {
            p.registry.retain(|_| false);
        }
        if let Some(u) = p.universe.get() {
            u.reg.retain(|_| false);
            p.market_link.poke();
        }
        last
    }

    /// Что делает: подписка тем же списком до успеха (см. шапку). Ошибок нет: причина — в журнал, одна запись на причину.
    async fn again(&self, p: &Parts, assets: Vec<Asset>, out: mpsc::Sender<MarketEvent>) {
        let mut settings = settings_wait::watch(&p.ctx);
        let mut told = String::new();
        loop {
            {
                let _change = self.change.lock().await;
                let taken = self.last.lock().unwrap_or_else(|x| x.into_inner()).is_some();
                if taken || self.place.mode() != Mode::R {
                    return;
                }
                let Err(e) = self.list_locked(p, assets.clone(), out.clone()).await else {
                    let text = "адрес кошелька исправлен — пулы перечитаны под адресом ключа (решение 622)".to_string();
                    p.ctx.log(Level::Info, "dex.wallet_address", text, None).await;
                    return;
                };
                if told != e.message {
                    let text = format!("адрес кошелька исправлен, пулы ещё не перечитаны — повторяем: {}", e.message);
                    p.ctx.log(Level::Error, "dex.wallet_address", text, None).await;
                    told = e.message;
                }
            }
            tokio::select! {
                _ = pause(p) => {}
                c = settings.next() => if c.is_none() { return },
            }
        }
    }
}

/// Пауза перед повтором (см. шапку); нет ни одной — ждём правку настройки. Ошибок нет.
async fn pause(p: &Parts) {
    let every = p.ctx.int("dex.verify_retry_s").map(Duration::from_secs);
    match every.or_else(|_| p.ctx.int("feed.stale_after_ms").map(Duration::from_millis)) {
        Ok(d) => tokio::time::sleep(d).await,
        Err(_) => std::future::pending().await,
    }
}
