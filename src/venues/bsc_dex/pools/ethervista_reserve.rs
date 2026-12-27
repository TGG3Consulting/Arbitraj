//! Резерв ETH адаптера EtherVista. Кнопка проверки и подготовка сделки читают одинаковые роли на одном блоке.
use super::{
    direct_module,
    ethervista_registry::{self, Deployment, IVista},
    families::{self, Family},
    family_variant::Variant,
    nami_batch as batch,
};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{ctx::Ctx, num},
};
use alloy_primitives::{Address, U256};
use serde_json::{Value, json};

pub(super) async fn read(
    ctx: &Ctx,
    f: &Family,
    market: Deployment,
    tag: &Value,
) -> GatewayResult<(Address, Address, U256)> {
    let module = ctx.dex_addr("dex.router", f.id)?;
    let ([factory, router, wrapped, owner, accounted], balance) = tokio::try_join!(
        batch::read(
            ctx,
            [
                batch::view(tag, module, IVista::factoryCall {}),
                batch::view(tag, module, IVista::routerCall {}),
                batch::view(tag, module, IVista::wethCall {}),
                batch::view(tag, module, IVista::ownerCall {}),
                batch::view(tag, module, IVista::feeReserveCall {}),
            ]
        ),
        crate::venues::bsc_dex::node::rpc::call::<U256>(
            ctx,
            "eth_getBalance",
            json!([module, tag])
        )
    )?;
    let available = batch::decode(&accounted, IVista::feeReserveCall {})?;
    let reserve_owner = batch::decode(&owner, IVista::ownerCall {})?;
    if batch::decode(&factory, IVista::factoryCall {})? != market.factory
        || batch::decode(&router, IVista::routerCall {})? != market.router
        || batch::decode(&wrapped, IVista::wethCall {})? != market.wrapped
        || reserve_owner.is_zero()
        || balance < available
    {
        return Err(ctx.err(
            ErrorCode::NotApplicable,
            "EtherVista: привязка или ETH-резерв модуля не подтверждены",
        ));
    }
    direct_module::verify_code(ctx, f.id, module, tag).await?;
    Ok((module, reserve_owner, available))
}

/// DEX `id` площадки, если она EtherVista. Ошибки: NotApplicable — нет.
fn vista(ctx: &Ctx, id: &str) -> GatewayResult<&'static Family> {
    let f = families::all(ctx).into_iter().find(|f| f.id == id && f.variant == Variant::EtherVista);
    f.ok_or_else(|| ctx.err(ErrorCode::NotApplicable, format!("DEX {id}: запас ETH есть только у модуля EtherVista")))
}

/// Решение 704: запас модуля DEX `id` перед взносом — (модуль, владелец запаса, wei); код модуля и его привязка к рабочему
/// роутеру сверены на том же блоке. Ошибки: NotApplicable — DEX не EtherVista или привязка не та; NotConfigured — модуль не
/// записан; узел.
pub(in crate::venues::bsc_dex) async fn state(ctx: &Ctx, id: &str) -> GatewayResult<(Address, Address, U256)> {
    let f = vista(ctx, id)?;
    let head = super::super::quote::white_state::head(ctx, "latest").await?;
    let tag = head.selector();
    let market = ethervista_registry::deployed(ctx, f, &tag).await?;
    read(ctx, f, market, &tag).await
}

/// Решение 707 (Н2): то же, чтобы показать и забрать запас: роутер EtherVista мог смениться, а вид DEX — вернуться к прежнему, деньги
/// владельца от этого не зависят. Сверяются код модуля, владелец и остаток. Ошибки: NotApplicable — DEX не EtherVista, остаток
/// меньше учтённого; NotConfigured — модуль или хеши не записаны; InvalidAddress — код не тот; StaleData; узел.
pub(in crate::venues::bsc_dex) async fn own(ctx: &Ctx, id: &str) -> GatewayResult<(Address, Address, U256)> {
    vista(ctx, id)?;
    let generation = ctx.settings.generation();
    let module = ctx.dex_addr("dex.router", id)?;
    let hashes = direct_module::configured(ctx, id)?;
    let tag = super::super::quote::white_state::head(ctx, "latest").await?.selector();
    let ask = [
        ("eth_getCode", json!([module, tag])),
        batch::view(&tag, module, IVista::ownerCall {}),
        batch::view(&tag, module, IVista::feeReserveCall {}),
    ];
    let balance = crate::venues::bsc_dex::node::rpc::call::<U256>(ctx, "eth_getBalance", json!([module, tag]));
    let ([code, owner, accounted], balance) = tokio::try_join!(batch::read(ctx, ask), balance)?;
    let owner = batch::decode(&owner, IVista::ownerCall {})?;
    let available = batch::decode(&accounted, IVista::feeReserveCall {})?;
    crate::venues::bsc_dex::settings_epoch::check(ctx, generation)?;
    if direct_module::matching_hash(&hashes, &code).is_none() {
        return Err(ctx.err(ErrorCode::InvalidAddress, format!("DEX {id}: код по адресу {module:#x} — не модуль из dex.module_runtime_hashes")));
    }
    if owner.is_zero() || balance < available {
        return Err(ctx.err(ErrorCode::NotApplicable, format!("DEX {id}: на модуле {module:#x} меньше ETH, чем учтено запасом")));
    }
    Ok((module, owner, available))
}

pub(in crate::venues::bsc_dex) async fn connection(ctx: &Ctx) -> Vec<String> {
    if !super::kind_chain::listed(ctx, &["ethervista_native"]) {
        return Vec::new();
    }
    let families = families::all(ctx);
    let mut details = Vec::new();
    for f in families
        .into_iter()
        .filter(|f| f.variant == Variant::EtherVista)
    {
        let generation = ctx.settings.generation();
        let module = ctx.dex_addr("dex.router", f.id);
        if module
            .as_ref()
            .is_err_and(|e| e.code == ErrorCode::NotConfigured)
        {
            details.push(format!("{}: адрес адаптера не задан; резерв V5 для продаж не подключён. Прямой обмен использует возможности кошелька и разрешённого роутера.",f.id));
            continue;
        }
        let check=async {
            module?;
            let head=super::super::quote::white_state::head(ctx,"latest").await?;
            let tag=head.selector();
            let market=ethervista_registry::deployed(ctx,f,&tag).await?;
            let (addr,owner,available)=read(ctx,f,market,&tag).await?;
            if ctx.settings.generation()!=generation {
                return Err(ctx.err(ErrorCode::StaleData,"EtherVista: параметры изменились во время проверки"));
            }
            let eth=num::to_decimal(available,num::NATIVE_DECIMALS)
                .ok_or_else(||ctx.err(ErrorCode::BadResponse,"EtherVista: ETH-резерв не помещается в число"))?;
            Ok(format!("{}: адаптер {addr:#x}, владелец резерва {owner:#x}, резерв {} ETH. Продажа через V5 требует покрытия платы выбранного пула; покупка использует ETH из суммы входа.",f.id,eth.normalize()))
        }.await;
        details.push(
            check.unwrap_or_else(|e| format!("{}: резерв не подтверждён: {}", f.id, e.message)),
        );
    }
    details
}
