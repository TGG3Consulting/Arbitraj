//! Канонический реестр LambdaClass V1. Конкретный рынок и касса подписаны в профиле DEX.
//! https://github.com/lambdaclass/propamm-router-contracts
mod kipseli;
mod stelaxis;
use super::{
    families::{self, Family},
    nami_batch as batch, solidly_classic_factory as code,
    stable_list::Extra,
    verify::{Candidate, Verdict},
};
use crate::{
    core::types::PoolRef,
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{
        ctx::Ctx,
        exec::{
            carbon_binding::Code,
            prop_abi::{IProp, IStrict},
            prop_wallet::Terms,
        },
    },
};
use alloy_primitives::{Address, B256};
use serde_json::Value;
use std::collections::HashMap;
/// Общий отказ без имени проверки (prop_quotes.rs, stelaxis.rs). Ошибок нет — возвращает ошибку NotApplicable.
pub(crate) fn bad(ctx: &Ctx) -> crate::gateway::errors::GatewayError {
    failed(ctx, "сеть, рынок, касса или условия выплаты")
}
/// Отказ с именем непрошедшей проверки и, где есть, «ожидалось / получено». Принимает: окружение, текст проверки.
/// Возвращает: ошибку NotApplicable «LambdaClass: не подтверждено — …».
pub(crate) fn failed(
    ctx: &Ctx,
    why: impl std::fmt::Display,
) -> crate::gateway::errors::GatewayError {
    ctx.err(
        ErrorCode::NotApplicable,
        format!("LambdaClass: не подтверждено — {why}"),
    )
}
#[derive(Clone, Copy)]
struct Role {
    address: Address,
    hash: B256,
    implementation: Option<(Address, B256)>,
}
impl Role {
    async fn check(self, ctx: &Ctx, at: &Value) -> GatewayResult<()> {
        code::bind(ctx, self.address, self.hash, self.implementation, at).await
    }
    fn proof(self) -> Option<Code> {
        let (implementation, runtime) = self.implementation?;
        Some(Code {
            shell: self.hash,
            implementation,
            runtime,
        })
    }
}
pub(crate) struct Roles {
    router: Role,
    venue: Role,
    vault: Role,
    fallback: Role,
    intermediaries: Option<[Role; 3]>,
}
impl Roles {
    pub(crate) fn read(ctx: &Ctx, id: &str) -> GatewayResult<Self> {
        let rows = ctx.dex_list("dex.propamm_roles", id)?;
        let read = |key| -> GatewayResult<Role> {
            let mut found = rows
                .iter()
                .map(|row| row.split_whitespace().collect::<Vec<_>>())
                .filter(|f| f.first() == Some(&key));
            let f = found.next().ok_or_else(|| {
                failed(ctx, format!("dex.propamm_roles: нет строки роли «{key}»"))
            })?;
            if found.next().is_some() {
                return Err(failed(
                    ctx,
                    format!("dex.propamm_roles: роль «{key}» задана дважды"),
                ));
            }
            if !matches!(f.len(), 3 | 5) {
                return Err(failed(
                    ctx,
                    format!(
                        "dex.propamm_roles «{key}»: ожидалось 3 или 5 полей, получено {}",
                        f.len()
                    ),
                ));
            }
            let addr = |s: &str| {
                s.parse::<Address>()
                    .ok()
                    .filter(|a| !a.is_zero())
                    .ok_or_else(|| {
                        failed(
                            ctx,
                            format!("dex.propamm_roles «{key}»: адрес «{s}» неверный или нулевой"),
                        )
                    })
            };
            let hash = |s: &str| {
                s.parse::<B256>()
                    .ok()
                    .filter(|a| !a.is_zero() && *a != alloy_primitives::keccak256([]))
                    .ok_or_else(|| {
                        failed(ctx, format!("dex.propamm_roles «{key}»: хеш кода «{s}» неверный, нулевой или пустого кода"))
                    })
            };
            Ok(Role {
                address: addr(f[1])?,
                hash: hash(f[2])?,
                implementation: if f.len() == 5 {
                    Some((addr(f[3])?, hash(f[4])?))
                } else {
                    None
                },
            })
        };
        if rows.len() == 3 {
            let market = read("market")?;
            let registry = read("registry")?;
            let vault = read("vault")?;
            if market.proof().is_none() {
                return Err(failed(
                    ctx,
                    "роль market без реализации (адрес и хеш реализации)",
                ));
            }
            if market.address == vault.address
                || market.address == registry.address
                || vault.address == registry.address
            {
                return Err(failed(
                    ctx,
                    "роли market, registry, vault — не разные адреса",
                ));
            }
            let quoter = ctx.dex_addr("dex.quoter", id)?;
            if market.address != quoter {
                return Err(failed(
                    ctx,
                    format!(
                        "dex.quoter: ожидалось {} (market), получено {quoter}",
                        market.address
                    ),
                ));
            }
            let factory = ctx.dex_addr("dex.factory", id)?;
            if market.address != factory {
                return Err(failed(
                    ctx,
                    format!(
                        "dex.factory: ожидалось {} (market), получено {factory}",
                        market.address
                    ),
                ));
            }
            return Ok(Self {
                router: market,
                venue: market,
                vault,
                fallback: registry,
                intermediaries: None,
            });
        }
        let s = Self {
            router: read("router")?,
            venue: read("venue")?,
            vault: read("vault")?,
            fallback: read("fallback")?,
            intermediaries: match rows.len() {
                4 => None,
                7 => Some([read("pool")?, read("logic")?, read("singleton")?]),
                n => {
                    return Err(failed(
                        ctx,
                        format!("dex.propamm_roles: ожидалось 3, 4 или 7 строк, получено {n}"),
                    ));
                }
            },
        };
        if s.router.address == s.venue.address {
            return Err(failed(ctx, "роли router и venue — один адрес"));
        }
        if s.router.proof().is_none() {
            return Err(failed(
                ctx,
                "роль router без реализации (адрес и хеш реализации)",
            ));
        }
        let quoter = ctx.dex_addr("dex.quoter", id)?;
        if s.router.address != quoter {
            return Err(failed(
                ctx,
                format!(
                    "dex.quoter: ожидалось {} (router), получено {quoter}",
                    s.router.address
                ),
            ));
        }
        let factory = ctx.dex_addr("dex.factory", id)?;
        if s.venue.address != factory {
            return Err(failed(
                ctx,
                format!(
                    "dex.factory: ожидалось {} (venue), получено {factory}",
                    s.venue.address
                ),
            ));
        }
        if s.venue.address == s.fallback.address {
            return Err(failed(ctx, "роли venue и fallback — один адрес"));
        }
        Ok(s)
    }
    pub(crate) fn direct_pull(&self) -> bool {
        self.router.address == self.venue.address
    }
    pub(crate) fn accepts_frame(&self, address: Address, hash: B256) -> bool {
        !self.direct_pull() || (self.fallback.address, self.fallback.hash) == (address, hash)
    }
    pub(crate) fn quoted_venue(&self) -> Address {
        self.venue.address
    }
    pub(crate) fn fallback(&self) -> Address {
        self.fallback.address
    }
    pub(crate) fn router(&self) -> Address {
        self.router.address
    }
    pub(crate) fn terms(
        &self,
        ctx: &Ctx,
        target: Address,
        fallback_allowed: bool,
    ) -> GatewayResult<Terms> {
        Ok(Terms {
            module_hash: None,
            target,
            fallback_allowed,
            router: self.router.address,
            venue: self.venue.address,
            vault: self.vault.address,
            fallback: self.fallback.address,
            code: self.router.proof().ok_or_else(|| {
                failed(ctx, "роль router без реализации (адрес и хеш реализации)")
            })?,
            venue_code: self.venue.proof(),
            vault_code: self.vault.proof(),
            via: self
                .intermediaries
                .map(|[pool, logic, _]| [pool.address, logic.address]),
        })
    }
}
fn pairs(ctx: &Ctx, id: &str) -> GatewayResult<Vec<(Address, Address)>> {
    ctx.dex_list("dex.propamm_pairs", id)?
        .iter()
        .map(|row| {
            let mut f = row.split_whitespace();
            let (Some(a), Some(b), None) = (f.next(), f.next(), f.next()) else {
                return Err(failed(
                    ctx,
                    format!("dex.propamm_pairs «{row}»: ожидалось 2 адреса"),
                ));
            };
            let parse = |s: &str| {
                s.parse::<Address>().map_err(|_| {
                    failed(
                        ctx,
                        format!("dex.propamm_pairs «{row}»: адрес «{s}» неверный"),
                    )
                })
            };
            let (a, b) = (parse(a)?, parse(b)?);
            if a == b || a.is_zero() || b.is_zero() {
                return Err(failed(
                    ctx,
                    format!("dex.propamm_pairs «{row}»: адреса равны или нулевые"),
                ));
            }
            Ok((a.min(b), a.max(b)))
        })
        .collect()
}
pub(crate) async fn state(
    ctx: &Ctx,
    f: &Family,
    pool: Address,
    (a, b): (Address, Address),
    at: &Value,
) -> GatewayResult<(Roles, bool)> {
    let generation = ctx.settings.generation();
    let r = Roles::read(ctx, f.id)?;
    if r.venue.address != pool {
        return Err(failed(
            ctx,
            format!(
                "пул: ожидалось {} (роль venue), получено {pool}",
                r.venue.address
            ),
        ));
    }
    if !pairs(ctx, f.id)?.contains(&(a.min(b), a.max(b))) {
        return Err(failed(ctx, format!("пары {a}/{b} нет в dex.propamm_pairs")));
    }
    if r.direct_pull() {
        let present = stelaxis::listed(ctx, &r, a, b, at).await?;
        // Сдвиг поколения настроек — повтор, а не «рынка нет» (settings_epoch.rs).
        crate::venues::bsc_dex::settings_epoch::check(ctx, generation)?;
        return Ok((r, present));
    }
    let calls = [
        batch::view(at, r.router.address, IProp::pausedCall {}),
        batch::view(
            at,
            r.router.address,
            IProp::isWhitelistedVenueCall { venue: pool },
        ),
        batch::view(at, r.router.address, IProp::fallbackSwapRouterCall {}),
    ];
    let (v, (), (), (), (), ()) = tokio::try_join!(
        batch::read(ctx, calls),
        r.router.check(ctx, at),
        r.venue.check(ctx, at),
        r.vault.check(ctx, at),
        r.fallback.check(ctx, at),
        kipseli::state(ctx, &r, at)
    )?;
    let fallback = batch::decode(&v[2], IProp::fallbackSwapRouterCall {})?;
    // Сдвиг поколения настроек — повтор (settings_epoch.rs), проверяется после всех чтений и раньше отказа.
    crate::venues::bsc_dex::settings_epoch::check(ctx, generation)?;
    if fallback != r.fallback.address {
        return Err(failed(
            ctx,
            format!(
                "fallbackSwapRouter(): ожидалось {} (роль fallback), получено {fallback}",
                r.fallback.address
            ),
        ));
    }
    let enabled = !batch::decode(&v[0], IProp::pausedCall {})?
        && batch::decode(&v[1], IProp::isWhitelistedVenueCall { venue: pool })?;
    Ok((r, enabled))
}
pub(crate) async fn module(
    ctx: &Ctx,
    f: &Family,
    r: &Roles,
    m: Address,
    at: &Value,
) -> GatewayResult<B256> {
    let router = ctx.dex_addr("dex.router", f.id)?;
    if m != router {
        return Err(failed(
            ctx,
            format!("модуль: ожидалось {router} (dex.router), получено {m}"),
        ));
    }
    if r.direct_pull() {
        return stelaxis::module(ctx, f, r, m, at).await;
    }
    let (row, hash) = tokio::try_join!(
        batch::read(
            ctx,
            [
                batch::view(at, m, IStrict::routerCall {}),
                batch::view(at, m, IStrict::marketCall {}),
                batch::view(at, m, IStrict::vaultCall {}),
                batch::view(at, m, IStrict::routerHashCall {}),
                batch::view(at, m, IStrict::marketHashCall {}),
                batch::view(at, m, IStrict::vaultHashCall {})
            ]
        ),
        super::direct_module::verified_hash(ctx, f.id, m, at)
    )?;
    let got = [
        batch::decode(&row[0], IStrict::routerCall {})?,
        batch::decode(&row[1], IStrict::marketCall {})?,
        batch::decode(&row[2], IStrict::vaultCall {})?,
    ];
    let want = [r.router.address, r.venue.address, r.vault.address];
    if got != want {
        return Err(failed(
            ctx,
            format!("модуль router()/market()/vault(): ожидалось {want:?}, получено {got:?}"),
        ));
    }
    let got = [
        batch::decode(&row[3], IStrict::routerHashCall {})?,
        batch::decode(&row[4], IStrict::marketHashCall {})?,
        batch::decode(&row[5], IStrict::vaultHashCall {})?,
    ];
    let want = [r.router.hash, r.venue.hash, r.vault.hash];
    if got != want {
        return Err(failed(
            ctx,
            format!(
                "модуль routerHash()/marketHash()/vaultHash(): ожидалось {want:?}, получено {got:?}"
            ),
        ));
    }
    Ok(hash)
}
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    let check = async {
        let p = c
            .pool
            .parse::<Address>()
            .map_err(|_| failed(ctx, format!("адрес пула «{}» неверный", c.pool)))?;
        let (token0, token1) = super::discover::sorted(c.coin, c.quote);
        let at = super::nami::block(ctx, "latest").await?;
        state(ctx, c.family, p, (token0, token1), &at).await?;
        Ok::<_, crate::gateway::errors::GatewayError>(PoolRef::Multi {
            contract: p,
            token0,
            token1,
        })
    }
    .await;
    match check {
        Ok(p) => Verdict::Taken(Box::new(super::verify_woo::found(c, p))),
        Err(e) if e.code == ErrorCode::NotApplicable => Verdict::Rejected(e.message),
        Err(e) => Verdict::Failed(e.message),
    }
}
pub(super) fn directory(ctx: &Ctx, coins: &HashMap<Address, String>, quotes: &[Address]) -> Extra {
    let mut out = Extra::default();
    for f in families::all(ctx)
        .into_iter()
        .filter(|f| f.variant.prop_venue() && families::classify(ctx, f.id).is_ok())
    {
        let read = Roles::read(ctx, f.id).and_then(|r| Ok((r, pairs(ctx, f.id)?)));
        let (r, accepted) = match read {
            Ok(x) => x,
            Err(e) => {
                out.no_answer += 1;
                out.notes.push(format!("{}: {}", f.id, e.message));
                continue;
            }
        };
        if !r.direct_pull() {
            for (a, b) in accepted {
                for row in
                    super::stable_list::candidates(f.id, r.venue.address, &[a, b], coins, quotes)
                {
                    out.found.entry(row.base).or_default().push(row)
                }
            }
        }
    }
    out
}
