//! Роли опубликованного Reactor, его EIP-1967 реализации, Quoter и собственного модуля.
use super::*;
use crate::{settings::scope::Scope, venues::bsc_dex::pools::solidly_classic_factory as binding};
use alloy_primitives::keccak256;
use serde::{Deserialize, Serialize};
use serde_json::json;
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct Role {
    pub address: Address,
    pub hash: B256,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct Profile {
    pub chain: u64,
    pub reactor: Role,
    pub implementation: Role,
    pub quoter: Role,
    pub module: Role,
}
impl Profile {
    pub(super) fn read(ctx: &Ctx) -> Option<Self> {
        Self::why(ctx).ok()
    }
    /// Что делает: читает gladius.roles площадки: строка network и ровно четыре роли reactor, implementation,
    /// quoter, module (адрес и keccak256 runtime). Возвращает: профиль; Err — первая невыполненная причина
    /// (для события rfq_skip). Ошибок кроме Err нет.
    pub(super) fn why(ctx: &Ctx) -> Result<Self, String> {
        let chain = ctx.chain_id().ok_or("у площадки не задана сеть")?;
        let rows = ctx
            .settings
            .get_exact("gladius.roles", &Scope::Venue(ctx.place.id.to_string()))
            .ok_or("не задана gladius.roles")?;
        let mut entries = std::collections::BTreeMap::new();
        let mut accepted = None;
        for row in rows.as_array().ok_or("gladius.roles — не список строк")? {
            let line = row.as_str().ok_or("gladius.roles: строка не текст")?;
            let mut words = line.split_whitespace();
            let (Some(key), Some(val)) = (words.next(), words.next()) else {
                return Err(format!("gladius.roles: неполная строка «{line}»"));
            };
            if key == "network" {
                let n = val
                    .parse::<u64>()
                    .map_err(|_| format!("gladius.roles: сеть «{val}» не число"))?;
                if accepted.replace(n).is_some() {
                    return Err("gladius.roles: строка network повторяется".into());
                }
            } else {
                let role = (|| {
                    Some(Role {
                        address: val.parse().ok()?,
                        hash: words.next()?.parse().ok()?,
                    })
                })()
                .filter(|r| !r.address.is_zero() && !r.hash.is_zero())
                .ok_or_else(|| format!("gladius.roles: у роли {key} нет адреса и хеша кода"))?;
                if entries.insert(key, role).is_some() {
                    return Err(format!("gladius.roles: роль {key} повторяется"));
                }
            }
            if words.next().is_some() {
                return Err(format!("gladius.roles: лишние слова в строке «{line}»"));
            }
        }
        if accepted != Some(chain) {
            return Err(format!(
                "gladius.roles: network не равна сети площадки {chain}"
            ));
        }
        let mut take = |k: &str| {
            entries.remove(k).ok_or_else(|| {
                format!("gladius.roles: нет роли {k} (нужны reactor, implementation, quoter, module — module это свой размещённый GladiusInventory)")
            })
        };
        let profile = Self {
            chain,
            reactor: take("reactor")?,
            implementation: take("implementation")?,
            quoter: take("quoter")?,
            module: take("module")?,
        };
        if let Some(extra) = entries.keys().next() {
            return Err(format!("gladius.roles: неизвестная роль {extra}"));
        }
        Ok(profile)
    }
    pub(super) async fn verify(&self, ctx: &Ctx, h: white_state::Head) -> GatewayResult<()> {
        let tag = h.selector();
        let get = async |method: &str| -> GatewayResult<B256> {
            let bytes:Bytes=rpc::call(ctx,"eth_call",json!([{"to":self.module.address,"input":Bytes::copy_from_slice(&keccak256(method.as_bytes())[..4])},tag])).await?;
            (bytes.len() == 32)
                .then(|| B256::from_slice(&bytes))
                .ok_or_else(|| no(ctx, "Gladius: модуль не подтвердил роли"))
        };
        let (_, _, _, target, hash) = tokio::try_join!(
            binding::bind(
                ctx,
                self.reactor.address,
                self.reactor.hash,
                Some((self.implementation.address, self.implementation.hash)),
                &tag
            ),
            binding::plain(ctx, self.quoter.address, self.quoter.hash, &tag),
            binding::plain(ctx, self.module.address, self.module.hash, &tag),
            get("reactor()"),
            get("reactorHash()")
        )?;
        if target != self.reactor.address.into_word() || hash != self.reactor.hash {
            return Err(no(ctx, "Gladius: у модуля другой Reactor"));
        }
        Ok(())
    }
}
