//! Файл: venues/bsc_dex/send/track_manual.rs
//! Что делает: решение 497 (M1, spec-Q §2.17 п. 6; Р16.1 вариант Б, Р17.2, Р18.1) — трекер ручной продажи, которую
//! человек подтвердил по цене газа выше потолка (Watch.manual): лестницы нет. На сроке (send.max_wait_blocks без
//! квитанции) — ни замещения, ни отмены: ОДИН вопрос «Продать?» — событие WalletQueue{Busy, overdue, stall.ask =
//! GasAsk{deal, nonce, need_wei — цена now на этом блоке}} (ядро — manual.gas_reask); знак человека (контракт
//! Venue::manual_gas → wallet/queue_stall.rs ask) обрабатывается на ближайшей голове:
//! - [Да] — снова меряется now; now ≥ ⌈наибольшая поданная × (1 + send.cancel_gas_bump_pct)⌉ — замещение того же
//!   свопа по now (send/replace_step.rs; собрать нельзя — повторная подача последней подписанной), иначе повторная
//!   подача; отсчёт срока — заново, через срок без входа — снова один вопрос;
//! - [Нет] — признак снимается, вопрос гасится: предел send.queue_max_wait_s и финальная отмена снова действуют
//!   (отсчёт — от первой отправки).
//!
//! Пока вопрос жив, предел send.queue_max_wait_s и финальная отмена не действуют (send/track.rs ask_alive).
//! Кто вызывает: send/track_step.rs (модуль-потомок Fast), send/track.rs (ask_alive, manual_sign).
//! От чего зависит: quote/gas.rs (now), send/replace_step.rs, send/ladder.rs (need_of), wallet/queue_stall.rs,
//! send/stats.rs.
//! Настройки: send.gas_price_markup_pct (через GasPrice::wei — цена now, spec-Q §2.17 п. 6).

use alloy_primitives::U256;
use tokio::sync::mpsc;

use crate::core::types::{DexAccountId, GasAsk, WalletQueue, WalletQueueState};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::track_util::{Quiet, Watch};
use super::Fast;

/// Состояние вопроса ручной продажи.
pub struct Manual {
    pub deal: String,
    /// Признак подтверждения команды (exit_scope::uncapped_handle): «Нет» ставит false — остаток команды с потолком.
    flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Вопрос задан и ждёт знака.
    asked: bool,
    rx: Option<mpsc::UnboundedReceiver<bool>>,
}

impl Manual {
    /// Признак ручной продажи с подтверждённым газом. Ошибок нет.
    pub fn new((deal, flag): (String, std::sync::Arc<std::sync::atomic::AtomicBool>)) -> Self {
        Self {
            deal,
            flag,
            asked: false,
            rx: None,
        }
    }
}

/// Цена газа now на этом блоке (eth_gasPrice + send.gas_price_markup_pct). Ошибок нет: не прочитана — None.
async fn now(w: &Watch) -> Option<U256> {
    w.gas.wei(&w.ctx, &w.heads).await.ok()
}

impl Fast {
    /// Решение 497 (M1): вопрос ручной продажи жив — предел ожидания и финальная отмена не действуют. Ошибок нет.
    pub fn ask_alive(&self) -> bool {
        self.manual.as_ref().is_some_and(|m| m.asked)
    }

    /// Ручная продажа под вопросом (лестницы нет). Ошибок нет.
    pub fn is_manual(&self) -> bool {
        self.manual.is_some()
    }

    /// Что делает: срок без входа у ручной продажи — один вопрос «Продать?» (см. шапку). Принимает: что отслеживается,
    /// голову. Ошибок нет.
    pub async fn manual_deadline(&mut self, w: &Watch, quiet: &mut Quiet, head: u64) {
        let Some(m) = self.manual.as_mut() else {
            return;
        };
        if m.asked {
            return;
        }
        let Some(need) = now(w).await else {
            quiet
                .warn(
                    "manual_now",
                    format!("цена газа не прочитана (блок {head}) — вопрос на следующем сроке"),
                )
                .await;
            return;
        };
        let (tx, rx) = mpsc::unbounded_channel();
        m.rx = Some(rx);
        m.asked = true;
        // need_usdt пересчитывает ядро (core/queue_gas.rs) — у адаптера нет цены монеты газа.
        let ask = GasAsk {
            deal: m.deal.clone(),
            nonce: w.nonce,
            need_wei: need,
            need_usdt: Default::default(),
        };
        let stall =
            super::super::super::wallet::queue_stall::ask(w.queue.stall(), Some((ask, tx)), head);
        emit(w, stall);
        let msg = format!(
            "{} (nonce {}) не вошла за срок — вопрос «Продать?» по {need} wei",
            w.hash, w.nonce
        );
        w.ctx
            .log(Level::Warn, "send.manual_gas_ask", msg, None)
            .await;
    }

    /// Что делает: знак человека на ближайшей голове. Принимает: что отслеживается, список наших хешей, журнал,
    /// голову. Возвращает: true — знак обработан (отсчёт срока заново). Ошибок нет.
    pub async fn manual_sign(
        &mut self,
        w: &Watch,
        ours: &mut Vec<alloy_primitives::B256>,
        quiet: &mut Quiet,
        head: u64,
    ) -> bool {
        let Some(m) = self.manual.as_mut() else {
            return false;
        };
        let Some(yes) = m.rx.as_mut().and_then(|r| r.try_recv().ok()) else {
            return false;
        };
        m.asked = false;
        m.rx = None;
        let stall = super::super::super::wallet::queue_stall::ask(w.queue.stall(), None, head);
        if !yes {
            m.flag.store(false, std::sync::atomic::Ordering::Release);
            self.manual = None;
            emit(w, stall);
            w.ctx
                .log(
                    Level::Info,
                    "send.manual_gas_ask",
                    format!("nonce {}: «Нет» — потолок газа снова действует", w.nonce),
                    None,
                )
                .await;
            return true;
        }
        emit(w, stall);
        // Аудит 3D 2.3: нижняя граница — минимум каналов сделки (как автоматика, track_step.rs gas_floor).
        let floor = super::super::ladder::need_of(
            self.top,
            w.cfg.bump_pct,
            super::super::gas_floor(&w.ready),
        );
        match (now(w).await, floor) {
            (Some(p), Some(f)) if p >= f => match super::super::replace_step::sign(w, p).await {
                Ok(tx) => {
                    self.post_replace(w, ours, quiet, head, tx, p).await;
                }
                Err(why) => {
                    w.ctx
                        .log(
                            Level::Warn,
                            "send.replace_skipped",
                            format!("nonce {}: «Да», замещение не подано — {why}", w.nonce),
                            None,
                        )
                        .await;
                    self.resend(w, quiet, head).await;
                }
            },
            _ => {
                self.resend(w, quiet, head).await;
            }
        }
        true
    }
}

/// Событие очереди со stall (вопрос задан или снят); очередь занята другой транзакцией — не шлётся. Ошибок нет.
fn emit(w: &Watch, stall: Option<crate::core::types::Stall>) {
    let state = w.queue.state();
    if !matches!(&state, WalletQueueState::Busy { hash, .. } if *hash == w.hash) {
        return;
    }
    w.stats.emit(MarketEvent::WalletQueue(WalletQueue {
        venue: w.ctx.venue(),
        account: w.ctx.account.clone().map(DexAccountId),
        state,
        nonce_taken: None,
        note: None,
        overdue: true,
        stall: stall.map(Box::new),
        resolved: None,
    }));
}
