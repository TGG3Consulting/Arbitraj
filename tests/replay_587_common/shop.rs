//! Файл: tests/replay_587_common/shop.rs
//! Что делает: решение 613 — биржа, на которой «Купить газ» покупает монету: снимок стакана, сети монет и чем кончается ордер; ответ о
//! принятом выводе.
//! Кто вызывает: tests/replay_587_common/mod.rs, tests/core_gas_whole_613.rs. От чего зависит: arb::gateway::frozen, arb::core::types.

use arb::core::types::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::frozen::FrozenBook;

pub struct Shop {
    pub book: FrozenBook,
    pub nets: Vec<CoinNetworkInfo>,
    /// Код отказа ордера; None — исполнен целиком по лучшей цене.
    pub fails: Option<ErrorCode>,
}

/// Ответ о принятом выводе, у получателя — о депозите, которого нет в записи.
#[derive(Default)]
pub enum Status {
    /// Отправлен, хеш — из записи.
    #[default]
    Sent,
    /// Принят, хеша ещё нет.
    Pending,
    /// Отклонён после принятия.
    Rejected,
    /// Ответа на сам вывод нет, известен только хеш.
    Lost(Box<ChainTx>),
    /// Получатель отвечает: депозита ещё нет.
    Absent,
    /// Нет связи.
    Down,
}

impl Status {
    /// Просьба о выводе: ответ потерян — «исход неизвестен» с хешем.
    pub fn accept(&self, at: &VenueId) -> GatewayResult<()> {
        let Self::Lost(tx) = self else { return Ok(()) };
        Err(GatewayError::new(ErrorCode::OutcomeUnknown, Some(at.clone()), "ответа на вывод нет").with_tx((**tx).clone()))
    }

    /// Вопрос о депозите, которого нет в записи; None — как раньше, ответ не разобран.
    pub fn deposit(&self, at: &VenueId) -> Option<GatewayError> {
        match self {
            Self::Absent => Some(GatewayError::new(ErrorCode::DepositNotCredited, Some(at.clone()), "депозита ещё нет")),
            Self::Down => Some(Self::down(at)),
            _ => None,
        }
    }

    fn down(at: &VenueId) -> GatewayError {
        GatewayError::new(ErrorCode::Unreachable, Some(at.clone()), "нет связи")
    }

    pub fn reply(&self, at: &VenueId, id: &str) -> GatewayResult<TransferStatus> {
        match self {
            Self::Sent | Self::Lost(_) | Self::Absent => Ok(TransferStatus::Sent),
            Self::Down => Err(Self::down(at)),
            Self::Pending => Ok(TransferStatus::Pending),
            Self::Rejected => {
                let text = format!("вывод {id} отклонён");
                Err(GatewayError::new(ErrorCode::WithdrawRejected, Some(at.clone()), text))
            }
        }
    }
}

impl Shop {
    /// Ордер: отказ или исполнение; комиссия — ставка снимка в монете.
    pub fn order(&self, r: TradeRequest) -> GatewayResult<TradeResult> {
        if let Some(code) = self.fails {
            return Err(GatewayError::new(code, Some(r.venue), "ответ на ордер"));
        }
        let fee = Fee { asset: r.asset.ticker.clone(), amount: r.qty * self.book.fee.rate, usd: None, protocol: false };
        Ok(TradeResult {
            status: TradeStatus::Filled,
            filled_qty: r.qty,
            avg_price: self.book.book.asks[0].price,
            fees: vec![fee],
            venue_ref: "o613".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
            request: r,
        })
    }
}
