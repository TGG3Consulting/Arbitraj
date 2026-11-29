//! Файл: venues/bsc_dex/pools/prop_venue/kipseli.rs
//! Что делает: проверяет всю цепочку кассы Kipseli (LambdaClass V1, семь ролей dex.propamm_roles: router, venue,
//! vault, fallback, pool, logic, singleton) по состоянию одного блока сети площадки: роли — разные адреса, код каждой
//! роли совпадает с хешем из профиля, propAMM / quoteWrapper / swapImpl / wallet / masterCopy указывают на свои роли.
//! Отказ — с именем непрошедшей проверки и «ожидалось / получено».
//! Кто вызывает: pools/prop_venue.rs (state, только при семи ролях).
//! От чего зависит: prop_venue.rs (Roles, failed), nami_batch.rs (batch), solidly_classic_factory.rs (проверка кода).
//! Настройки: dex.propamm_roles [DEX] (читает prop_venue.rs).
use super::{Roles, batch, failed};
use crate::{gateway::errors::GatewayResult, venues::bsc_dex::ctx::Ctx};
use serde_json::Value;

alloy::sol! {
    interface IKipseliCash {
        function propAMM() external view returns(address);
        function quoteWrapper() external view returns(address);
        function swapImpl() external view returns(address);
        function wallet() external view returns(address);
        function masterCopy() external view returns(address);
    }
}
pub(super) async fn state(ctx: &Ctx, r: &Roles, at: &Value) -> GatewayResult<()> {
    let Some([pool, logic, singleton]) = r.intermediaries else {
        return Ok(());
    };
    let roles = [
        r.router.address,
        r.venue.address,
        pool.address,
        logic.address,
        r.vault.address,
        singleton.address,
        r.fallback.address,
    ];
    if roles
        .iter()
        .enumerate()
        .any(|(i, a)| roles[..i].contains(a))
    {
        return Err(failed(ctx, "роли кассы Kipseli — не семь разных адресов"));
    }
    let [p, q, imp, cash, source_cash, master] = [
        batch::view(at, r.venue.address, IKipseliCash::propAMMCall {}),
        batch::view(at, r.venue.address, IKipseliCash::quoteWrapperCall {}),
        batch::view(at, pool.address, IKipseliCash::swapImplCall {}),
        batch::view(at, pool.address, IKipseliCash::walletCall {}),
        batch::view(at, logic.address, IKipseliCash::walletCall {}),
        batch::view(at, r.vault.address, IKipseliCash::masterCopyCall {}),
    ];
    let (v, (), (), ()) = tokio::try_join!(
        batch::read(ctx, [p, q, imp, cash, source_cash, master]),
        pool.check(ctx, at),
        logic.check(ctx, at),
        singleton.check(ctx, at)
    )?;
    let got = [
        (
            "venue.propAMM()",
            batch::decode(&v[0], IKipseliCash::propAMMCall {})?,
            pool.address,
        ),
        (
            "venue.quoteWrapper()",
            batch::decode(&v[1], IKipseliCash::quoteWrapperCall {})?,
            logic.address,
        ),
        (
            "pool.swapImpl()",
            batch::decode(&v[2], IKipseliCash::swapImplCall {})?,
            logic.address,
        ),
        (
            "pool.wallet()",
            batch::decode(&v[3], IKipseliCash::walletCall {})?,
            r.vault.address,
        ),
        (
            "logic.wallet()",
            batch::decode(&v[4], IKipseliCash::walletCall {})?,
            r.vault.address,
        ),
        (
            "vault.masterCopy()",
            batch::decode(&v[5], IKipseliCash::masterCopyCall {})?,
            singleton.address,
        ),
    ];
    for (name, got, want) in got {
        if got != want {
            return Err(failed(
                ctx,
                format!("Kipseli {name}: ожидалось {want}, получено {got}"),
            ));
        }
    }
    Ok(())
}
