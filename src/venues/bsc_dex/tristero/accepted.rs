//! Шлюз подписи Tristero (суд 23.12.2026): подписывать можно только роутеру, чей код разобран и чьё исполнение чужого
//! ордера записано в этой сети, и только после приёмки записи (accepted.json, поле accepted). Причина закрытия видна на
//! экране кошелька (state → api/wallets_sources.rs) и в событии dex.rfq_skipped.
//! Разбор роутера V3 (tests/data/arbitrum_tristero_2026-12-23/router.json: код Arbitrum = проверенному Sourcify исходнику
//! вне immutable; send() → TristeroLib.pullTokens, _fill, sweep):
//! - списывает только филлер ордера (order.filler == msg.sender), до deadline, ровно srcQuantity, один раз по nonce Permit2;
//! - TAKER: списание и выплата target — в одной транзакции; выплата ≥ minOut ≥ minQuantity, иначе откат целиком;
//! - TAKER, у которого монета = валюта, роутер списывает без выплаты — не подписывается;
//! - MARGIN, RELAY, CROSS, EXTERNAL — выплаты в той же транзакции нет: такие order_type не подписываются.
//!
//! Кто вызывает: check.rs, api/wallets_sources.rs (state). От чего зависит: accepted.json, mod.rs (Config).
//! Настройки (только читает): tristero.trading, tristero.contracts, dex.evm_chain_id.
use super::wire::Quote;
use alloy_primitives::{Address, B256};
use serde::Deserialize;
use std::sync::LazyLock;

/// Разобранный роутер сети и единственный подписываемый тип ордера.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Row {
    pub(super) chain: u64,
    pub(super) router: Address,
    pub(super) code_keccak: B256,
    pub(super) order_type: String,
    pub(super) record: String,
    pub(super) accepted: bool,
    /// Чего не хватает до приёмки — текст для экрана.
    pub(super) missing: String,
}

/// Строки accepted.json; файл собран с программой, его разбор проверяет accepted_tests.rs.
pub(super) static ROWS: LazyLock<Vec<Row>> =
    LazyLock::new(|| serde_json::from_str(include_str!("accepted.json")).unwrap_or_default());

/// Что делает: принятая запись сети. Ошибки: почему подпись закрыта.
pub(super) fn open(rows: &[Row], chain: u64) -> Result<&Row, String> {
    let row = rows
        .iter()
        .find(|r| r.chain == chain)
        .ok_or_else(|| format!("подпись закрыта: для сети {chain} нет записи роутера и исполненного ордера"))?;
    if !row.accepted {
        return Err(format!("подпись закрыта: {} (роутер {}, запись {})", row.missing, row.router, row.record));
    }
    Ok(row)
}

impl Row {
    /// Что делает: сверяет котировку и keccak из tristero.contracts с разобранным роутером. Ошибки: что разошлось.
    pub(super) fn allows(&self, q: &Quote, keccak: B256) -> Result<(), String> {
        if q.router != self.router || keccak != self.code_keccak {
            return Err(format!("роутер {} или его код — не тот, что разобран ({})", q.router, self.router));
        }
        if q.src == q.dst {
            return Err("монета и валюта выплаты — один токен: роутер такой ордер списывает без выплаты".into());
        }
        if q.order_type != self.order_type {
            return Err(format!("тип ордера {} не подписывается (только {})", q.order_type, self.order_type));
        }
        Ok(())
    }
}

/// Что делает: строка состояния источника для экрана. Возвращает: None — источник выключен (tristero.trading).
pub(crate) fn state(settings: &crate::settings::store::Store, venue: &str) -> Option<String> {
    let at = crate::settings::read::At { venue: Some(venue), coin: None };
    if !settings.flag("tristero.trading", at).unwrap_or(false) {
        return None;
    }
    let Ok(chain) = settings.integer("dex.evm_chain_id", at) else {
        return Some("подпись закрыта: у площадки не задана сеть (dex.evm_chain_id)".into());
    };
    Some(match open(&ROWS, chain) {
        Ok(r) => format!("подпись разрешена роутеру {}, тип {}", r.router, r.order_type),
        Err(why) => why,
    })
}
