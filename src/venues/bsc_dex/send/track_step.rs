//! Файл: venues/bsc_dex/send/track_step.rs
//! Что делает: решение 496 — шаг «быстрой платной отмены» трекера (send/track.rs), только для legacy-транзакции сети
//! без окна «выброшена» (Watch::fast, BSC). Транзакция не вошла в блок за send.max_wait_blocks, nonce не занят:
//! 1. один раз — событие ядру «очередь занята сверх срока» (WalletQueue.overdue): ворота новых входов кошелька
//!    закрываются. Шлётся по наступлению срока, до попытки отмены и независимо от её итога, и только если очередь
//!    занята этой транзакцией (аудит F-5, К8);
//! 2. решение по отмене — send/ladder.rs cancel_step: новая цена по лестнице к потолку send.exit_gas_cap_gwei (или
//!    «прошлая + надбавка» без потолка), повторная подача последней подписанной отмены, остановка (потолок не задан и
//!    цена упёрлась в send.cancel_max_gas_gwei — как до релиза). Лимит send.cancel_max_attempts очередь не
//!    останавливает: после него та же отмена подаётся повторно во все каналы исходной транзакции;
//! 3. монеты газа не хватает на цену ступени — попытка по наименьшей цене замены; не хватает и на неё: подписанная
//!    отмена уже есть — её повторная подача; не подписана ни одна — остановка очереди с причиной (К7);
//! 4. хеш новой отмены — в список слежения и журнал отмен («чем найти») ДО подачи в каналы (К3); «последняя
//!    подписанная отмена» запоминается только после успешной подписи (К2).
//!
//! Предел по времени — send.queue_max_wait_s от запуска слежения (первая проверка цикла трекера, не меняется); по
//! его истечении последняя подписанная отмена и каналы передаются остановленной очереди (leave → Follow.resend →
//! wallet/auto_release.rs), которая продолжает её подавать.
//! Решение 497 (R1): на обычной ступени — сначала замещение того же свопа (send/replace_step.rs; только Watch.replace —
//! своп без брони), не собралось — пустая отмена по той же цене и дальше только отмены; финальный срок
//! (ladder::final_term) — одна пустая отмена по need во все частные каналы и public, дальше её повтор. Повтор
//! замещения — только в частные каналы.
//! Решение 497 (E1): первая платная попытка открывает застревание, каждая новая подписанная — событие со stall
//! (send/stall_emit.rs).
//! Кто вызывает: send/track.rs.
//! От чего зависит: send/ladder.rs, send/cancel.rs (sign, post), send/mod.rs (resubmit, gas_floor), send/track_util.rs
//! (Watch, Quiet, Resend), send/stats.rs (событие ядру), wallet/queue_ref.rs.
//! Настройки: нет (всё — из SendCfg, прочитано до отправки исходной: решение 398).

use alloy_primitives::{B256, Bytes, U256};
use serde_json::json;

use crate::core::types::AttemptKind;
use crate::gateway::errors::ErrorCode;
use crate::storage::journal::Level;

use super::cancel;
use super::ladder::{self, CancelStep};
use super::track_util::{Quiet, Resend, Watch};
use super::tx_price::TxPrice;

/// Состояние отмен одной транзакции.
pub struct Fast {
    /// Номер попытки отмены (растёт и на неушедших).
    attempt: u64,
    /// Наибольшая цена, уже подписанная с этим nonce (исходная или отмена), wei.
    top: U256,
    /// Последняя подписанная отмена: хеш, байты, цена.
    last: Option<(B256, Bytes, U256)>,
    /// Событие «занята сверх срока» уже отправлено.
    overdue: bool,
    /// Запись журнала о повторной подаче уже сделана (одна на транзакцию).
    resent: bool,
    /// Решение 497 (R1): начало слежения и момент прошлого шага — для финального срока (ladder::final_term).
    started: std::time::Instant,
    prev: Option<std::time::Instant>,
    /// Финальная пустая отмена уже подписана (Р14 Б3: один раз, дальше повтор).
    final_done: bool,
    /// Решение 497 (R1): замещение ещё возможно (раз «собрать нельзя» — дальше только отмены).
    replace_ok: bool,
    /// Решение 497 (M1): ручная продажа с подтверждённым газом выше потолка — вопрос вместо лестницы (track_manual.rs).
    manual: Option<manual::Manual>,
}

#[path = "track_manual.rs"]
pub mod manual;

impl Fast {
    /// Состояние для транзакции; None — не «быстрая платная отмена» (другая сеть). Ошибок нет.
    pub fn new(w: &Watch) -> Option<Self> {
        w.fast().then(|| Self {
            attempt: 0,
            top: w.price.cap(),
            last: None,
            overdue: false,
            resent: false,
            started: std::time::Instant::now(),
            prev: None,
            final_done: false,
            replace_ok: w.replace.is_some(),
            manual: w.manual.clone().map(manual::Manual::new),
        })
    }

    /// Дополнение к причине остановки по сроку (К5; текст — решение 497 Q1: старые хеши nonce «наши» и для следующей
    /// операции). Пусто — подписанной отмены нет. Ошибок нет.
    pub fn note(&self) -> &'static str {
        if self.last.is_some() {
            "; отмена подаётся дальше, очередь снимется сама по квитанции; можно снять вручную: если войдёт старая \
             отмена или старая транзакция, следующая операция кошелька будет повторена автоматически"
        } else {
            ""
        }
    }

    /// Что делает: слежение кончилось итогом «исход не установлен» — последняя подписанная отмена и каналы уходят
    /// остановленной очереди (Follow.resend). Принимает: что отслеживалось (каналы забираются). Ошибок нет.
    pub fn leave(self, w: &mut Watch) {
        let Some((hash, raw, _)) = self.last else {
            return;
        };
        let sub = w
            .subs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&hash);
        let ready = if sub {
            std::mem::take(&mut w.ready)
        } else {
            std::mem::take(&mut w.cancel_ready)
        };
        let r = Resend {
            hash,
            raw,
            ready,
            bundle_max: w.cfg.bundle_max,
            every: w.cfg.max_wait,
        };
        *w.resend.lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
    }

    /// Событие ядру «очередь занята сверх срока» — один раз и только пока очередь занята этой транзакцией; решение 497
    /// (E1): оно же открывает застревание (stall, send/stall_emit.rs). В SQLite не пишется. Ошибок нет.
    fn announce(&mut self, w: &Watch, head: u64) {
        if self.overdue {
            return;
        }
        self.overdue = true;
        super::stall_emit::open(w, head);
    }

    /// Что делает: один шаг отмены (см. шапку). Принимает: что отслеживается, список наших хешей nonce (новая отмена
    /// добавляется до подачи), журнал трекера, текущий блок. Возвращает: None — слежение продолжается; Some(причина) —
    /// исход не установлен, очередь останавливается. Ошибок нет: сбои подписи и каналов — в журнал, повтор на
    /// следующем сроке.
    pub async fn step(
        &mut self,
        w: &Watch,
        ours: &mut Vec<B256>,
        quiet: &mut Quiet,
        head: u64,
    ) -> Option<String> {
        self.announce(w, head);
        // Решение 497 (M1): ручная продажа с подтверждённым газом — один вопрос вместо лестницы и отмен.
        if self.is_manual() {
            self.manual_deadline(w, quiet, head).await;
            return None;
        }
        self.attempt += 1;
        let cfg = &w.cfg;
        let Some(need) = ladder::need_of(self.top, cfg.bump_pct, super::gas_floor(&w.cancel_ready))
        else {
            let msg = format!("цена замены от {} wei не считается (блок {head})", self.top);
            quiet.warn("cancel_price", msg).await;
            return None;
        };
        let signed = self.last.is_some();
        // Решение 497 (R1): финальный срок — следующий шаг уже за send.queue_max_wait_s (длительность прошлого срока
        // меряется, числа блока не зашито).
        let now = std::time::Instant::now();
        let at = |t: std::time::Instant| t.duration_since(self.started).as_secs_f64();
        let last = ladder::final_term(
            0.0,
            self.prev.map(at),
            at(now),
            cfg.queue_max_wait.as_secs_f64(),
        );
        self.prev = Some(now);
        let step = ladder::cancel_step(
            cfg.ladder.as_ref(),
            cfg.cancel_max_wei,
            cfg.cancel_max_attempts,
            self.attempt,
            need,
            signed,
            last,
            self.final_done,
        );
        let is_final = matches!(step, CancelStep::Final(_));
        let price = match step {
            CancelStep::Stop => {
                return Some(format!(
                    "цена газа следующей отмены {need} wei выше send.cancel_max_gas_gwei"
                ));
            }
            CancelStep::Resend => return self.resend(w, quiet, head).await,
            CancelStep::New(p) => p,
            // Решение 497 (R1, Р13.11 С2, Р14 Б3): финальная пустая отмена — один раз, в каналы отмены (частные и
            // public — Watch.cancel_ready, К-9).
            // Аудит 3D 1.1: final_done — только после успешной подписи и подачи (ниже); сбой — повтор на следующем сроке.
            CancelStep::Final(p) => p,
        };
        // Решение 497 (R1): обычная ступень (не финальная) — сначала замещение того же свопа по этой цене; не собралось —
        // пустая отмена по той же цене, замещение больше не пробуется.
        if self.replace_ok && !is_final {
            match super::replace_step::sign(w, price).await {
                Ok(tx) => return self.post_replace(w, ours, quiet, head, tx, price).await,
                Err(why) => {
                    self.replace_ok = false;
                    let msg = format!(
                        "{} (nonce {}): замещение не подано — {why}; дальше пустая отмена",
                        w.hash, w.nonce
                    );
                    w.ctx
                        .log(Level::Warn, "send.replace_skipped", msg, None)
                        .await;
                }
            }
        }
        // К7: ступень → наименьшая цена замены → отказ.
        let mut tx = cancel::sign(w, TxPrice::Legacy(price), head)
            .await
            .map(|s| (s, price));
        if need < price && matches!(&tx, Err(e) if e.code == ErrorCode::InsufficientBalance) {
            tx = cancel::sign(w, TxPrice::Legacy(need), head)
                .await
                .map(|s| (s, need));
        }
        let (tx, price) = match tx {
            Ok(x) => x,
            Err(e) if e.code == ErrorCode::InsufficientBalance && signed => {
                return self.resend(w, quiet, head).await;
            }
            Err(e) if e.code == ErrorCode::InsufficientBalance => {
                // Решение 497 (Q3): нехватка (есть / нужно) и подающий — в память застревания: событие остановки несёт
                // gas_short (ядро: gas.buy_needed), остановленная очередь подпишет отмену, когда монета придёт.
                if let Some(short) = super::gas_feed::shortage(w, need).await {
                    let feed = super::gas_feed::make(w, self.top);
                    super::super::wallet::queue_stall::set_short(w.queue.stall(), short, feed);
                }
                return Some(format!("нет монеты газа на отмену: {}", e.message));
            }
            Err(e) => {
                let msg = format!(
                    "отмена (nonce {}, {price} wei) не подписана: {}",
                    w.nonce, e.message
                );
                quiet.warn("cancel", msg).await;
                return None;
            }
        };
        let before = (self.top, self.last.clone());
        self.top = self.top.max(price);
        self.last = Some((tx.hash, tx.raw.clone(), price));
        // К3: хеш — в список слежения и «чем найти» до подачи (отмена, отклонённая сейчас и принятая на повторе, тоже
        // может занять nonce).
        ours.push(tx.hash);
        match w.cancels.lock() {
            Ok(mut v) => v.push(tx.hash),
            Err(p) => p.into_inner().push(tx.hash),
        }
        match cancel::post(w, &tx, head).await {
            Ok(d) => {
                if is_final {
                    self.final_done = true;
                }
                quiet.ok("cancel").await;
                let msg = format!(
                    "{} не попала за send.max_wait_blocks — отмена {} (nonce {}, {price} wei)",
                    w.hash, tx.hash, w.nonce
                );
                let ms: serde_json::Map<String, serde_json::Value> =
                    d.ms.iter()
                        .map(|(id, ms)| (id.clone(), json!(ms)))
                        .collect();
                let data = json!({
                    "hash": w.hash, "cancel": tx.hash, "nonce": w.nonce, "step": self.attempt,
                    "price_wei": price.to_string(), "head": head, "resend": false, "channels_ms": ms,
                });
                w.ctx
                    .log(Level::Warn, "send.tx_not_included", msg, Some(data))
                    .await;
            }
            Err(e) => {
                // Хеш не записан в SQLite (отмена в каналы не подавалась) — она не «последняя подписанная»: повторно
                // подавать можно только отмену, чей хеш сохранён.
                if matches!(e.code, ErrorCode::Internal | ErrorCode::OutcomeUnknown) {
                    (self.top, self.last) = before;
                }
                let msg = format!(
                    "отмена (nonce {}, {price} wei) не ушла: {}",
                    w.nonce, e.message
                );
                quiet.warn("cancel", msg).await;
            }
        }
        // Решение 497 (E1): поданная попытка (хеш записан, не откачена выше) — событие со stall.
        if self.last.as_ref().is_some_and(|l| l.0 == tx.hash) {
            super::stall_emit::attempt(w, tx.hash, AttemptKind::Cancel, price, head);
        }
        None
    }

    /// Решение 497 (R1): подача подписанного замещения: хеш — в слежение и в список замещений до подачи, оно же —
    /// последняя подписанная попытка (повтор подаёт его). Возвращает: None (слежение продолжается). Ошибок нет.
    async fn post_replace(
        &mut self,
        w: &Watch,
        ours: &mut Vec<B256>,
        quiet: &mut Quiet,
        head: u64,
        tx: super::super::wallet::signer::SignedTx,
        price: U256,
    ) -> Option<String> {
        self.top = self.top.max(price);
        self.last = Some((tx.hash, tx.raw.clone(), price));
        ours.push(tx.hash);
        w.subs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(tx.hash);
        super::stall_emit::attempt(w, tx.hash, AttemptKind::Replace, price, head);
        let msg = match super::replace_step::post(w, &tx, head).await {
            Ok(_) => {
                quiet.ok("cancel").await;
                format!(
                    "{} не попала за send.max_wait_blocks — замещение {} (nonce {}, {price} wei)",
                    w.hash, tx.hash, w.nonce
                )
            }
            Err(e) => format!(
                "замещение {} (nonce {}) не ушло: {}",
                tx.hash, w.nonce, e.message
            ),
        };
        let data = json!({ "hash": w.hash, "replacement": tx.hash, "nonce": w.nonce, "step": self.attempt,
            "price_wei": price.to_string(), "head": head });
        w.ctx
            .log(Level::Warn, "send.tx_not_included", msg, Some(data))
            .await;
        None
    }

    /// Повторная подача последней подписанной отмены во все каналы исходной транзакции с новым пределом блока; запись
    /// журнала с ответами каналов — одна на транзакцию. Возвращает: None (слежение продолжается). Ошибок нет.
    async fn resend(&mut self, w: &Watch, quiet: &mut Quiet, head: u64) -> Option<String> {
        let (hash, raw, price) = self.last.clone()?;
        // Решение 497 (R2): повтор замещения (сделка) — только частные каналы; пустой отмены — каналы отмены.
        let sub = w
            .subs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&hash);
        let to = if sub { &w.ready } else { &w.cancel_ready };
        let lanes = super::resubmit(&w.ctx, to, &raw, head + w.cfg.bundle_max).await;
        if lanes.iter().all(|(_, _, refused)| refused.is_some()) {
            let msg = format!(
                "повторная подача отмены {hash} (nonce {}): ни один канал не принял",
                w.nonce
            );
            quiet.warn("cancel", msg).await;
        } else {
            quiet.ok("cancel").await;
        }
        if !self.resent {
            self.resent = true;
            let answers: serde_json::Map<String, serde_json::Value> = lanes
                .iter()
                .map(|(id, ms, refused)| (id.clone(), json!({ "ms": ms, "refused": refused })))
                .collect();
            let data = json!({
                "hash": w.hash, "cancel": hash, "nonce": w.nonce, "step": self.attempt,
                "price_wei": price.to_string(), "head": head, "resend": true, "channels": answers,
            });
            let msg = format!(
                "{} не попала за send.max_wait_blocks — отмена {hash} подаётся повторно (nonce {}, {price} wei), дальше — \
                 раз в send.max_wait_blocks без записей",
                w.hash, w.nonce
            );
            w.ctx
                .log(Level::Warn, "send.tx_not_included", msg, Some(data))
                .await;
        }
        None
    }
}
