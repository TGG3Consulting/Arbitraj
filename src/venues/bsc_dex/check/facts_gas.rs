//! Файл: venues/bsc_dex/check/facts_gas.rs
//! Что делает: решение 583 (часть A; критика реализации В4) — газ перевода токенов с диска (вид token_gas) живёт отдельно от
//! свежего замера и со сроком, как факты пулов: у каждой записи своё «годен до» (время замера + check.facts_max_age_s).
//! - load: не истёкшие строки — в память Disk (раз на процесс, из facts_restore.rs restore); токен со свежим замером
//!   пропускается;
//! - gas: газ токена, если срок не вышел (таймеров нет — срок сверяется при чтении, как facts_use.rs fresh);
//! - forget_gas: снимается свежей пробой (check/state.rs set_transfer_gas) и вместе с Disk-фактами монеты
//!   (facts_record.rs settle); clear_gas — при снятой настройке (R11, facts_restore.rs step).
//!
//! Кто вызывает: check/state.rs (transfer_gas, set_transfer_gas), check/facts_restore.rs, check/facts_record.rs.
//! От чего зависит: storage/venue_state.rs, check/facts_disk.rs (TokenGas), check/facts_use.rs (Disk).
//! Настройки: check.facts_max_age_s [площадка DEX] (срок передаёт facts_restore.rs).

use alloy_primitives::Address;
use chrono::{DateTime, Duration, Utc};

use crate::storage::venue_state;

use super::super::pools::listen::Pools;
use super::facts_disk::{self, TokenGas};
use super::facts_use::Disk;

impl Disk {
    /// Газ перевода токена с диска, пока срок не вышел. Ошибок нет.
    pub fn gas(&self, token: &Address) -> Option<u64> {
        let m = self.gas.lock().unwrap_or_else(|p| p.into_inner());
        m.get(token).filter(|(_, expires)| Utc::now() < *expires).map(|(g, _)| *g)
    }

    /// Кладёт газ перевода с диска: (газ, годен до). Ошибок нет.
    pub fn keep_gas(&self, token: Address, gas: u64, expires: DateTime<Utc>) {
        self.gas.lock().unwrap_or_else(|p| p.into_inner()).insert(token, (gas, expires));
    }

    /// Газ токена с диска снят (свежая проба или конфликт монеты, Б1). Ошибок нет.
    pub fn forget_gas(&self, token: &Address) {
        self.gas.lock().unwrap_or_else(|p| p.into_inner()).remove(token);
    }

    /// Газ с диска снят у всех токенов (настройку сняли, R11). Ошибок нет.
    pub fn clear_gas(&self) {
        self.gas.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }
}

/// Строки token_gas — в память (см. шапку). Принимает: окружение, срок. Ошибок нет (база не прочитана — газа с диска нет).
pub async fn load(p: &Pools, age: u64) {
    let db = p.ctx.journal.db();
    let Ok(rows) = venue_state::list(db, p.ctx.place.id, facts_disk::GAS_KIND, "").await else { return };
    let now = Utc::now();
    for (id, body) in rows {
        let (Ok(t), Ok(g)) = (id.parse::<Address>(), serde_json::from_str::<TokenGas>(&body)) else { continue };
        let expires = g.at + Duration::seconds(age as i64);
        if g.v == facts_disk::FORMAT && expires > now && p.checks.transfer_gas(&t).is_none() {
            p.checks.facts().keep_gas(t, g.gas, expires);
        }
    }
}
