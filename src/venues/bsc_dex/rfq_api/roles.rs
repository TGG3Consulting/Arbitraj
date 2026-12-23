//! Закреплённые контракты исполнения RFQ (решение 585 ч. 4, К13 критики: роль задаётся настройкой площадки, как
//! dexalot.roles). Строка настройки *.roles: «router <адрес> <keccak кода>» или для прокси
//! «router <адрес> <keccak кода прокси> <адрес реализации> <keccak кода реализации>». Адрес из ответа API (Swaap —
//! поле router, Renegade — settlement_tx.to) принимается, только если он есть в списке и код на блоке совпал.
//! Кто вызывает: rfq_api/firm.rs, rfq_api/trade.rs, rfq_api/proof.rs, rfq_api/check.rs.
//! От чего зависит: pools/solidly_classic_factory.rs (bind — сверка кода), exec/carbon_binding.rs (код прокси на
//! позиции сделки).
//! Настройки: swaap.roles, renegade.roles.
use super::{Kind, fail};
use crate::{
    gateway::errors::GatewayResult,
    venues::bsc_dex::{
        ctx::Ctx, exec::carbon_binding::Code, pools::solidly_classic_factory,
        send::receipt::Receipt,
    },
};
use alloy_primitives::{Address, B256, keccak256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::venues::bsc_dex) struct Role {
    pub addr: Address,
    pub hash: B256,
    pub proxy: Option<(Address, B256)>,
}

/// Что делает: разбор одной строки. Принимает: строку настройки. Возвращает: роль или None (формат неверен).
fn parse(row: &str) -> Option<Role> {
    let xs: Vec<&str> = row.split_whitespace().collect();
    let pair = |a: &str, h: &str| {
        let addr: Address = a.parse().ok()?;
        let hash: B256 = h.parse().ok()?;
        (!addr.is_zero() && !hash.is_zero() && hash != keccak256([])).then_some((addr, hash))
    };
    match xs.as_slice() {
        ["router", a, h] => pair(*a, *h).map(|(addr, hash)| Role { addr, hash, proxy: None }),
        ["router", a, h, i, c] => {
            let (addr, hash) = pair(*a, *h)?;
            Some(Role { addr, hash, proxy: Some(pair(*i, *c)?) })
        }
        _ => None,
    }
}

/// Что делает: все роли источника. Принимает: контекст, источник. Возвращает: непустой список без повторов.
/// Ошибки: настройка не задана или строка неверна — BadResponse с именем настройки.
pub(super) fn read(ctx: &Ctx, k: Kind) -> GatewayResult<Vec<Role>> {
    let name = k.key("roles");
    let rows = ctx.settings.list(&name, ctx.at())?;
    let mut out: Vec<Role> = Vec::new();
    for r in &rows {
        let role = parse(r).ok_or_else(|| fail(ctx, format!("{name}: строка «{r}» не по формату")))?;
        if out.iter().any(|x| x.addr == role.addr) {
            return Err(fail(ctx, format!("{name}: адрес {} повторяется", role.addr)));
        }
        out.push(role);
    }
    if out.is_empty() {
        return Err(fail(ctx, format!("{name}: нет ни одной роли router")));
    }
    Ok(out)
}

/// Что делает: роль с этим адресом. Ошибки: адреса нет в *.roles — отказ (чужой контракт в ответе API).
pub(super) fn find(ctx: &Ctx, k: Kind, to: Address) -> GatewayResult<Role> {
    read(ctx, k)?
        .into_iter()
        .find(|r| r.addr == to)
        .ok_or_else(|| fail(ctx, format!("{}: контракт {to} из ответа API нет в {}", k.label(), k.key("roles"))))
}

impl Role {
    /// Что делает: код контракта на блоке совпадает с закреплённым. Принимает: селектор блока.
    pub(super) async fn check(self, ctx: &Ctx, at: &Value) -> GatewayResult<()> {
        solidly_classic_factory::bind(ctx, self.addr, self.hash, self.proxy, at).await
    }
    /// Что делает: тот же код в каноническом блоке квитанции (у прокси — реализация на позиции сделки).
    pub(super) async fn included(self, ctx: &Ctx, tx: B256, r: &Receipt) -> GatewayResult<()> {
        if let Some((implementation, runtime)) = self.proxy {
            Code { shell: self.hash, implementation, runtime }
                .at_transaction(ctx, self.addr, tx, r, None)
                .await
        } else {
            self.check(ctx, &json!({"blockHash":r.block_hash,"requireCanonical":true})).await
        }
    }
}
