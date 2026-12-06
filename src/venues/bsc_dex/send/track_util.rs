//! Файл: venues/bsc_dex/send/track_util.rs
//! Что делает: части трекера транзакции (send/track.rs): что отслеживать (Watch), итог (Tracked), итог по найденной
//! квитанции со счётчиками канала, журнал без спама — одна запись на смену состояния (сбой узла, нет блоков,
//! отмена не ушла), причина последнего сбоя — для итога «исход неизвестен»; журнал хешей отправленных отмен (CancelLog —
//! «чем найти», exec/txs.rs, exec/swap_ctx.rs: позднее выяснение узнаёт, чья квитанция заняла nonce).
//! Кто вызывает: send/track.rs, exec/txs.rs.
//! От чего зависит: send/receipt.rs, send/stats.rs, send/ready.rs, send/tx.rs (SendCfg), node/heads.rs, ctx.rs.
//! Настройки: нет своих.
//!
//! «В блоке» засчитывается каналу, только если отправляли в один канал (ответ техлида в Issue #7, send/README.md).

use alloy::signers::local::PrivateKeySigner;
use alloy_primitives::{Address, B256, U64};

use crate::core::types::TxOutcome;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::heads::Heads;
use super::ready::Ready;
use super::receipt::Receipt;
use super::stats::Stats;
use super::tx::SendCfg;

/// Хеши отмен, отправленных трекером (send/cancel.rs), по порядку. Общий с вызывающим (exec/txs.rs): виден и после
/// паники или отмены задачи трекера — «чем найти» не теряет отмены, которые уже могли занять nonce.
pub type CancelLog = std::sync::Arc<std::sync::Mutex<Vec<B256>>>;

/// Что делает: хеши отмен из журнала (отравленный замок — данные как есть). Принимает: журнал. Ошибок нет.
pub fn cancels_of(log: &CancelLog) -> Vec<B256> {
    match log.lock() {
        Ok(v) => v.clone(),
        Err(p) => p.into_inner().clone(),
    }
}

/// Решение 496: что слежение за одиночной транзакцией оставляет решению об очереди (send/settle.rs) — журнал отмен
/// (остановленная очередь проверяет и их квитанции, wallet/auto_release.rs) и блок отправки (журнал send.final).
#[derive(Clone, Default)]
pub struct Follow {
    pub cancels: CancelLog,
    pub sent_block: u64,
    /// Последняя подписанная отмена и каналы — трекер кладёт их сюда, когда кончает слежение итогом «исход не
    /// установлен»: остановленная очередь продолжает подавать эту отмену (wallet/auto_release.rs).
    pub resend: ResendSlot,
}

/// Решение 496: последняя подписанная отмена для повторной подачи из остановленной очереди — уже подписанные байты
/// (ключ и настройки не читаются) и то, что прочитано до отправки исходной (решение 398): каналы и числа блоков.
pub struct Resend {
    pub hash: B256,
    pub raw: alloy_primitives::Bytes,
    /// Каналы исходной транзакции.
    pub ready: Vec<Ready>,
    /// send.bundle_max_blocks — предел блока бандла = голова + это число.
    pub bundle_max: u64,
    /// send.max_wait_blocks — раз во сколько блоков подавать.
    pub every: u64,
}

/// Место для Resend, общее у трекера и решения об очереди.
pub type ResendSlot = std::sync::Arc<std::sync::Mutex<Option<Resend>>>;

/// Итог ожидания.
pub struct Tracked {
    pub outcome: TxOutcome,
    /// Квитанция исходной транзакции (в блоке / откат).
    pub receipt: Option<Receipt>,
    /// Отмена, занявшая nonce: хеш и квитанция (исходная не попала).
    pub cancel: Option<(B256, Receipt)>,
    /// Исход не установлен (лимиты отмены, время ожидания) — причина; очередь останавливается до ручной проверки.
    pub unresolved: Option<String>,
}

impl Tracked {
    /// Итог без квитанций. Ошибок нет.
    pub fn bare(outcome: TxOutcome, unresolved: Option<String>) -> Self {
        Self {
            outcome,
            receipt: None,
            cancel: None,
            unresolved,
        }
    }
}

/// Что отслеживать. Решение 497 (Q3): копируется подающим отмену после пополнения газа (send/gas_feed.rs).
#[derive(Clone)]
pub struct Watch {
    pub ctx: Ctx,
    pub heads: Heads,
    pub stats: Stats,
    /// Каналы исходной транзакции (сделка: только частные).
    pub ready: Vec<Ready>,
    /// Решение 497 (R2, К-9): каналы пустой отмены — частные и public; выбраны до отправки исходной (решение 398).
    pub cancel_ready: Vec<Ready>,
    pub cfg: SendCfg,
    pub hash: B256,
    pub variants: Option<super::tip_variants::Manifest>,
    pub nonce: u64,
    pub from: Address,
    /// Цена газа исходной транзакции (решение 435: legacy — gasPrice, тип 2 — maxFee и чаевые; send/tx_price.rs).
    pub price: super::tx_price::TxPrice,
    pub sent_block: u64,
    /// Каналы, принявшие (или не ответившие ясно) — для счётчиков.
    pub channels: Vec<String>,
    /// Решение 497 (К-4): ручка полос отправки — поздние ответы каналов; None — ждали всех.
    pub lanes: Option<super::dispatch_early::Accepted>,
    /// Журнал отправленных отмен (каждая принятая каналом отмена — сюда, send/track.rs).
    pub cancels: CancelLog,
    /// Решение 497 (R1): сборщик замещения (только своп без брони, BSC legacy); None — на сроке только пустая отмена.
    pub replace: Option<super::super::exec::replace::Rebuild>,
    /// Решение 497 (R1): хеши поданных замещений этого nonce — вошедшее замещение = исполненный своп.
    pub subs: std::sync::Arc<std::sync::Mutex<Vec<B256>>>,
    /// Решение 398: подписант кошелька исходной транзакции — получен до отправки; им подписываются отмены (после
    /// отправки кошелёк счёта и ключ не перечитываются: смена маппинга не подменит кошелёк отмены).
    pub key: PrivateKeySigner,
    /// Решение 416: chainId сети (dex.evm_chain_id), прочитан до отправки исходной — им подписываются отмены.
    pub chain_id: u64,
    /// Подтверждённый GasPriceOracle Base для всех замен исходной транзакции.
    pub op_oracle: Option<super::super::node::op_fees::Oracle>,
    /// Решение 496: состояние очереди кошелька без удержания — событие «занята сверх срока» шлётся, только пока
    /// очередь занята этой транзакцией.
    pub queue: super::super::wallet::queue_ref::QueueRef,
    /// Решение 496: куда положить последнюю подписанную отмену при итоге «исход не установлен» (Follow.resend).
    pub resend: ResendSlot,
    /// Решение 496 / 398: ключ очереди кошелька (строка хешей отмен в SQLite), прочитан до отправки исходной —
    /// отмена настройки и маппинг кошельков не читает.
    pub queue_key: String,
    /// Решение 497 (E1): момент первой отправки исходной (до подачи в каналы).
    pub sent_at: chrono::DateTime<chrono::Utc>,
    /// Решение 497 (E1): подпись операции «продажа EDEN» (exec/op_label.rs), прочитана до отправки.
    pub op: String,
    /// Решение 497 (M1): ручная продажа с подтверждённым газом выше потолка — id сделки (вопрос вместо лестницы).
    pub manual: Option<(String, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    /// Решение 497 (M1): цена газа now для вопроса и замещения после «Да» (quote/gas.rs).
    pub gas: super::super::quote::gas::GasPrice,
}

impl Watch {
    /// Тариф и политика исходной транзакции закреплены до подписи, включая режим без отмен секвенсора.
    pub(super) fn strict_replacement(&self) -> bool {
        matches!(self.price, super::tx_price::TxPrice::Eip1559(..)) && self.cfg.drop_wait.is_none()
    }

    /// Решение 496: «быстрая платная отмена» — только legacy-транзакция сети без окна «выброшена» (BSC). Base и
    /// Ethereum (тип 2) и Arbitrum (drop_wait) идут прежними ветками трекера.
    pub(super) fn fast(&self) -> bool {
        matches!(self.price, super::tx_price::TxPrice::Legacy(_)) && self.cfg.drop_wait.is_none()
    }
}

/// Итог по найденной квитанции (индекс 0 — исходная, больше — отмена). Ошибок нет.
pub fn landed(w: &Watch, ours: &[B256], i: usize, r: Receipt) -> Tracked {
    let sub = w
        .subs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&ours[i]);
    let swap = sub
        || ours[i] == w.hash
        || w.variants
            .as_ref()
            .is_some_and(|m| m.variants.iter().any(|v| v.hash == ours[i]));
    if !swap {
        return Tracked {
            outcome: TxOutcome::NotIncluded,
            receipt: None,
            cancel: Some((ours[i], r)),
            unresolved: None,
        };
    }
    let ok = r.status == U64::from(1u8);
    let actual = w.variants.as_ref().map(|m| m.channels(ours[i]));
    // Решение 497 (К-4): полосы ещё ждут ответа — исход по каналам неизвестен, «в блоке» никому не засчитывается;
    // иначе — по снимку всех принявших (с поздними).
    let lanes = w.lanes.as_ref().map(super::dispatch_early::snapshot);
    let open = lanes.as_ref().is_some_and(|l| !l.pending.is_empty());
    let sent: Vec<String> = match lanes {
        Some(l) => [l.accepted, l.uncertain].concat(),
        None => w.channels.clone(),
    };
    if open {
        // нет засчёта: исход по каналам неизвестен
    } else if let ids @ [_, _, ..] = actual.as_deref().unwrap_or(&sent) {
        // spec-K К-6: принимали несколько каналов — «в блоке, вместе с другими» каждому.
        for id in ids {
            w.stats.update(id, |s| s.included_shared += 1);
        }
    } else if let [id] = actual.as_deref().unwrap_or(&sent) {
        let gas = r.gas_bnb();
        w.stats.update(id, |s| {
            s.included += 1;
            if !ok {
                s.reverted += 1;
                if let Some(g) = gas {
                    s.gas_wasted_bnb += g;
                }
            }
        });
    }
    Tracked {
        outcome: if ok {
            TxOutcome::Included
        } else {
            TxOutcome::Reverted
        },
        receipt: Some(r),
        cancel: None,
        unresolved: None,
    }
}

/// Журнал трекера без спама: запись — только когда меняется вид сбоя (или он прошёл).
pub struct Quiet {
    ctx: Ctx,
    hash: B256,
    last: Option<&'static str>,
    reason: String,
}

impl Quiet {
    /// Новый журнал трекера транзакции. Ошибок нет.
    pub fn new(ctx: &Ctx, hash: B256) -> Self {
        Self {
            ctx: ctx.clone(),
            hash,
            last: None,
            reason: String::new(),
        }
    }

    /// Сбой вида `kind`: в журнал, если вид сменился. Ошибок нет.
    pub async fn warn(&mut self, kind: &'static str, msg: String) {
        self.reason = msg.clone();
        if self.last != Some(kind) {
            self.last = Some(kind);
            let text = format!("{}: {msg}", self.hash);
            self.ctx.log(Level::Warn, "send.track", text, None).await;
        }
    }

    /// Ожидание вида `kind` (не сбой, например глубина своей квитанции — send/track_look.rs): в журнал одна запись
    /// (информация) на переход; причина — для итога, если ожидание не кончится до send.queue_max_wait_s. Ошибок нет.
    pub async fn wait(&mut self, kind: &'static str, msg: String) {
        self.reason = msg.clone();
        if self.last != Some(kind) {
            self.last = Some(kind);
            let text = format!("{}: {msg}", self.hash);
            self.ctx.log(Level::Info, "send.track", text, None).await;
        }
    }

    /// Сбой вида `kind` прошёл: в журнал одна запись. Ошибок нет.
    pub async fn ok(&mut self, kind: &'static str) {
        if self.last == Some(kind) {
            self.last = None;
            let text = format!("{}: снова отвечает ({kind})", self.hash);
            self.ctx.log(Level::Info, "send.track", text, None).await;
        }
    }

    /// Причина последнего сбоя (пусто — сбоев не было). Ошибок нет.
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// Следующий блок. None — блока нет за feed.stale_after_ms или поток закрыт (в журнал через quiet). Ошибок нет.
pub async fn next_head(
    rx: &mut tokio::sync::watch::Receiver<Option<super::super::node::heads::Head>>,
    cfg: &SendCfg,
    quiet: &mut Quiet,
) -> Option<u64> {
    match tokio::time::timeout(cfg.stale, rx.changed()).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => {
            quiet
                .warn("heads", "поток новых блоков закрыт".into())
                .await;
            tokio::time::sleep(cfg.stale).await;
            return None;
        }
        Err(_) => {
            quiet
                .warn(
                    "heads",
                    "нет новых блоков дольше feed.stale_after_ms".into(),
                )
                .await;
            return None;
        }
    }
    quiet.ok("heads").await;
    rx.borrow_and_update().as_ref().map(|h| h.number)
}

/// Приёмник блоков. Ошибок нет.
pub fn heads_rx(
    h: &Heads,
) -> tokio::sync::watch::Receiver<Option<super::super::node::heads::Head>> {
    h.watch()
}
