//! Файл: venues/bsc_dex/pools/integral_size.rs
//! Что делает: реестр Integral SIZE, реализация Relayer и доступность немедленной выплаты на одном блоке (state,
//! module, funded) и проверка пула (verify). Сдвиг поколения настроек во время чтения — временная ошибка StaleData
//! (settings_epoch.rs) → Verdict::Failed и повтор dex.verify_retry_s, а не отказ NotApplicable (judge).
//! Источник: https://github.com/IntegralHQ/Integral-SIZE-Smart-Contracts
//! Кто вызывает: pools/verify_stable_u.rs (verify), pools/integral_directory.rs, pools/integral_quotes.rs,
//! quote/integral_pricing.rs, exec/integral_plan.rs, check/probe_exec.rs.
//! От чего зависит: ctx.rs, families.rs, nami_batch.rs, solidly_classic_factory.rs (код ролей), safeswap_trade.rs
//! (хеши), verify.rs (Candidate, Verdict), verify_woo.rs (found), settings_epoch.rs.
//! Настройки: dex.factory, dex.quoter, dex.router, dex.integral_delay, dex.proxy_implementations,
//! dex.proxy_runtime_hashes, dex.factory_runtime_hash, dex.quoter_runtime_hash [DEX]; dex.native_wrapped [площадка DEX].
use super::{
    families::Family,
    nami_batch as batch, solidly_classic_factory as code,
    verify::{Candidate, Verdict},
};
use crate::{
    core::types::PoolRef,
    gateway::errors::{ErrorCode, GatewayError, GatewayResult},
    venues::bsc_dex::ctx::Ctx,
};
use alloy_primitives::{Address, B256, U256};
use serde_json::Value;

alloy::sol! { interface ISize {
    function getPair(address a,address b) external view returns(address);
    function allPairsLength() external view returns(uint256);
    function allPairs(uint256 i) external view returns(address);
    function token0() external view returns(address);
    function token1() external view returns(address);
    function trader() external view returns(address);
    function factory() external view returns(address);
    function relayer() external view returns(address);
    function implementation() external view returns(address);
    function delay() external view returns(address);
    function weth() external view returns(address);
    function isPairEnabled(address pair) external view returns(bool);
    function quoteSell(address a,address b,uint256 amount) external view returns(uint256);
    function quoteBuy(address a,address b,uint256 amount) external view returns(uint256);
    function gasPrice() external view returns(uint256);
    function executionGasLimit() external view returns(uint256);
}}
/// Что делает: общий отказ без имени проверки (для вызывающих вне файла) — NotApplicable, пул отклоняется.
/// Принимает: окружение. Возвращает: ошибку. Ошибок нет.
pub(crate) fn bad(ctx: &Ctx) -> GatewayError {
    failed(ctx, "реестр, роли, код или доступность немедленного обмена")
}
/// Отказ с именем непрошедшей проверки и, где есть, «ожидалось / получено». Принимает: окружение, текст проверки.
/// Возвращает: NotApplicable «Integral SIZE: не совпало — …».
pub(crate) fn failed(ctx: &Ctx, why: impl std::fmt::Display) -> GatewayError {
    ctx.err(
        ErrorCode::NotApplicable,
        format!("Integral SIZE: не совпало — {why}"),
    )
}
/// Роли Integral SIZE из настроек DEX: фабрика, Relayer (прокси и реализация), Delay и хеши их кода.
#[derive(Clone, Copy)]
pub(crate) struct Roles {
    pub factory: Address,
    pub relay: Address,
    pub implementation: Address,
    pub delay: Address,
    factory_hash: B256,
    relay_hash: B256,
    impl_hash: B256,
    delay_hash: B256,
}
impl Roles {
    /// Что делает: код Relayer (прокси, реализация) для проверки исполнителя. Принимает: роли. Возвращает: код. Ошибок нет.
    pub(crate) fn code_identity(self) -> crate::venues::bsc_dex::exec::carbon_binding::Code {
        crate::venues::bsc_dex::exec::carbon_binding::Code {
            shell: self.relay_hash,
            implementation: self.implementation,
            runtime: self.impl_hash,
        }
    }
    /// Что делает: роли из настроек DEX. Принимает: окружение, id DEX. Возвращает: роли.
    /// Ошибки: NotConfigured — настройка не задана; NotApplicable (bad) — строка не одна, не адрес/хеш или ноль.
    pub(crate) fn read(ctx: &Ctx, id: &str) -> GatewayResult<Self> {
        let scalar = |key| super::safeswap_trade::hash(ctx, id, key);
        let one = |key| -> GatewayResult<String> {
            let rows = ctx.dex_list(key, id)?;
            let [row] = rows.as_slice() else {
                return Err(failed(
                    ctx,
                    format!("{key}: ожидалась 1 строка, получено {}", rows.len()),
                ));
            };
            Ok(row.clone())
        };
        let delay = one("dex.integral_delay")?;
        let fields: Vec<_> = delay.split_whitespace().collect();
        let [a, h] = fields.as_slice() else {
            return Err(failed(
                ctx,
                format!(
                    "dex.integral_delay: ожидалось 2 поля (адрес, хеш), получено {}",
                    fields.len()
                ),
            ));
        };
        let roles = Self {
            factory: ctx.dex_addr("dex.factory", id)?,
            relay: ctx.dex_addr("dex.quoter", id)?,
            implementation: one("dex.proxy_implementations")?
                .parse()
                .map_err(|_| failed(ctx, "dex.proxy_implementations: не адрес"))?,
            delay: a
                .parse()
                .map_err(|_| failed(ctx, format!("dex.integral_delay: адрес «{a}» неверный")))?,
            factory_hash: scalar("dex.factory_runtime_hash")?,
            relay_hash: scalar("dex.quoter_runtime_hash")?,
            impl_hash: one("dex.proxy_runtime_hashes")?
                .parse()
                .map_err(|_| failed(ctx, "dex.proxy_runtime_hashes: не хеш"))?,
            delay_hash: h
                .parse()
                .map_err(|_| failed(ctx, format!("dex.integral_delay: хеш «{h}» неверный")))?,
        };
        if [
            roles.factory,
            roles.relay,
            roles.implementation,
            roles.delay,
        ]
        .iter()
        .any(|a| a.is_zero())
            || [roles.impl_hash, roles.delay_hash]
                .iter()
                .any(|h| h.is_zero())
        {
            return Err(failed(
                ctx,
                "нулевой адрес роли (factory, relayer, реализация, delay) или нулевой хеш кода",
            ));
        }
        Ok(roles)
    }
    /// Что делает: код фабрики на блоке совпадает с хешем. Принимает: окружение, блок. Ошибки: узел; несовпадение кода.
    pub(super) async fn factory_code(self, ctx: &Ctx, at: &Value) -> GatewayResult<()> {
        code::plain(ctx, self.factory, self.factory_hash, at).await
    }
    /// Что делает: код фабрики, Relayer (с реализацией) и Delay на блоке. Ошибки: узел; несовпадение кода.
    async fn code(self, ctx: &Ctx, at: &Value) -> GatewayResult<()> {
        tokio::try_join!(
            code::plain(ctx, self.factory, self.factory_hash, at),
            code::bind(
                ctx,
                self.relay,
                self.relay_hash,
                Some((self.implementation, self.impl_hash)),
                at
            ),
            code::plain(ctx, self.delay, self.delay_hash, at)
        )?;
        Ok(())
    }
}
/// Что делает: состояние рынка на блоке — реестр, роли, код, разрешение немедленного обмена. Отключённый разрешённый
/// рынок остаётся в реестре и перечитывается на следующей голове.
/// Принимает: окружение, вид DEX, пул, пара (по возрастанию), блок. Возвращает: роли и включён ли рынок.
/// Ошибки: NotApplicable (bad) — не совпали реестр/роли/код; StaleData (settings_epoch) — настройки сменились во время
/// чтения, повтор; узел.
pub(crate) async fn state(
    ctx: &Ctx,
    f: &Family,
    pool: Address,
    (a, b): (Address, Address),
    at: &Value,
) -> GatewayResult<(Roles, bool)> {
    let g = ctx.settings.generation();
    let r = Roles::read(ctx, f.id)?;
    if a.is_zero() || a >= b || pool.is_zero() {
        return Err(failed(
            ctx,
            format!("пара {a}/{b} не упорядочена или нулевая, либо нулевой пул {pool}"),
        ));
    }
    let calls = [
        batch::view(at, r.factory, ISize::getPairCall { a, b }),
        batch::view(at, pool, ISize::token0Call {}),
        batch::view(at, pool, ISize::token1Call {}),
        batch::view(at, pool, ISize::factoryCall {}),
        batch::view(at, pool, ISize::traderCall {}),
        batch::view(at, r.relay, ISize::implementationCall {}),
        batch::view(at, r.relay, ISize::factoryCall {}),
        batch::view(at, r.relay, ISize::delayCall {}),
        batch::view(at, r.delay, ISize::factoryCall {}),
        batch::view(at, r.delay, ISize::relayerCall {}),
        batch::view(at, r.relay, ISize::wethCall {}),
        batch::view(at, r.relay, ISize::isPairEnabledCall { pair: pool }),
    ];
    let (rows, ()) = tokio::try_join!(batch::read(ctx, calls), r.code(ctx, at))?;
    let names = [
        "factory.getPair",
        "pair.token0",
        "pair.token1",
        "pair.factory",
        "pair.trader",
        "relayer.implementation",
        "relayer.factory",
        "relayer.delay",
        "delay.factory",
        "delay.relayer",
        "relayer.weth (dex.native_wrapped)",
    ];
    for ((row, expected), name) in rows
        .iter()
        .zip([
            pool,
            a,
            b,
            r.factory,
            r.delay,
            r.implementation,
            r.factory,
            r.delay,
            r.factory,
            r.relay,
            ctx.addr("dex.native_wrapped")?,
        ])
        .zip(names)
    {
        let got = batch::decode(row, ISize::factoryCall {})?;
        if got != expected {
            return Err(failed(
                ctx,
                format!("{name}(): ожидалось {expected}, получено {got}"),
            ));
        }
    }
    let enabled = batch::decode(&rows[11], ISize::isPairEnabledCall { pair: pool })?;
    crate::venues::bsc_dex::settings_epoch::check(ctx, g)?;
    Ok((r, enabled))
}
/// Что делает: модуль прямого обмена dex.router привязан к тем же ролям и проверен по коду.
/// Принимает: окружение, вид DEX, роли, блок. Возвращает: адрес модуля.
/// Ошибки: NotApplicable (bad) — роли модуля не те; StaleData — настройки сменились во время чтения; узел.
pub(crate) async fn module(ctx: &Ctx, f: &Family, r: Roles, at: &Value) -> GatewayResult<Address> {
    let g = ctx.settings.generation();
    let m = ctx.dex_addr("dex.router", f.id)?;
    let (rows, ()) = tokio::try_join!(
        batch::read(
            ctx,
            [
                batch::view(at, m, ISize::factoryCall {}),
                batch::view(at, m, ISize::delayCall {}),
                batch::view(at, m, ISize::relayerCall {}),
                batch::view(at, m, ISize::implementationCall {})
            ]
        ),
        super::direct_module::verify_code(ctx, f.id, m, at)
    )?;
    for ((row, expected), name) in rows
        .iter()
        .zip([r.factory, r.delay, r.relay, r.implementation])
        .zip(["factory", "delay", "relayer", "implementation"])
    {
        let got = batch::decode(row, ISize::factoryCall {})?;
        if got != expected {
            return Err(failed(
                ctx,
                format!("модуль {m} {name}(): ожидалось {expected}, получено {got}"),
            ));
        }
    }
    crate::venues::bsc_dex::settings_epoch::check(ctx, g)?;
    Ok(m)
}
/// Что делает: проверка пула справочника (state на последнем блоке). Принимает: окружение, кандидата.
/// Возвращает: итог judge. Ошибок нет.
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    let check: GatewayResult<PoolRef> = async {
        let pool = c
            .pool
            .parse()
            .map_err(|_| failed(ctx, format!("адрес пула «{}» неверный", c.pool)))?;
        let at = super::nami::block(ctx, "latest").await?;
        state(
            ctx,
            c.family,
            pool,
            super::discover::sorted(c.coin, c.quote),
            &at,
        )
        .await?;
        Ok(PoolRef::Contract(pool))
    }
    .await;
    judge(c, check)
}
/// Что делает: итог проверки пула по результату чтения (verify.rs of_error): NotApplicable/BadResponse — Rejected;
/// NotConfigured — NotConnected; прочее (узел, StaleData сдвига поколения настроек — settings_epoch.rs) — Failed и
/// повтор dex.verify_retry_s.
/// Принимает: кандидата, результат чтения. Возвращает: итог. Ошибок нет.
pub(super) fn judge(c: &Candidate, check: GatewayResult<PoolRef>) -> Verdict {
    match check {
        Ok(p) => Verdict::Taken(Box::new(super::verify_woo::found(c, p))),
        // Аудит pools g–o, п. 4: форма ответа и не заданная настройка — не «не проверен» (вечный повтор).
        Err(e) => super::verify::of_error(e),
    }
}
/// Что делает: хватает ли у Relayer газа на исполнение (gasPrice × executionGasLimit ≤ баланс) на блоке.
/// Принимает: окружение, роли, блок. Возвращает: да/нет. Ошибки: узел, разбор ответа.
pub(in crate::venues::bsc_dex) async fn funded(
    ctx: &Ctx,
    r: Roles,
    at: &Value,
) -> GatewayResult<bool> {
    use crate::venues::bsc_dex::node::rpc;
    let (rows, balance): (_, U256) = tokio::try_join!(
        batch::read(
            ctx,
            [
                batch::view(at, r.delay, ISize::gasPriceCall {}),
                batch::view(at, r.relay, ISize::executionGasLimitCall {})
            ]
        ),
        rpc::call(ctx, "eth_getBalance", serde_json::json!([r.relay, at]))
    )?;
    let price = batch::decode(&rows[0], ISize::gasPriceCall {})?;
    let limit = batch::decode(&rows[1], ISize::executionGasLimitCall {})?;
    Ok(price.checked_mul(limit).is_some_and(|fee| fee <= balance))
}
#[cfg(test)]
#[path = "integral_size_tests.rs"]
mod tests;
