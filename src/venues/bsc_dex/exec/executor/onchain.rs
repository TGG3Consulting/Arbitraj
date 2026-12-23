//! Файл: venues/bsc_dex/exec/executor/onchain.rs
//! Что делает: проверка развёрнутого исполнителя по адресу exec.executor_address (ревью 122, пункт 1) — адрес вводится
//! руками, поэтому до любого approve и до сделки сверяется: код по адресу (eth_getCode) побайтно равен
//! contracts/out/ArbExecutor.bin-runtime (как после развёртывания, deploy.rs) — версия v5 (решение 488), или
//! замороженным копиям contracts/out/v4|v3|v2|v1/ArbExecutor.bin-runtime — версии v4 / v3 / v2 / v1
//! (решения 272, 395, 488: развёрнутые раньше исполнители работают как раньше), и слот владельца (раскладка solc, code.rs::owner_slot; у v1 и v2 — слот 0) хранит кошелёк бота. Не
//! совпало — ни разрешения, ни сделки, ошибка с точной причиной. Сверенная версия записывается у кошелька
//! (settings/accounts/edit_version.rs) — по ней котировка решает, идёт ли нативный BNB через исполнитель (mod.rs).
//! Ревью 272 (А1): у v2…v5 читается и слот wnative (обёртка из конструктора) — пишется у кошелька рядом с версией и
//! сверяется с dex.native_wrapped (mod.rs::native_block); несовпадение — нативный BNB через исполнитель не идёт, причина
//! в тексте проверки; ERC-20 путь не затронут.
//! Успешная проверка помнится по паре (адрес, кошелёк) — до смены настройки или кошелька (другая пара — проверка
//! заново); отказ не запоминается. Решение 566 (Н24): память — карта по (площадка, исполнитель, кошелёк); Н5 — warm у
//! кошелька с допущенным заёмщиком сверяет пару через exec/flash/onchain.rs. Кнопка «Проверить подключение» исполнителя (экран площадки DEX) — probe.
//! Кто вызывает: exec/executor/{trade, dry}.rs, exec/native_warm.rs (ensure), exec/executor/pool_gate_native.rs (ready_v7), venue.rs (check_executor → probe).
//! От чего зависит: exec/executor/{code, deploy_gate, live_proof, mod}.rs, node/rpc.rs, wallet/signer.rs, settings/accounts (версия у кошелька).
//! Настройки: exec.executor_address [bsc_dex].
//!
//! eth_getCode / eth_getStorageAt — execution-apis 16caee27 src/eth/state.yaml.

use std::sync::Mutex;

use alloy_primitives::{Address, B256, Bytes};
use serde_json::json;

use crate::gateway::contract::ConnectionCheck;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::ctx::Ctx;
use super::super::super::node::rpc;
use super::super::super::wallet::signer;
use super::code::{self, Version};
use super::{deploy_gate, live_proof};

/// Последняя успешно проверенная пара (адрес исполнителя, кошелёк) площадки DEX (решение 435, 433-и: исполнитель с тем
/// же адресом в другой сети — другой контракт), версия кода по адресу и (ревью 272 А1) обёртка из хранилища v2 (None у
/// v1).
type Checked = (&'static str, Address, Address, Version, Option<Address>);
/// Решение 566 (Н24): одна ячейка стала картой по (площадка, исполнитель, кошелёк) с тем же значением и тем же правилом
/// попадания — при X кошельках, чередующихся по сделкам, код исполнителя на пути сделки не перечитывается.
static CHECKED: Mutex<std::collections::BTreeMap<(&'static str, Address, Address), Checked>> =
    Mutex::new(std::collections::BTreeMap::new());

type ChainExecutor = (u64, Address);
type OwnerAndWrapper = (Address, Option<Address>, Version);
type VerifiedDeployments = std::collections::HashMap<ChainExecutor, OwnerAndWrapper>;

/// A V6 deployment has no upgrade or ownership setters. Only successful inspections enter this
/// per-adapter cache. A wallet or chain mismatch never authorizes use.
#[derive(Default)]
pub(crate) struct AtomicAttestations(Mutex<VerifiedDeployments>);

impl AtomicAttestations {
    fn get(&self, chain: u64, executor: Address) -> Option<OwnerAndWrapper> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).get(&(chain,executor)).copied()
    }
    // Решение 584: версия (v6 / v7) — в той же записи: память не выдаёт v7 за v6.
    fn accept(&self, chain: u64, executor: Address, owner: Address, wrapped: Option<Address>, v: Version) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).insert((chain,executor),(owner,wrapped,v));
    }
}

pub(crate) fn atomic_owner(ctx: &Ctx, executor: Address) -> Option<Address> {
    ctx.evm_chain.atomic_executors().get(ctx.int("dex.evm_chain_id").ok()?, executor).map(|(owner,_,_)| owner)
}

/// Решение 584 (Д4): исполнитель окружения сверен в этом процессе как v7 — память, без узла: у кошелька с допущенным
/// заёмщиком — пара заёмщика (exec/flash/onchain.rs), у прочих — AtomicAttestations. Версию
/// исполнителя заёмщика проверяет вызывающий (exec_info). Ошибок нет.
pub(crate) fn ready_v7(ctx: &Ctx) -> bool {
    if let Some((b, _, _)) = ctx.borrower().filter(|_| !ctx.convert) {
        return super::super::flash::onchain::verified(ctx, b).is_some();
    }
    ctx.exec_info().zip(ctx.chain_id()).is_some_and(|((x, _), chain)| {
        ctx.evm_chain.atomic_executors().get(chain, x).is_some_and(|(_, _, v)| v == Version::V7)
    })
}

fn remember_atomic(ctx: &Ctx, executor: Address, wallet: Address, v: Version, wrapped: Option<Address>) {
    // Решение 584: v7 — тот же фронт с executeWithTip и движком (без методов смены владельца и обновления).
    if matches!(v, Version::V6 | Version::V7) && let Ok(chain) = ctx.int("dex.evm_chain_id") {
        ctx.evm_chain.atomic_executors().accept(chain, executor, wallet, wrapped, v);
    }
}

/// Eagerly inspect new V6 mappings, and retry after secrets become available.
/// An unknown contract still goes through the ordinary full inspection.
pub(crate) async fn warm(ctx: &Ctx) {
    // Решение 566 (Н5): у кошелька с допущенным заёмщиком exec_info — исполнитель заёмщика (его владелец — заёмщик, не
    // кошелёк): сверяется парой через exec/flash/onchain.rs (итог помнится, повторных безуспешных сверок нет).
    if ctx.borrower().is_some() {
        return super::super::flash::onchain::warm(ctx).await;
    }
    let Some((executor, version)) = ctx.exec_info() else { return };
    if version.is_some_and(|v| !matches!(v, Version::V6 | Version::V7)) || atomic_owner(ctx,executor).is_some() { return; }
    if let Ok(wallet) = signer::address(ctx) {
        let _ = ensure(ctx,executor,wallet).await;
    }
}

/// Исполнитель по адресу — наш и принадлежит кошельку. Принимает: адрес исполнителя, кошелёк бота.
/// Возвращает: версию кода (решение 272). Ошибки: InvalidAddress (нет кода / код не тот / владелец не кошелёк — текст
/// причины), Internal (артефакт), узел.
/// Ревью 272 (Б2): память совпала, а запись кошелька — нет (версию сбросил откат «Записать после проверки» на тот же
/// адрес) — запись восстанавливается из памяти (иначе нативный BNB молча выключен до перезапуска).
pub async fn ensure(ctx: &Ctx, executor: Address, wallet: Address) -> GatewayResult<Version> {
    let verified = ctx.int("dex.evm_chain_id").ok().and_then(|chain| ctx.evm_chain.atomic_executors().get(chain, executor))
        .filter(|(owner,_,_)| *owner == wallet)
        .map(|(_,wrapped,v)| (ctx.place.id, executor, wallet, v, wrapped));
    let hit = verified.or_else(|| {
        let m = CHECKED.lock().unwrap_or_else(|p| p.into_inner());
        m.get(&(ctx.place.id, executor, wallet)).copied().filter(|x| !matches!(x.3, Version::V6 | Version::V7))
    });
    if let Some((at, x, w, v, wrapped)) = hit
        && (at, x, w) == (ctx.place.id, executor, wallet)
    {
        let rec = ctx.wallet().ok();
        let same = rec.is_some_and(|r| {
            r.executor_version.as_deref() == Some(v.label())
                && r.executor_wrapped == wrapped.map(|a| format!("{a:#x}"))
        });
        if !same {
            remember(ctx, executor, v, wrapped).await;
        }
        return Ok(v);
    }
    match inspect(ctx, executor, wallet).await? {
        Ok((_, v, wrapped)) => {
            remember_atomic(ctx, executor, wallet, v, wrapped);
            CHECKED.lock().unwrap_or_else(|p| p.into_inner())
                .insert((ctx.place.id, executor, wallet), (ctx.place.id, executor, wallet, v, wrapped));
            remember(ctx, executor, v, wrapped).await;
            Ok(v)
        }
        Err(why) => Err(ctx.err(
            ErrorCode::InvalidAddress,
            format!(
                "исполнитель кошелька «{}»: {why} — разрешения и сделки через исполнитель нет",
                ctx.wallet_name()
            ),
        )),
    }
}

/// Решение 272: сверенная версия и (ревью А1) обёртка из хранилища v2 — у записи кошелька окружения (если адрес
/// исполнителя у него тот же). Запись не перезапускает подписки кошельков (ревью Б1, edit_version.rs). Сбой записи —
/// в журнал (сделка не останавливается: версия в памяти CHECKED уже есть). Ошибок нет.
async fn remember(ctx: &Ctx, executor: Address, v: Version, wrapped: Option<Address>) {
    let Ok(w) = ctx.wallet() else { return };
    let addr = format!("{executor:#x}");
    let label = Some(v.label().to_string());
    let wrap = wrapped.map(|a| format!("{a:#x}"));
    if let Err(e) = ctx
        .settings
        .accounts()
        .set_executor_version_at(
            ctx.place.id,
            &w.id,
            &addr,
            label,
            wrap,
            "сверка кода исполнителя",
        )
        .await
    {
        let text = format!(
            "версия исполнителя {addr} не записана у кошелька «{}»: {e}",
            w.name
        );
        ctx.log(
            crate::storage::journal::Level::Error,
            "dex.executor",
            text,
            None,
        )
        .await;
    }
}

/// Сверка с узла (без памяти). Возвращает: Ok((описание, версия, обёртка из слота wnative — только v2)) или Err(точная
/// причина). Ошибки: Internal (артефакт), узел.
pub(crate) async fn inspect(
    ctx: &Ctx,
    executor: Address,
    wallet: Address,
) -> GatewayResult<Result<(String, Version, Option<Address>), String>> {
    let internal = |w: String| ctx.err(ErrorCode::Internal, w);
    let have: Bytes = rpc::call(ctx, "eth_getCode", json!([executor, "latest"])).await?;
    if have.is_empty() {
        return Ok(Err(format!("по адресу {executor:#x} нет кода контракта")));
    }
    let Some(version) = code::version_of(&have).map_err(internal)? else {
        // Решение 488: текущая сборка contracts/out/ — v5; v4 / v3 — замороженные копии contracts/out/v4/ и v3/.
        let (cur, v4, v3, v2, v1) = (
            code::runtime().map_err(internal)?,
            code::runtime_v4().map_err(internal)?,
            code::runtime_v3().map_err(internal)?,
            code::runtime_v2().map_err(internal)?,
            code::runtime_v1().map_err(internal)?,
        );
        return Ok(Err(format!(
            "код по адресу {executor:#x} ({} байт) не совпал ни с текущей сборкой contracts/out/ArbExecutor.bin-runtime \
             ({} байт), ни с v4 contracts/out/v4/ArbExecutor.bin-runtime ({} байт), ни с v3 \
             contracts/out/v3/ArbExecutor.bin-runtime ({} байт), ни с v2 contracts/out/v2/ArbExecutor.bin-runtime \
             ({} байт), ни с v1 contracts/out/v1/ArbExecutor.bin-runtime ({} байт)",
            have.len(),
            cur.len(),
            v4.len(),
            v3.len(),
            v2.len(),
            v1.len()
        )));
    };
    if matches!(version, Version::V6 | Version::V7) {
        let engine = Address::from_word(word(ctx, executor, Ok(B256::from(alloy_primitives::U256::from(2)))).await?);
        if engine != executor.create(1) {
            return Ok(Err("адрес движка V6 отличается от адреса первого CREATE исполнителя".into()));
        }
        let runtime: Bytes = rpc::call(ctx, "eth_getCode", json!([engine, "latest"])).await?;
        if runtime != code::engine_v6().map_err(internal)? {
            return Ok(Err("код движка V6 отличается от закреплённой сборки".into()));
        }
    }
    // Решение 584 (Б): у v7 ещё модуль нативной валюты — слот native4 = второй CREATE фронта, код = out/v7.
    if version == Version::V7 {
        let module = Address::from_word(word(ctx, executor, Ok(super::code_v7::module_slot())).await?);
        if module != executor.create(2) {
            return Ok(Err("адрес модуля v7 отличается от адреса второго CREATE исполнителя".into()));
        }
        let runtime: Bytes = rpc::call(ctx, "eth_getCode", json!([module, "latest"])).await?;
        if runtime != super::code_v7::module().map_err(internal)? {
            return Ok(Err("код модуля v7 отличается от закреплённой сборки".into()));
        }
    }
    let owner = Address::from_word(word(ctx, executor, code::owner_slot()).await?);
    if owner != wallet {
        return Ok(Err(format!(
            "владелец исполнителя {owner:#x} — не кошелёк бота {wallet:#x}"
        )));
    }
    // Слот wnative у v2 и v3 один и тот же (слот 1: хранилище v3 не менялось — решение 395).
    let wrapped = match version {
        Version::V2 | Version::V3 | Version::V4 | Version::V5 | Version::V6 | Version::V7 => Some(Address::from_word(
            word(ctx, executor, code::wnative_slot()).await?,
        )),
        Version::V1 => None,
    };
    Ok(Ok((
        describe(ctx, executor, wallet, version, wrapped),
        version,
        wrapped,
    )))
}

/// Слово хранилища исполнителя (eth_getStorageAt) по слоту из раскладки. Ошибки: Internal (раскладка), узел.
async fn word(ctx: &Ctx, executor: Address, slot: Result<B256, String>) -> GatewayResult<B256> {
    let slot = slot.map_err(|w| ctx.err(ErrorCode::Internal, w))?;
    rpc::call(ctx, "eth_getStorageAt", json!([executor, slot, "latest"])).await
}

/// Текст успешной сверки с версией (решение 272) и обёрткой v2 против dex.native_wrapped (ревью А1). Ошибок нет.
fn describe(
    ctx: &Ctx,
    executor: Address,
    wallet: Address,
    v: Version,
    wrapped: Option<Address>,
) -> String {
    let what = match (v, wrapped, ctx.addr("dex.native_wrapped").ok()) {
        (Version::V1, _, _) => format!(
            "версия v1 (нативная монета {} через форки и виды «только исполнитель» не торгуется — переразверните исполнитель)",
            super::super::super::place_label::native(ctx)
        ),
        (_, Some(have), Some(want)) if have == want => format!(
            "версия {}, обёртка {have:#x} = dex.native_wrapped (нативная монета {} монетой сделки идёт){}",
            v.label(),
            super::super::super::place_label::native(ctx),
            v3_note(ctx, v)
        ),
        (_, have, want) => format!(
            "версия {}, но обёртка в исполнителе {} ≠ dex.native_wrapped {} — нативная монета {} через этот исполнитель НЕ \
             идёт (ERC-20 — как обычно; переразверните исполнитель при верной dex.native_wrapped){}",
            v.label(),
            have.map_or("не прочитана".into(), |a| format!("{a:#x}")),
            want.map_or("(не задана)".into(), |a| format!("{a:#x}")),
            super::super::super::place_label::native(ctx),
            v3_note(ctx, v)
        ),
    };
    format!(
        "исполнитель {executor:#x}: код совпал с репозиторием, {what}, владелец — кошелёк бота {wallet:#x}"
    )
}

/// Решение 395 (t181): хвост текста сверки про шаги пулов внутри менеджеров (Uniswap V4, PancakeSwap Infinity).
/// Решение 399 (Н2): у v1 / v2 «что делать» — deploy_gate::need_v3 (пока v3 не принят — без призыва переразвернуть).
/// Решение 461: у v3 / v4 — запись приёмки версии кошелька в сети площадки (dex.evm_chain_id). Принимает: окружение,
/// версию. Ошибок нет.
fn v3_note(ctx: &Ctx, v: Version) -> String {
    if v >= Version::V3 {
        // Решение 400: шаги есть в коде, исполняются только классы, принятые записью симуляции на живых пулах.
        format!(
            "; шаги Uniswap V4 и PancakeSwap Infinity (CL, Bin, Stable) в коде есть — {}",
            live_proof::listing_for(v, live_proof::chain_of(ctx))
        )
    } else {
        format!(
            "; шагов Uniswap V4 и PancakeSwap Infinity нет (маршрут, где они смешаны с другими DEX, этим кошельком не \
             исполняется — {})",
            deploy_gate::need_v3()
        )
    }
}

/// Кнопка «Проверить подключение» исполнителя: «Подключено …» или точная причина (адрес не задан, ключ кошелька,
/// нет кода, код не тот, владелец не кошелёк, узел). Ошибок нет: причина — в details.
pub async fn probe(ctx: &Ctx) -> ConnectionCheck {
    let res = async {
        let Some(executor) = super::address(ctx).map_err(|e| e.message)? else {
            return Err(format!(
                "у кошелька «{}» не развёрнут исполнитель (экран «Маппинг кошельков»)",
                ctx.wallet_name()
            ));
        };
        let wallet = signer::address(ctx).map_err(|e| e.message)?;
        let (text, v, wrapped) = inspect(ctx, executor, wallet)
            .await
            .map_err(|e| e.message)??;
        remember_atomic(ctx, executor, wallet, v, wrapped);
        remember(ctx, executor, v, wrapped).await;
        Ok(text)
    }
    .await;
    match res {
        Ok(s) => ConnectionCheck {
            ok: true,
            details: format!("Подключено: {s}"),
        },
        Err(why) => ConnectionCheck {
            ok: false,
            details: why,
        },
    }
}

#[cfg(test)]
mod atomic_tests {
    use super::*;
    use crate::settings::scope::Scope;
    use crate::venues::bsc_dex::settings_epoch;

    #[tokio::test]
    async fn alternating_attested_v6_wallets_use_no_rpc() {
        let ctx = settings_epoch::tests::ctx("verified-v6-wallets").await;
        ctx.settings.set("dex.evm_chain_id", Scope::Venue(ctx.place.id.into()), Some(json!(56)), "fixture").await.unwrap();
        let e1 = Address::repeat_byte(0x11);
        let e2 = Address::repeat_byte(0x22);
        let w1 = Address::repeat_byte(0x33);
        let w2 = Address::repeat_byte(0x44);
        let wrapped = Some(Address::repeat_byte(0x55));
        remember_atomic(&ctx,e1,w1,Version::V6,wrapped);
        remember_atomic(&ctx,e2,w2,Version::V6,wrapped);
        // No node URL exists. Any accidental call to inspect (including eth_getCode/storage) fails.
        for (executor, wallet) in [(e1,w1),(e2,w2),(e1,w1),(e2,w2)] {
            assert_eq!(ensure(&ctx,executor,wallet).await.unwrap(), Version::V6);
        }
        assert!(ensure(&ctx,e1,w2).await.is_err());
        assert!(ensure(&ctx,Address::repeat_byte(0xee),w1).await.is_err());
        ctx.settings.set("dex.evm_chain_id", Scope::Venue(ctx.place.id.into()), Some(json!(1)), "fixture").await.unwrap();
        assert!(ensure(&ctx,e1,w1).await.is_err());
    }
}
