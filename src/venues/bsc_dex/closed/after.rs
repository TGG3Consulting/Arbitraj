//! Файл: venues/bsc_dex/closed/after.rs
//! Что делает: части закрытой отправки (closed/send.rs), вынесенные из неё: цена с поднятыми чаевыми, страж прерванной отправки и разбор
//! исхода — вошла, откатилась, не вошла.
//! Кто вызывает: closed/send.rs. От чего зависит: closed/{guard, late, stop}.rs, quote/gas_base.rs, exec/tip_gate.rs, wallet/nonce.rs.
//! Настройки: нет своих.

use alloy_primitives::{B256, U256};

use crate::core::types::TxOutcome;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::exec::{tip_gate, txs::Env};
use super::super::quote::gas_base;
use super::super::send::track_util::Tracked;
use super::super::send::tx_price::TxPrice;
use super::super::wallet::closed_row::Miss;
use super::super::wallet::nonce::Hold;
use super::path::Purpose;
use super::{guard, late, stop};

/// Цена с чаевыми `more` wei за газ; дороже предела пары или пула — прежняя. База блока та же, запросов нет. Ошибки: числа цены.
pub(super) fn raised(ctx: &Ctx, price: TxPrice, more: Option<u128>, cap: Option<U256>) -> GatewayResult<TxPrice> {
    let (Some(t), TxPrice::Eip1559(_, base)) = (more, price) else {
        return Ok(price);
    };
    let up = TxPrice::Eip1559(gas_base::fees_with(ctx, base, t)?, base);
    let fits = cap.is_none_or(|c| up.cap() <= c) && tip_gate::swap(ctx, &up).is_ok();
    Ok(if fits { up } else { price })
}

/// Исход известен, очередь уже решена. Разбор строителя и счёт невходов — отдельными задачами: итог сделки они не держат. Ошибок нет.
///
/// `miss` — None у разрешения (решение 730): монеты оно не меняет, следить за поздним входом и считать невходы незачем. Его откат
/// строителей не выключает: уходит оно с целью Sell, и отметка закрыла бы строителя настоящим продажам.
pub(super) async fn outcome(e: &Env, hold: &Hold, (hash, miss): (B256, Option<Miss>), purpose: Purpose, t: &Tracked) {
    match (t.outcome, &t.receipt, &t.cancel) {
        (TxOutcome::Included, ..) => {
            if let Some(m) = miss {
                stop::bought(&e.ctx, &m.coin);
            }
        }
        (TxOutcome::Reverted, Some(r), _) => {
            let (ctx, number) = (e.ctx.clone(), r.block_number.to());
            match miss {
                Some(_) => tokio::spawn(guard::reverted(ctx, e.stats.clone(), hash, number, purpose)),
                None => tokio::spawn(guard::approval(ctx, hash, number)),
            };
        }
        (TxOutcome::NotIncluded, _, None) => {
            let Some(miss) = miss else {
                return;
            };
            late::note(&e.ctx, &e.heads, &e.stats, hold.queue_ref(), miss.clone()).await;
            tokio::spawn(stop::missed(e.ctx.clone(), e.stats.clone(), miss));
        }
        _ => {}
    }
}

/// Отправка идёт, слежение не началось: сняли задачу — очередь остановлена с этой транзакцией (объявит и проверит
/// wallet/queue_watch.rs, снимет closed/late.rs, когда бандл истечёт).
pub(super) struct Unwatched {
    pub hold: Hold,
    pub nonce: u64,
    pub hash: B256,
    pub armed: bool,
}

impl Drop for Unwatched {
    fn drop(&mut self) {
        if self.armed {
            self.hold.halt("отправку бандла строителям прервали, исход выясняется".into(), self.nonce, self.hash);
        }
    }
}
