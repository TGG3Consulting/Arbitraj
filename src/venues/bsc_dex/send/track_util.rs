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
}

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

/// Что отслеживать.
pub struct Watch {
    pub ctx: Ctx,
    pub heads: Heads,
    pub stats: Stats,
    /// Каналы исходной транзакции — в них же уходит отмена.
    pub ready: Vec<Ready>,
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
    /// Журнал отправленных отмен (каждая принятая каналом отмена — сюда, send/track.rs).
    pub cancels: CancelLog,
    /// Решение 398: подписант кошелька исходной транзакции — получен до отправки; им подписываются отмены (после
    /// отправки кошелёк счёта и ключ не перечитываются: смена маппинга не подменит кошелёк отмены).
    pub key: PrivateKeySigner,
    /// Решение 416: chainId сети (dex.evm_chain_id), прочитан до отправки исходной — им подписываются отмены.
    pub chain_id: u64,
    /// Подтверждённый GasPriceOracle Base для всех замен исходной транзакции.
    pub op_oracle: Option<super::super::node::op_fees::Oracle>,
}

impl Watch {
    /// Тариф и политика исходной транзакции закреплены до подписи, включая режим без отмен секвенсора.
    pub(super) fn strict_replacement(&self) -> bool {
        matches!(self.price, super::tx_price::TxPrice::Eip1559(..)) && self.cfg.drop_wait.is_none()
    }
}

/// Итог по найденной квитанции (индекс 0 — исходная, больше — отмена). Ошибок нет.
pub fn landed(w: &Watch, ours: &[B256], i: usize, r: Receipt) -> Tracked {
    let swap = ours[i] == w.hash || w.variants.as_ref().is_some_and(|m| m.variants.iter().any(|v|v.hash == ours[i]));
    if !swap {
        return Tracked {
            outcome: TxOutcome::NotIncluded,
            receipt: None,
            cancel: Some((ours[i], r)),
            unresolved: None,
        };
    }
    let ok = r.status == U64::from(1u8);
    let actual = w.variants.as_ref().map(|m|m.channels(ours[i]));
    if let [id] = actual.as_deref().unwrap_or(&w.channels) {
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
