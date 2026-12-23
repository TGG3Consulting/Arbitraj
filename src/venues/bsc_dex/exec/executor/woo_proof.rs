//! Файл: venues/bsc_dex/exec/executor/woo_proof.rs
//! Что делает: решение 596 — шаг WOO исполнителя (WooFi WooPPV2) открыт только там, где он уже прошёл на живом пуле:
//! вшитые записи eth_simulateV1 (approve → query → execute через код исполнителя на одном блоке сети). Запись принята,
//! если SHA-256 кода в ней — код этой версии (code.rs), реализация — из слота EIP-1967 той же записи, пул не на паузе и у
//! КАЖДОГО токена обе стороны на всех суммах: выход = query = прирост владельца, вход списан ровно, остатков на
//! исполнителе нет, минимум + 1 откатывается, прочие вызовы прошли, блок — тот же. Разбор — один раз за запуск.
//! Открыто при совпадении тройки (версия кошелька, chainId, dex.pool_implementation); код пула сменился — закрыто.
//! v7 (решение 584) — сверх того сеть обязана уже иметь принятую запись приёмки v7 (deploy_gate.rs — то же правило, что у
//! кнопки «Развернуть»): запись WOO сама сеть для v7 не открывает. Сейчас v7 принят в BSC и Ethereum; записи WOO Base и
//! Arbitrum вшиты и откроются вместе с приёмкой v7. У v5 и v6 такого условия нет, как и раньше.
//! Записи: tests/data/first_run_dex_2026-11-26/woofi_base.json (Base, v5), tests/data/woofi_chains_2026-12-23 (BSC и
//! Arbitrum v5, v6, v7; Base v6, v7; снимает scripts/record_woo_chain.py).
//! Кто вызывает: pools/exec_callback.rs (usable, missing), callback_at.rs (missing_at).
//! От чего зависит: code.rs (Version, runtime_sha256_of, engine_sha256_v6), code_v7.rs (runtime_set), deploy_gate.rs,
//! live_proof.rs, pools/families.rs, ctx.rs.
//! Настройки: dex.pool_implementation [DEX].

use std::sync::LazyLock;

use alloy_primitives::{Address, U256};
use serde_json::Value;

use super::super::super::ctx::Ctx;
use super::super::super::pools::families::Family;
use super::code::{self, Version};
use super::{code_v7, deploy_gate, live_proof};

/// Вшитые записи.
const RECORDS: [&str; 9] = [
    include_str!("../../../../../tests/data/first_run_dex_2026-11-26/woofi_base.json"),
    include_str!("../../../../../tests/data/woofi_chains_2026-12-23/bsc_v5.json"),
    include_str!("../../../../../tests/data/woofi_chains_2026-12-23/bsc_v6.json"),
    include_str!("../../../../../tests/data/woofi_chains_2026-12-23/arbitrum_v5.json"),
    include_str!("../../../../../tests/data/woofi_chains_2026-12-23/arbitrum_v6.json"),
    include_str!("../../../../../tests/data/woofi_chains_2026-12-23/base_v6.json"),
    include_str!("../../../../../tests/data/woofi_chains_2026-12-23/bsc_v7.json"),
    include_str!("../../../../../tests/data/woofi_chains_2026-12-23/base_v7.json"),
    include_str!("../../../../../tests/data/woofi_chains_2026-12-23/arbitrum_v7.json"),
];

/// Принятая запись: версия исполнителя, chainId, реализация WooPPV2.
pub type Proof = (Version, u64, Address);

/// Верные записи и открыта ли по каждой сеть (network). Обе части вшиты в сборку — считаются один раз.
static PROOFS: LazyLock<Vec<(Proof, bool)>> = LazyLock::new(|| {
    let good = RECORDS.iter().filter_map(|t| check(t).ok());
    good.map(|p| (p, network(p.0, p.1))).collect()
});

/// Допущена ли версия в сети сверх записи WOO: v7 — только где он принят записью приёмки (шапка). Ошибок нет.
fn network(v: Version, chain: u64) -> bool {
    let list = live_proof::verdicts_of(v, Some(chain));
    v != Version::V7 || deploy_gate::refusal_for(v, Some(chain), list).is_none()
}

/// Что делает: проверка одной записи (шапка). Принимает: текст JSON. Возвращает: тройку. Ошибки: текст — что не сошлось.
pub fn check(text: &str) -> Result<Proof, String> {
    let r: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let sha = r["runtime_file_sha256"].as_str();
    let v = [Version::V5, Version::V6, Version::V7]
        .into_iter()
        .find(|v| sha.is_some() && code::runtime_sha256_of(*v) == sha)
        .ok_or("код исполнителя записи не совпал ни с одной сборкой")?;
    // У v6 обмен идёт кодом движка — его хеш в записи тоже обязан совпасть.
    if v == Version::V6 && r["runtime"][1]["sha256"].as_str() != code::engine_sha256_v6() {
        return Err("код движка v6 записи не совпал со сборкой".into());
    }
    // У v7 — фронт, движок и модуль: все три кода записи — этой сборки.
    if v == Version::V7 {
        let have: Option<Vec<&str>> =
            r["runtime"].as_array().and_then(|l| l.iter().map(|x| x["sha256"].as_str()).collect());
        if have.is_none() || have != code_v7::runtime_set() {
            return Err("коды фронта, движка и модуля v7 записи не совпали со сборкой".into());
        }
    }
    let chain = r["chain_id"].as_u64().ok_or("нет chain_id")?;
    let slot = word(&r["raw_slot"]).ok_or("нет слота реализации")?;
    let implementation = Address::from_word(slot.into());
    let named = format!("{implementation:#x}");
    if implementation.is_zero() || r["implementation"].as_str() != Some(named.as_str()) {
        return Err("реализация записи — не из слота прокси".into());
    }
    if r["paused"].as_bool() != Some(false) {
        return Err("пул на паузе".into());
    }
    let cases = r["cases"].as_array().filter(|c| !c.is_empty()).ok_or("нет обменов")?;
    let side = |c: &Value| (c["source"].to_string(), c["target"].to_string());
    for c in cases {
        case(c, &r)?;
        let (from, to) = side(c);
        if !cases.iter().any(|x| side(x) == (to.clone(), from.clone())) {
            return Err(format!("нет обратной стороны {to} → {from}"));
        }
    }
    Ok((v, chain, implementation))
}

/// Один обмен записи. Ошибки: текст — что не сошлось.
fn case(c: &Value, r: &Value) -> Result<(), String> {
    let rows = &c["results"];
    let n = |k: &str| word(&rows[k]["returnData"]).ok_or(format!("нет ответа {k}"));
    for k in ["approve", "quote", "in_before", "out_before", "exact", "in_after", "out_after"] {
        if rows[k]["status"].as_str() != Some("0x1") {
            return Err(format!("вызов {k} не прошёл"));
        }
    }
    let input = c["input"].as_str().and_then(|x| x.parse::<U256>().ok()).unwrap_or_default();
    let (out, spent) = (n("exact")?, n("in_before")?.saturating_sub(n("in_after")?));
    let clean = n("executor_in")?.is_zero() && n("executor_out")?.is_zero();
    let gain = n("out_after")?.saturating_sub(n("out_before")?);
    let same_block = c["parent_hash"].is_string() && c["parent_hash"] == r["selector"]["blockHash"];
    if out.is_zero() || out != n("quote")? || out != gain || input.is_zero() || spent != input || !clean {
        return Err("выход, списание или остатки не сошлись".into());
    }
    if rows["above"]["status"].as_str() != Some("0x0") || !same_block {
        return Err("минимум + 1 прошёл или блок другой".into());
    }
    Ok(())
}

/// Первые 32 байта ответа. Ошибок нет (не слово — None).
fn word(v: &Value) -> Option<U256> {
    let hex = v.as_str()?.strip_prefix("0x")?;
    (hex.len() == 64).then(|| U256::from_str_radix(hex, 16).ok())?
}

/// Что делает: открыт ли шаг записью для версии `v`, сети и реализации. Ошибок нет.
pub fn accepted(v: Version, chain: u64, implementation: Address) -> bool {
    PROOFS.contains(&((v, chain, implementation), true))
}

/// Сеть площадки и закреплённая реализация DEX. Ошибки: текст — чего нет.
fn place(ctx: &Ctx, f: &Family) -> Result<(u64, Address), String> {
    let chain = ctx.chain_id().ok_or("сеть площадки неизвестна (dex.evm_chain_id)")?;
    let implementation = ctx.dex_addr("dex.pool_implementation", f.id).map_err(|e| e.message)?;
    Ok((chain, implementation))
}

/// Что делает: горячий путь — шаг WOO открыт для сверенной версии. Принимает: окружение, вид, версию. Ошибок нет.
pub fn usable(ctx: &Ctx, f: &Family, v: Version) -> bool {
    place(ctx, f).is_ok_and(|(chain, implementation)| accepted(v, chain, implementation))
}

/// Что делает: причина, по которой шаг WOO закрыт. Принимает: окружение, вид, версию исполнителя кошелька (читается,
/// только когда запись для сети и реализации есть: сначала запись, потом исполнитель; Ok(None) — исполнителя нет).
/// Возвращает: None — открыт или у кошелька нет исполнителя (это скажет вызывающий). Ошибок нет.
pub fn missing(
    ctx: &Ctx,
    f: &Family,
    version: impl FnOnce() -> Result<Option<Version>, String>,
) -> Option<String> {
    let (chain, implementation) = match place(ctx, f) {
        Ok(p) => p,
        Err(why) => return Some(format!("шаг WOO: {why}")),
    };
    let here = |p: &&(Proof, bool)| (p.0.1, p.0.2) == (chain, implementation) && p.1;
    let have: Vec<&str> = PROOFS.iter().filter(here).map(|p| p.0.0.label()).collect();
    if have.is_empty() {
        return Some(format!(
            "шаг WOO: записи обмена через исполнитель в сети {chain} на реализации {implementation} нет (решение 596)"
        ));
    }
    match version() {
        // Запись WOO есть, а сеть для этой версии ещё закрыта.
        Ok(Some(v)) if PROOFS.contains(&((v, chain, implementation), false)) => {
            Some(format!("шаг WOO: {} — шаг откроется вместе с ней", deploy_gate::not_accepted(v, Some(chain))))
        }
        Ok(Some(v)) if !accepted(v, chain, implementation) => Some(format!(
            "шаг WOO: запись обмена в сети {chain} есть для исполнителя {}, у кошелька {}",
            have.join(", "),
            v.label()
        )),
        Ok(_) => None,
        Err(why) => Some(why),
    }
}
