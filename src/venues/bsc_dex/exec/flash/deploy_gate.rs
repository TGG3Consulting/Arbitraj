//! Файл: venues/bsc_dex/exec/flash/deploy_gate.rs
//! Что делает: решение 566 (проект 14.3; review-1 небл.: «flash_sim для Aave/Morpho обязателен до первой отправки») —
//! запрет развёртывания заёмщика FlashCycle в сети, пока запись живой симуляции flash_v1_<сеть>_live_<дата>
//! (tests/data/…/summary.json, коллектор tools/flash_record/flash_sim.py через scripts/record_flash_sim.py: eth_simulateV1
//! вызова flash с подменой кода заёмщика и исполнителя на живом блоке, по каждому кредитору настройки) для ЭТОГО кода
//! заёмщика (SHA-256 FlashCycle.bin-runtime), этой сети (chainId) и этой версии исполнителя внутри (решение 579, этап 4:
//! executor_version записи = dex.executor_deploy_version / версия сверенного заёмщика) не приняла ни одного кредитора:
//! принят = симуляция без отката, событие CycleDone заёмщика, у кошелька прирост базы ≥ minProfit (И1, И3, И7). Правило
//! шага исполнителя — его собственная приёмка (exec/executor/deploy_gate.rs), здесь не повторяется. Обходной настройки
//! нет: запрет снимает только запись. Записи — exec/flash/records.rs (строка «каталог + SHA-256 summary.json», хеш
//! сверяется); записи с несошедшимся хешем не действуют и названы в причине.
//! Кто вызывает: exec/flash/deploy.rs (quote — warning, deploy — отказ первым), exec/cycle_flash.rs (lender_proven),
//! venue_lenders.rs (lender_note — строка «Проверить подключение» кредиторов), тесты.
//! От чего зависит: exec/flash/{code, records}.rs, exec/executor/{code, live_proof}.rs (chain_of), serde_json.
//! Настройки: dex.executor_deploy_version (читается через exec/executor/code.rs deploy_version, не заводится).

use serde::Deserialize;

use super::super::super::ctx::Ctx;
use super::super::executor::code::{self as exec_code, Version};
use super::super::executor::live_proof;
use super::{code, exec_set, records};

/// Сводка записи (summary.json коллектора tools/flash_record/flash_sim.py).
#[derive(Debug, Deserialize)]
pub struct Summary {
    pub chain_id: u64,
    pub flash_runtime_sha256: String,
    pub block: u64,
    /// Версия исполнителя внутри заёмщика в симуляции (--version коллектора: v5 / v6).
    #[serde(default)]
    pub executor_version: Option<String>,
    /// SHA-256 кодов исполнителя в симуляции [фронт, доп. коды] (flash_versions.py; сверка — exec_set.rs).
    #[serde(default)]
    pub executor_runtime_sha256: Vec<String>,
    pub cases: Vec<Case>,
}

impl Summary {
    /// Что делает: запись про эту сеть, этот код заёмщика, эту версию и этот код исполнителя. Ошибок нет.
    fn fits(&self, chain: u64, sha: &str, v: Version) -> bool {
        self.chain_id == chain
            && self.flash_runtime_sha256.eq_ignore_ascii_case(sha)
            && self.executor_version.as_deref().and_then(Version::parse) == Some(v)
            && exec_set::matches(v, &self.executor_runtime_sha256)
    }
}

/// Что делает: разобранные записи пары (сеть, код, версия). Ошибок нет: не разобралась — пропуск.
fn mine(texts: &[&str], chain: u64, sha: &str, v: Version) -> Vec<Summary> {
    texts.iter().filter_map(|t| serde_json::from_str::<Summary>(t).ok()).filter(|s| s.fits(chain, sha, v)).collect()
}

/// Один кредитор в записи.
#[derive(Debug, Deserialize)]
pub struct Case {
    /// «вид адрес», как в dex_dex.lenders.
    pub lender: String,
    /// Симуляция без отката.
    pub ok: bool,
    /// Событие CycleDone заёмщика есть.
    pub cycle_done: bool,
    /// Прирост базы у кошелька ≥ minProfit (И7).
    pub profit_ok: bool,
    /// Причина отката (если был).
    #[serde(default)]
    pub why: Option<String>,
}

impl Case {
    /// Что делает: кредитор принят записью (см. шапку). Ошибок нет.
    pub fn accepted(&self) -> bool {
        self.ok && self.cycle_done && self.profit_ok
    }
}

/// Что делает: причина запрета для данных записей (проверяемо тестом). Принимает: записи (текст JSON), сеть, SHA-256
/// кода заёмщика, версию исполнителя внутри. Возвращает: None — разрешено; Some — причина. Ошибок нет.
pub fn refusal_for(records: &[&str], chain: Option<u64>, sha: Option<&str>, v: Option<Version>) -> Option<String> {
    let (Some(chain), Some(sha), Some(v)) = (chain, sha, v) else {
        return Some(
            "развёртывание заёмщика запрещено: не известны сеть (dex.evm_chain_id), хеш кода заёмщика или версия \
             исполнителя (dex.executor_deploy_version)"
                .into(),
        );
    };
    let mine = mine(records, chain, sha, v);
    if mine.iter().any(|s| s.cases.iter().any(Case::accepted)) {
        return None;
    }
    let tried: Vec<String> = mine
        .iter()
        .flat_map(|s| s.cases.iter().map(move |c| format!("{} (блок {}): {}", c.lender, s.block, c.why.as_deref().unwrap_or("не принят"))))
        .collect();
    Some(format!(
        "развёртывание заёмщика FlashCycle запрещено: запись живой симуляции flash_v1 сети {chain} для кода {} и исполнителя \
         {} не приняла ни одного кредитора{} — нужна запись с сервера (scripts/record_flash_sim.py, все строки \
         dex_dex.lenders, включая Aave и Morpho). Обходной настройки нет",
        &sha[..sha.len().min(12)],
        v.label(),
        if tried.is_empty() { " (записи нет)".to_string() } else { format!(": {}", tried.join("; ")) }
    ))
}

/// Что делает: причина запрета для сети окружения и версии dex.executor_deploy_version (+ записи с несошедшимся хешем).
/// None — разрешено. Ошибок нет.
pub fn for_ctx(ctx: &Ctx) -> Option<String> {
    let v = exec_code::deploy_version(ctx).ok();
    let why = refusal_for(&records::texts(), live_proof::chain_of(ctx), code::runtime_sha256(), v)?;
    let broken = records::broken();
    Some(if broken.is_empty() { why } else { format!("{why}; {}", broken.join("; ")) })
}

/// Что делает: принят ли кредитор записями для (сеть, код, версия). Принимает: записи, сеть, код, версию, подпись
/// «вид адрес». Ошибок нет.
pub fn proven_in(texts: &[&str], chain: u64, sha: &str, v: Version, lender: &str) -> bool {
    mine(texts, chain, sha, v).iter().any(|s| s.cases.iter().any(|c| c.accepted() && c.lender.eq_ignore_ascii_case(lender)))
}

/// Что делает: принят ли кредитор записью сети окружения для версии version() (проба S6 перед первой отправкой займа у
/// этого кредитора — обязательна, review-1). Принимает: окружение, подпись «вид адрес». Ошибок нет: версия не
/// известна (заёмщик не сверен) — нет.
pub fn lender_proven(ctx: &Ctx, lender: &str) -> bool {
    let (Some(chain), Some(sha), Some(v)) = (live_proof::chain_of(ctx), code::runtime_sha256(), version(ctx)) else { return false };
    proven_in(&records::texts(), chain, sha, v, lender)
}

/// Что делает: М2 критики — одна версия для сделки и экрана: заёмщик кошелька окружения есть — версия его сверенного
/// исполнителя (не сверен — None); заёмщика нет — dex.executor_deploy_version. Ошибок нет.
fn version(ctx: &Ctx) -> Option<Version> {
    match ctx.borrower() {
        Some(b) => b.2,
        None => exec_code::deploy_version(ctx).ok(),
    }
}

/// Что делает: строка «Проверить подключение» кредиторов (venue_lenders.rs) — принят ли кредитор записью сети для той же
/// версии, что у сделки (version(), М2): сделки займа идут только у принятых. Принимает: окружение, подпись. Ошибок нет.
pub fn lender_note(ctx: &Ctx, lender: &str) -> String {
    match (live_proof::chain_of(ctx), code::runtime_sha256(), version(ctx)) {
        (Some(c), Some(s), Some(v)) if proven_in(&records::texts(), c, s, v, lender) => {
            "; запись живой симуляции: принят — займы у него идут".into()
        }
        _ => "; запись живой симуляции: не принят или записи нет — займов у него нет (scripts/record_flash_sim.py)".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 14.3: без записи — запрет; запись другой сети, другого кода или другой версии исполнителя — запрет; принят хотя
    /// бы один кредитор — пропуск (решение 579, этап 4: версия исполнителя внутри — часть ключа записи).
    #[test]
    fn gate_by_record() {
        let sha = "ab".repeat(32);
        let v5 = Some(Version::V5);
        assert!(refusal_for(&[], Some(56), Some(&sha), v5).is_some_and(|w| w.contains("записи нет")));
        let set = |v: Version| serde_json::to_string(&exec_set::runtime_set(v).unwrap()).unwrap();
        let rec = |chain: u64, ok: bool, ver: &str, codes: String| {
            format!(
                r#"{{"chain_id":{chain},"flash_runtime_sha256":"{sha}","block":1,"executor_version":"{ver}","executor_runtime_sha256":{codes},"cases":[{{"lender":"aave_v3 0x01","ok":{ok},"cycle_done":{ok},"profit_ok":{ok},"why":"откат"}}]}}"#
            )
        };
        let (s5, s6) = (set(Version::V5), set(Version::V6));
        let (good, bad, other) = (rec(56, true, "v5", s5.clone()), rec(56, false, "v5", s5.clone()), rec(1, true, "v5", s5));
        let (v6, alien) = (rec(56, true, "v6", s6.clone()), rec(56, true, "v5", s6));
        assert!(refusal_for(&[&alien], Some(56), Some(&sha), v5).is_some(), "код исполнителя не тот — запрет");
        assert!(refusal_for(&[&v6], Some(56), Some(&sha), Some(Version::V6)).is_none());
        assert!(refusal_for(&[&good], Some(56), Some(&sha), v5).is_none());
        assert!(refusal_for(&[&bad], Some(56), Some(&sha), v5).is_some_and(|w| w.contains("откат")));
        assert!(refusal_for(&[&other], Some(56), Some(&sha), v5).is_some());
        assert!(refusal_for(&[&v6], Some(56), Some(&sha), v5).is_some());
        assert!(refusal_for(&[&good], Some(56), Some(&"cd".repeat(32)), v5).is_some());
        assert!(refusal_for(&[&good], None, Some(&sha), v5).is_some());
        assert!(refusal_for(&[&good], Some(56), Some(&sha), None).is_some());
        assert!(proven_in(&[&good], 56, &sha, Version::V5, "AAVE_V3 0x01"));
        assert!(!proven_in(&[&good], 56, &sha, Version::V6, "aave_v3 0x01"));
        // Ethereum (chainId 1): исполнитель внутри заёмщика — v5 (запись executor_v5_ethereum_2026-11-26 принимает
        // класс); v6 в сети 1 записи приёмки нет — ворота исполнителя закрывают заёмщик с v6 (памятка, п. 3).
        use super::super::super::executor::deploy_gate as exec_gate;
        assert!(exec_gate::refusal_at(Some(1)).is_none(), "{:?}", exec_gate::refusal_at(Some(1)));
        assert!(exec_gate::refusal_for(Version::V6, Some(1), live_proof::verdicts_of(Version::V6, Some(1))).is_some());
        // Вшитые записи: сеть закрыта ровно тогда, когда ни одна действующая запись (сеть, код, версия) не приняла
        // кредитора.
        for chain in [1u64, 56, 8453, 42161] {
            for v in [Version::V5, Version::V6] {
                let open = mine(&records::texts(), chain, code::runtime_sha256().unwrap(), v)
                    .iter()
                    .any(|s| s.cases.iter().any(Case::accepted));
                assert_eq!(refusal_for(&records::texts(), Some(chain), code::runtime_sha256(), Some(v)).is_none(), open);
            }
        }
    }
}
