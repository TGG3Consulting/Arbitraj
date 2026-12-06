//! Select both legs of a wallet probe on the same canonical market and its measured post-buy state.
use super::super::{
    ctx::Ctx,
    exec::{
        antfarm_wallet, carbon_direct, mint_club_binding, mint_club_direct,
        mint_club_wire::Protection, plan::Order,
    },
    pools::{antfarm_probe, antfarm_probe_wallet, registry::Entry, temple},
    quote::{
        ekubo_v2_pricing, vista_pricing,
        white_state::{self, Head},
    },
    wallet::approve::Approval,
};
use super::{
    carbon_probe, probe, probe_calls as pc,
    simulate::{Call, CallResult},
    vista_probe,
};
use crate::{
    core::types::PoolState,
    gateway::errors::{ErrorCode, GatewayError, GatewayResult},
};
use alloy_primitives::{Address, B256, Bytes, U256};

enum Venue {
    Regular,
    FollowingBlock(Head),
    Aqua(Address),
    WalletRouter(Address),
    FundedExecutor,
    AmbientWallet,
    FluidLiteWallet,
    LlammaWallet,
    BaseStonkWallet,
    Ammalgam,
    Mooniswap,
    Motoswap,
    DefiPlaza,
    SafeSwap,
    Integral,
    Prop,
    Pendle,
    Brokerbot,
    Dagrow,
    Bundles,
    Temple,
    Antfarm(Option<Address>),
    Carbon,
    MintClub(Option<Protection>),
}
pub(super) struct Market {
    venue: Venue,
    anchor: Option<(Head, Box<Entry>)>,
    pub(super) vista: Option<Box<vista_probe::Probe>>,
}
pub(super) struct Leg {
    pub entry: Option<Box<Entry>>,
    pub call: (Vec<Approval>, Address, Bytes),
}
impl Market {
    pub fn wallet_funded(ctx: &Ctx, e: &Entry) -> bool {
        e.family.variant.fluid_lite()
            || e.family.variant.aqua()
            || e.family.variant.ambient()
            || e.family.variant.llamma()
            || matches!(
                e.pool.state,
                PoolState::Motoswap(_)
                    | PoolState::Ammalgam(_)
                    | PoolState::Mooniswap(_)
                    | PoolState::DefiPlaza(_)
            )
            || e.family.variant.issuer_shares()
            || e.family.variant.prop_venue()
            || e.family.variant.protected_router_wallet()
            || matches!(
                &e.pool.state,
                PoolState::Surge(_) | PoolState::Bundles(_) | PoolState::Dagrow(_)
            )
            || mint_club_direct::enabled(e)
            || carbon_direct::enabled(e)
            || (super::registered_v3::configured(ctx, e)
                && super::super::exec::executor::address(ctx)
                    .ok()
                    .flatten()
                    .is_none())
    }
    pub async fn following_block(
        &self,
        ctx: &Ctx,
        e: &Entry,
        wallet: Address,
        amount: U256,
        min: Option<U256>,
    ) -> Option<GatewayResult<Result<probe::Measured, String>>> {
        let Venue::FollowingBlock(h) = self.venue else {
            return None;
        };
        Some(Box::pin(super::surge_probe::run(ctx, e, h, wallet, amount, min)).await)
    }
    pub async fn load(
        ctx: &Ctx,
        e: &Entry,
        number: u64,
        wallet: Address,
        amount: U256,
        source: Address,
    ) -> GatewayResult<Self> {
        let mut anchor = None;
        let mut vista = None;
        let venue = if e.family.variant == super::super::pools::family_variant::Variant::Surge {
            Venue::FollowingBlock(white_state::head(ctx, &format!("{number:#x}")).await?)
        } else if e.family.variant.aqua() {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let at = head.selector();
            let module = ctx.dex_addr("dex.router", e.family.id).ok();
            let valid = if let Some(target) = module {
                super::super::exec::aqua_plan::checked(ctx, e, target, &at)
                    .await
                    .is_ok()
            } else {
                false
            };
            let target = if let Some(target) = module.filter(|_| valid) {
                target
            } else {
                let original = ctx.dex_addr("dex.quoter", e.family.id)?;
                super::super::exec::aqua_plan::checked(ctx, e, original, &at).await?;
                original
            };
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, head)).await?;
            anchor = Some((head, Box::new(e.clone())));
            Venue::Aqua(target)
        } else if e.family.variant.fluid_lite() {
            let h = white_state::head(ctx, &format!("{number:#x}")).await?;
            let t = super::super::exec::fluid_lite_plan::terms(
                ctx,
                e,
                ctx.dex_addr("dex.router", e.family.id)?,
                None,
            )?;
            Box::pin(super::super::exec::fluid_lite_plan::check_module(
                ctx,
                e,
                t,
                &h.selector(),
            ))
            .await?;
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, h)).await?;
            anchor = Some((h, Box::new(e.clone())));
            Venue::FluidLiteWallet
        } else if e.family.variant.ambient() {
            let h = white_state::head(ctx, &format!("{number:#x}")).await?;
            let t = super::super::exec::ambient_plan::terms(
                ctx,
                e,
                ctx.dex_addr("dex.router", e.family.id)?,
                None,
            )?;
            Box::pin(super::super::exec::ambient_plan::check_module(
                ctx,
                e,
                t,
                &h.selector(),
            ))
            .await?;
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, h)).await?;
            anchor = Some((h, Box::new(e.clone())));
            Venue::AmbientWallet
        } else if e.family.variant.basestonk() {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, head)).await?;
            anchor = Some((head, Box::new(e.clone())));
            if let Ok(target) = ctx.dex_addr("dex.router", e.family.id)
                && Box::pin(super::super::exec::basestonk_plan::checked(
                    ctx, e, head, target,
                ))
                .await
                .is_ok()
            {
                Venue::BaseStonkWallet
            } else {
                Venue::FundedExecutor
            }
        } else if e.family.variant.llamma() {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let at = head.selector();
            Box::pin(super::super::pools::llamma::check(ctx, e, &at)).await?;
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, head)).await?;
            anchor = Some((head, Box::new(e.clone())));
            let standalone = ctx
                .dex_addr("dex.router", e.family.id)
                .ok()
                .and_then(|target| {
                    super::super::exec::llamma_plan::terms(ctx, e, target, None).ok()
                });
            if let Some(t) = standalone
                && Box::pin(super::super::exec::llamma_plan::check_module(
                    ctx, e, t, &at,
                ))
                .await
                .is_ok()
            {
                Venue::LlammaWallet
            } else if super::super::exec::executor::address(ctx)?.is_some() {
                Venue::FundedExecutor
            } else {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    "LLAMMA: не настроен исполнитель или модуль кошелька",
                ));
            }
        } else if e.family.variant.ammalgam() {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            Box::pin(super::super::pools::ammalgam::check_step(
                ctx,
                e,
                e.usdt,
                &head.selector(),
            ))
            .await?;
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, head)).await?;
            let mut market = Box::new(e.clone());
            let state = Box::pin(super::super::pools::ammalgam::state_at(
                ctx,
                e.family,
                e.pool.reference.address(),
                (e.pool.token0, e.pool.token1),
                head,
            ))
            .await?;
            market.pool.state = PoolState::Ammalgam(Box::new(state));
            market.pool.block = number;
            anchor = Some((head, market));
            Venue::Ammalgam
        } else if let PoolState::DefiPlaza(s) = &e.pool.state {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let fresh = Box::pin(super::super::pools::defiplaza::state(
                ctx,
                e.family,
                s.pool,
                (e.pool.token0, e.pool.token1),
                &head.selector(),
            ))
            .await?;
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, head)).await?;
            let mut market = Box::new(e.clone());
            market.pool.state = PoolState::DefiPlaza(Box::new(fresh));
            market.pool.block = number;
            anchor = Some((head, market));
            Venue::DefiPlaza
        } else if let PoolState::Motoswap(_) = &e.pool.state {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let at = head.selector();
            let plan = super::super::exec::motoswap_plan::graph_target(ctx, e)
                .map(|(_, a)| a)
                .or_else(|| ctx.dex_addr("dex.quoter", e.family.id).ok())
                .ok_or_else(|| super::super::exec::motoswap_plan::bad(ctx))?;
            Box::pin(super::super::exec::motoswap_plan::terms(
                ctx,
                e,
                e.usdt,
                plan,
                Some(&at),
            ))
            .await?;
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, head)).await?;
            anchor = Some((head, Box::new(e.clone())));
            Venue::Motoswap
        } else if let PoolState::Mooniswap(_) = &e.pool.state {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            Box::pin(super::super::exec::mooniswap_plan::check_step(
                ctx,
                e,
                e.usdt,
                &head.selector(),
            ))
            .await?;
            Box::pin(mint_club_direct::funded(ctx, wallet, e.usdt, amount, head)).await?;
            anchor = Some((head, Box::new(e.clone())));
            Venue::Mooniswap
        } else if mint_club_direct::enabled(e) {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let state = mint_club_direct::state(ctx, e, head).await?;
            mint_club_direct::funded(ctx, wallet, e.usdt, amount, head).await?;
            let protection = if mint_club_binding::nominal(ctx, e, state.reserve, head)
                .await
                .is_ok()
            {
                None
            } else {
                Some(
                    mint_club_binding::module(
                        ctx,
                        e,
                        ctx.dex_addr("dex.router", e.family.id)?,
                        head,
                    )
                    .await?,
                )
            };
            let mut market = Box::new(e.clone());
            market.pool.state = PoolState::MintClub(Box::new(state));
            anchor = Some((head, market));
            Venue::MintClub(protection)
        } else if super::registered_v3::configured(ctx, e) {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let executor = super::super::exec::executor::address(ctx).ok().flatten();
            match super::registered_v3::funded(ctx, e, wallet, amount, head).await {
                Err(_) if source != wallet && executor.is_some() => Venue::Regular,
                Err(err) => return Err(err),
                Ok(()) => {
                    anchor = Some((head, Box::new(e.clone())));
                    match super::registered_v3::router(ctx, e, head).await {
                        Ok(router) => Venue::WalletRouter(router),
                        Err(_) if executor.is_some() => Venue::FundedExecutor,
                        Err(err) => return Err(err),
                    }
                }
            }
        } else if e.family.variant.protected_router_wallet() {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let at = head.selector();
            if e.family.variant == super::super::pools::family_variant::Variant::DegenSwap {
                let mut need_module = false;
                for input in [e.usdt, e.coin] {
                    if super::super::pools::exact_wallet_tokens::eligible_input(
                        ctx,
                        e.family.id,
                        input,
                    ) {
                        Box::pin(super::super::exec::degen_router::checked(
                            ctx, e, input, &at,
                        ))
                        .await?;
                    } else {
                        need_module = true
                    }
                }
                if need_module {
                    Box::pin(super::super::pools::degenswap::market(
                        ctx,
                        e.family,
                        e.pool.reference.address(),
                        (e.pool.token0, e.pool.token1),
                        &at,
                    ))
                    .await?;
                }
            } else {
                Box::pin(super::super::pools::safeswap_trade::market(
                    ctx,
                    e.family,
                    e.pool.reference.address(),
                    (e.pool.token0, e.pool.token1),
                    &at,
                ))
                .await?;
            }
            super::registered_v3::funded(ctx, e, wallet, amount, head).await?;
            anchor = Some((head, Box::new(e.clone())));
            Venue::SafeSwap
        } else if e.family.variant.issuer_shares() {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let m = super::super::exec::aktionariat_plan::terms(ctx, e)?;
            let state = Box::pin(super::super::exec::aktionariat_plan::verify(
                ctx,
                e,
                m,
                &head.selector(),
            ))
            .await?;
            let mut entry = Box::new(e.clone());
            entry.pool.state = PoolState::Brokerbot(Box::new(state));
            entry.pool.block = number;
            anchor = Some((head, entry));
            Venue::Brokerbot
        } else if e.family.variant.prop_venue() {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            for (i, o) in [(e.usdt, e.coin), (e.coin, e.usdt)] {
                let target = super::super::exec::prop_plan::probe_target(ctx, e, i)?;
                Box::pin(super::super::exec::prop_plan::checked(
                    ctx,
                    e,
                    i,
                    o,
                    target,
                    true,
                    &head.selector(),
                ))
                .await?;
            }
            if super::super::pools::dagrow::balance(ctx, e.usdt, wallet, &head.selector()).await?
                < amount
            {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    "LambdaClass: для проверки нужен собственный исходный остаток",
                ));
            }
            anchor = Some((head, Box::new(e.clone())));
            Venue::Prop
        } else if e.family.variant == super::super::pools::family_variant::Variant::IntegralSize {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let target = super::super::exec::integral_plan::probe_target(ctx, e, e.usdt, e.coin)?;
            super::super::exec::integral_plan::checked(
                ctx,
                e,
                e.usdt,
                e.coin,
                target,
                &head.selector(),
            )
            .await?;
            if super::super::pools::dagrow::balance(ctx, e.usdt, wallet, &head.selector()).await?
                < amount
            {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    "Integral SIZE: для пробы нужен собственный входной актив",
                ));
            }
            anchor = Some((head, Box::new(e.clone())));
            Venue::Integral
        } else if e.family.variant == super::super::pools::family_variant::Variant::Pendle {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            if e.family.executor_kind.is_none() {
                return Err(super::super::pools::pendle::bad(ctx));
            }
            Box::pin(super::super::pools::pendle_module::checked(
                ctx, e, e.usdt, head,
            ))
            .await?;
            if super::super::pools::dagrow::balance(ctx, e.usdt, wallet, &head.selector()).await?
                < amount
            {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    "Pendle: для пробы нужны собственные средства в исходной валюте",
                ));
            }
            anchor = Some((head, Box::new(e.clone())));
            Venue::Pendle
        } else if antfarm_wallet::enabled(e) {
            anchor = Some(Box::pin(antfarm_probe::anchor(ctx, e, number)).await?);
            Venue::Antfarm(
                ctx.dex_addr("dex.vault", e.family.id)
                    .ok()
                    .filter(|v| !v.is_zero()),
            )
        } else if let PoolState::Bundles(s) = &e.pool.state {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let at = head.selector();
            let book = super::super::pools::bundles::book(
                ctx,
                e.family,
                s.market.pool,
                (e.coin, e.usdt),
                &at,
            )
            .await?;
            if super::super::pools::dagrow::balance(ctx, e.usdt, wallet, &at).await? < amount {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    "Bundles Swap: недостаточно средств кошелька для пробы",
                ));
            }
            if super::super::pools::exact_wallet_tokens::eligible(ctx, e.family.id, e.usdt, e.coin)
            {
                super::super::pools::exact_wallet_tokens::check(
                    ctx,
                    e.family.id,
                    e.usdt,
                    e.coin,
                    &at,
                )
                .await?;
            } else {
                super::super::pools::bundles::module(
                    ctx,
                    e,
                    ctx.dex_addr("dex.router", e.family.id)?,
                    &at,
                )
                .await?;
            }
            let mut market = Box::new(e.clone());
            market.pool.state = PoolState::Bundles(Box::new(book));
            market.pool.block = number;
            anchor = Some((head, market));
            Venue::Bundles
        } else if let PoolState::Dagrow(s) = &e.pool.state {
            let head = white_state::head(ctx, &format!("{number:#x}")).await?;
            let at = head.selector();
            let fresh = super::super::pools::dagrow::state(
                ctx,
                e.family,
                s.pool,
                Some((e.coin, e.usdt)),
                &at,
            )
            .await?;
            if e.family.executor_kind.is_none() && fresh.payer != wallet {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    "DAGrow: пробе требуется кошелёк выбранного тарифа",
                ));
            }
            if super::super::pools::dagrow::balance(ctx, e.usdt, wallet, &at).await? < amount {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    "DAGrow: не хватает собственных средств для пробы",
                ));
            }
            let mut market = Box::new(e.clone());
            market.pool.state = PoolState::Dagrow(Box::new(fresh));
            market.pool.block = number;
            anchor = Some((head, market));
            Venue::Dagrow
        } else if matches!(&e.pool.state, PoolState::Temple(_)) {
            anchor = Some(Box::pin(temple::probe_state(ctx, e, number)).await?);
            Venue::Temple
        } else {
            let carbon = carbon_direct::enabled(e);
            if carbon
                || vista_pricing::native_router(e)
                || (ekubo_v2_pricing::enabled(e)
                    && matches!(&e.pool.state,PoolState::Ekubo(d) if d.native.is_some()))
            {
                vista = Box::pin(vista_probe::Probe::of(ctx, e, number, wallet))
                    .await?
                    .map(Box::new);
                if let Some(p) = &vista {
                    if carbon && let PoolState::Carbon(s) = p.market_state() {
                        Box::pin(carbon_probe::funded(ctx, s, e.usdt, amount, wallet, p.head))
                            .await?;
                    }
                    let mut market = Box::new(e.clone());
                    market.pool.state = p.state();
                    market.pool.block = number;
                    anchor = Some((p.head, market));
                }
            }
            if carbon {
                Venue::Carbon
            } else {
                Venue::Regular
            }
        };
        Ok(Self {
            venue,
            anchor,
            vista,
        })
    }
    pub fn entry<'a>(&'a self, original: &'a Entry) -> &'a Entry {
        self.anchor
            .as_ref()
            .map(|(_, e)| e.as_ref())
            .unwrap_or(original)
    }
    pub fn hash(&self) -> Option<B256> {
        self.anchor.as_ref().map(|(h, _)| h.hash)
    }
    fn self_funded(&self, e: &Entry, source: Address) -> bool {
        matches!(self.venue, Venue::Antfarm(vault) if antfarm_probe::uses_funding_pair(self.entry(e), source) || vault == Some(source))
    }
    pub fn funding(&self, e: &Entry, source: Address, wallet: Address, amount: U256) -> Vec<Call> {
        if matches!(
            self.venue,
            Venue::Brokerbot
                | Venue::FollowingBlock(_)
                | Venue::Bundles
                | Venue::SafeSwap
                | Venue::Prop
                | Venue::Integral
                | Venue::Pendle
                | Venue::Dagrow
                | Venue::Carbon
                | Venue::MintClub(_)
                | Venue::Aqua(_)
                | Venue::WalletRouter(_)
                | Venue::Motoswap
                | Venue::Mooniswap
                | Venue::DefiPlaza
                | Venue::Ammalgam
                | Venue::FluidLiteWallet
                | Venue::AmbientWallet
                | Venue::LlammaWallet
                | Venue::BaseStonkWallet
                | Venue::FundedExecutor
        ) || self.self_funded(e, source)
        {
            Vec::new()
        } else {
            vec![pc::transfer(source, e.usdt, wallet, amount)]
        }
    }
    pub async fn leg(
        &self,
        ctx: &Ctx,
        e: &Entry,
        order: Order,
        wallet: Address,
        now: u64,
        prefix: &[Call],
    ) -> GatewayResult<Leg> {
        if matches!(self.venue, Venue::Ammalgam) {
            let pool = e.pool.reference.address();
            let module = super::super::pools::ammalgam::graph_target(ctx, e).ok_or_else(|| {
                ctx.err(ErrorCode::NoRoute, "Ammalgam: отсутствует модуль кошелька")
            })?;
            let approvals = super::super::wallet::approve::fork_all(
                ctx,
                order.token_in,
                module,
                order.amount_in,
            )?;
            let end = U256::from(now + ctx.int("dex.deadline_s")?);
            let data = super::super::pools::solidly_v3::execution_data(
                pool,
                order.token_in,
                order.token_out,
                order.amount_in,
                order.min_out,
                end,
            );
            return Ok(Leg {
                entry: None,
                call: (approvals, module, data),
            });
        }
        if matches!(self.venue, Venue::FluidLiteWallet) {
            return Ok(Leg {
                entry: None,
                call: super::super::exec::fluid_lite_plan::probe(ctx, e, &order, wallet, now)?,
            });
        }
        if matches!(self.venue, Venue::AmbientWallet) {
            return Ok(Leg {
                entry: None,
                call: super::super::exec::ambient_plan::probe(ctx, e, &order, wallet, now)?,
            });
        }
        if matches!(self.venue, Venue::BaseStonkWallet) {
            return Ok(Leg {
                entry: None,
                call: super::super::exec::basestonk_plan::probe(ctx, e, &order, wallet, now)?,
            });
        }
        if matches!(self.venue, Venue::LlammaWallet) {
            return Ok(Leg {
                entry: None,
                call: super::super::exec::llamma_plan::probe(ctx, e, &order, wallet, now)?,
            });
        }
        if matches!(self.venue, Venue::FundedExecutor) {
            let call = Box::pin(super::probe_exec::part(ctx, e, order, wallet, now)).await?;
            return Ok(Leg { entry: None, call });
        }
        if let Venue::Aqua(target) = self.venue {
            let call =
                super::super::exec::aqua_plan::probe_at(ctx, e, &order, wallet, now, target)?;
            return Ok(Leg { entry: None, call });
        }
        if let Venue::WalletRouter(router) = self.venue {
            let call = super::registered_v3::leg(ctx, e, router, wallet, order, now)?;
            return Ok(Leg { entry: None, call });
        }
        if matches!(self.venue, Venue::Antfarm(_))
            && let Some((head, _)) = &self.anchor
        {
            let v = Box::pin(antfarm_probe_wallet::select(
                ctx, e, *head, wallet, &order, prefix,
            ))
            .await?;
            return Ok(Leg {
                entry: Some(v.entry),
                call: v.call,
            });
        }
        let protection = match self.venue {
            Venue::MintClub(p) => p,
            _ => None,
        };
        let call = Box::pin(probe::part(
            ctx,
            e,
            order,
            wallet,
            now,
            (self.vista.as_deref(), protection),
        ))
        .await?;
        Ok(Leg { entry: None, call })
    }
    pub fn observe(
        &self,
        ctx: &Ctx,
        e: &Entry,
        wallet: Address,
        list: &mut Vec<Call>,
    ) -> GatewayResult<Option<usize>> {
        if let Venue::Brokerbot = self.venue
            && let PoolState::Brokerbot(s) = &e.pool.state
        {
            let index = list.len();
            list.push(pc::balance(wallet, s.cash, s.broker));
            return Ok(Some(index));
        }
        if !matches!(self.venue, Venue::Antfarm(_)) {
            return Ok(None);
        }
        let (to, input) = antfarm_probe::request(ctx, e)?;
        let at = list.len();
        list.push(Call {
            from: wallet,
            to,
            input,
        });
        Ok(Some(at))
    }
    pub fn funding_error(
        &self,
        ctx: &Ctx,
        e: &Entry,
        source: Address,
        failure: (usize, &CallResult),
        observation: Option<usize>,
        quote: usize,
    ) -> Option<GatewayError> {
        let (i, r) = failure;
        if matches!(self.venue, Venue::Brokerbot) {
            return (observation == Some(i) || i < quote).then(|| {
                ctx.err(
                    ErrorCode::NoRoute,
                    format!(
                        "Aktionariat: проба не подтвердила финансирование или кассу брокера: {}",
                        r.why()
                    ),
                )
            });
        }
        (observation == Some(i) || (self.self_funded(e, source) && i < quote)).then(|| {
            ctx.err(
                ErrorCode::NoRoute,
                format!(
                    "Antfarm: проба не получила финансирование или состояние рынков: {}",
                    r.why()
                ),
            )
        })
    }
    pub fn after(
        &self,
        ctx: &Ctx,
        e: &Entry,
        wallet: Address,
        amounts: (U256, U256),
        buy: &CallResult,
        observed: Option<&CallResult>,
    ) -> GatewayResult<Option<Box<Entry>>> {
        let (amount, bought) = amounts;
        match self.venue {
            Venue::Antfarm(_) => {
                let r = observed.ok_or_else(|| {
                    ctx.err(
                        ErrorCode::BadResponse,
                        "Antfarm: отсутствует результат чтения после покупки",
                    )
                })?;
                antfarm_probe::after(ctx, e, &r.return_data).map(Some)
            }
            Venue::Brokerbot => {
                let state = super::brokerbot_probe::after(e, e.usdt, amount, bought, observed)
                    .ok_or_else(|| {
                        ctx.err(
                            ErrorCode::NoRoute,
                            "Aktionariat: расход или остаток брокера после пробы не подтверждён",
                        )
                    })?;
                let mut entry = Box::new(e.clone());
                entry.pool.state = PoolState::Brokerbot(Box::new(state));
                Ok(Some(entry))
            }
            Venue::Carbon => carbon_probe::after(ctx, e, e.usdt, amount, &buy.logs),
            Venue::Temple => temple::after_probe(ctx, e, e.usdt, amount, &buy.logs),
            Venue::MintClub(p) => mint_club_direct::after_probe(
                ctx,
                e,
                e.usdt,
                amount,
                bought,
                (wallet, p, &buy.logs),
            ),
            Venue::FollowingBlock(_)
            | Venue::Bundles
            | Venue::SafeSwap
            | Venue::Prop
            | Venue::Integral
            | Venue::Pendle
            | Venue::Dagrow
            | Venue::Regular
            | Venue::Aqua(_)
            | Venue::WalletRouter(_)
            | Venue::Motoswap
            | Venue::Mooniswap
            | Venue::DefiPlaza
            | Venue::Ammalgam
            | Venue::FluidLiteWallet
            | Venue::AmbientWallet
            | Venue::LlammaWallet
            | Venue::BaseStonkWallet
            | Venue::FundedExecutor => Ok(None),
        }
    }
}
