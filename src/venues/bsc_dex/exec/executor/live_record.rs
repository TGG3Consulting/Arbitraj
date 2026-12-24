//! Файл: venues/bsc_dex/exec/executor/live_record.rs
//! Что делает: решение 461 (T457-02) — записи приёмки исполнителя на живых пулах, вшитые в сборку (include_str), по ключу
//! (версия кода, chainId сети). Кошелёк судится только записью своей версии и своей сети (live_proof.rs); записи для
//! пары нет — все классы «не проверен». Записи:
//! - v3, chainId 56 — tests/data/executor_v3_live_2026-11-17 (свой узел BSC; строки chainId в её README нет — сеть
//!   задана здесь по факту README: «WBNB (dex.native_wrapped, bsc_dex)», адреса BSC, решение 400);
//! - v4, chainId из строки README «- chainId: 42161» — tests/data/executor_v4_live_2026-11-20 (свой узел Arbitrum One,
//!   H = 526043647 — четвёртый прогон 20.11, решение 478; tools/arbitrum_record/exec_v4_live.py, решение 459); поле chain_id строк summary.json должно с ней совпасть.
//! - v5, chainId из строки README «- chainId: 42161» — tests/data/executor_v5_live_2026-11-21 (свой узел Arbitrum One,
//!   H = 526309916; tools/arbitrum_record/exec_v5_live.py — копия exec_v4_live.py под сборку v5, решение 488; docs/notes/arbitrum/
//!   v5-record-integration.md);
//! - v5, chainId 56 — tests/data/executor_v5_bsc_live_2026-11-23, BSC, H = 135328859: Uniswap V4 и Infinity CL
//!   без крючков. Остальные классы в этой сети остаются без доказательства.
//! - v5, chainId 8453 — tests/data/executor_v5_base_live_2026-11-29 (свой узел Base, H = 63809354,
//!   scripts/record_v5_chain_live.py, T488-02): вид 19 Uniswap V4 без крючка — 3 пула, вид 23 Balancer V3 — 4 пула
//!   (3 без крючка, 1 StableSurge; виды крючка static / mev — «нет пулов»). Заменила executor_v5_base_2026-11-26
//!   (публичный RPC, только вид 19; папка осталась — её читает тест tests/executor_v5_base_eth). Шаг BALANCER_V3 бот
//!   судит одним классом 23 «без крючка» для любого пула, который он берёт (entry.rs shape: не singleton → крючок 0).
//! - v5, chainId 1 — tests/data/executor_v5_ethereum_2026-11-26 (Ethereum, блок 26494988, RPC eth.drpc.org;
//!   scripts/record_v4_chain_executor.py): только Uniswap V4 без крючка (вид 19, 2 пула USDT/USDC). Вида 23 в ней нет —
//!   класс 23 в Ethereum не принят до записи scripts/record_v5_chain_live.py ethereum.
//! - v6, chainId 42161 — tests/data/executor_v6_live_2026-12-23 (публичный узел, H = 536004137, exec_v67_live.py; все
//!   симуляции повторены вторым узлом): вид 19 Uniswap V4 без крючка — 3 пула. Вид 23 Balancer V3 — «нет пулов» (на паузе или
//!   пустые): у v6 класс закрыт, хотя у v5 в этой сети принят.
//!
//! - v7, chainId 1 и 56 (решение 584, З7 / ЗИ7) — tests/data/executor_v7_{ethereum,bsc}_live_2026-12-23 (публичные узлы, один
//!   закреплённый блок, scripts/record_v7_chain_live.py; хеш блока сверяет сервер). Ethereum — 19 и 19N; Balancer V3 (23) не
//!   записан: все пулы фабрик на блоке — на паузе или пустые. BSC — 19, 20, 21 и 19N, 20N, 21N. README несёт три строки
//!   SHA-256 runtime (фронт, движок, модуль — code_v7.rs bound), иначе запись «не той сборки» и ни один класс не принят.
//! - v7, chainId 42161 (решение 585 ч. 8) — tests/data/executor_v7_arbitrum_live_2026-12-23, блок 536071923: 19 и 19N, по 3 пула;
//!   Balancer V3 (23) — «нет пулов», закрыт, хотя у v5 принят. Тест — tests/bsc_dex_executor_v7_arbitrum.rs.
//! - v7, chainId 8453 (решение 584) — tests/data/executor_v7_base_live_2026-12-23, блок 74397209: 19 и 19N, по 3 пула;
//!   Balancer V3 (23) — «нет пулов» (хранилище на паузе), закрыт, хотя у v5 принят. Тест — tests/bsc_dex_executor_v7_base.rs.
//!
//! Одна запись на пару (версия, сеть): find берёт первую подходящую — новая запись заменяет строку своей сети.
//!
//! Вердикты — правило live_rule.rs (SHA-256 bin-runtime той версии — code::runtime_sha256_of), один разбор за запуск.
//! Записи для пары нет — missing: все классы «не проверен» (текст с парой — pair).
//! Новая запись (новая версия или сеть) — новая строка SOURCES и папка tests/data в том же коммите.
//! Кто вызывает: exec/executor/live_proof.rs, тесты.
//! От чего зависит: exec/executor/{code, live_rule}.rs, serde_json.
//! Настройки: нет (факт о собранном коде и записи, решения 400, 461).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

use super::code::{self, Version};
use super::live_rule::{self, CLASSES, Verdict};

/// Вшитая запись: версия кода, каталог, тексты; chain_doc — текст со строкой «- chainId: N» (README записи или, если в
/// сыром README её нет, README_repo.md папки).
struct Source {
    version: Version,
    dir: &'static str,
    readme: &'static str,
    summary: &'static str,
    reject: &'static str,
    chain_doc: &'static str,
}

/// Источник, у которого все тексты — файлы каталога (chain_doc — его README).
macro_rules! source {
    ($version:expr, $dir:literal) => {
        Source {
            version: $version,
            dir: $dir,
            readme: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $dir, "/README.md")),
            summary: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $dir, "/summary.json")),
            reject: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $dir, "/hooks_reject.json")),
            chain_doc: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $dir, "/README.md")),
        }
    };
}

const SOURCES: [Source; 12] = [
    // Решение 584 (З7, ЗИ7): исполнитель v7, публичные узлы, один закреплённый блок (scripts/record_v7_chain_live.py).
    source!(Version::V7, "tests/data/executor_v7_ethereum_live_2026-12-23"),
    source!(Version::V7, "tests/data/executor_v7_bsc_live_2026-12-23"),
    source!(Version::V7, "tests/data/executor_v7_arbitrum_live_2026-12-23"),
    source!(Version::V7, "tests/data/executor_v7_base_live_2026-12-23"),
    Source {
        version: Version::V6,
        dir: "tests/data/executor_v6_bsc_live",
        readme: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/executor_v6_bsc_live/README.md")),
        summary: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/executor_v6_bsc_live/summary.json")),
        reject: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/executor_v6_bsc_live/hooks_reject.json")),
        chain_doc: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/executor_v6_bsc_live/README.md")),
    },
    source!(Version::V6, "tests/data/executor_v6_live_2026-12-23"),
    Source {
        version: Version::V3,
        dir: "tests/data/executor_v3_live_2026-11-17",
        readme: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v3_live_2026-11-17/README.md"
        )),
        summary: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v3_live_2026-11-17/summary.json"
        )),
        reject: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v3_live_2026-11-17/hooks_reject.json"
        )),
        chain_doc: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v3_live_2026-11-17/README_repo.md"
        )),
    },
    Source {
        version: Version::V4,
        dir: "tests/data/executor_v4_live_2026-11-20",
        readme: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v4_live_2026-11-20/README.md"
        )),
        summary: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v4_live_2026-11-20/summary.json"
        )),
        reject: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v4_live_2026-11-20/hooks_reject.json"
        )),
        chain_doc: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v4_live_2026-11-20/README.md"
        )),
    },
    Source {
        version: Version::V5,
        dir: "tests/data/executor_v5_live_2026-11-21",
        readme: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_live_2026-11-21/README.md"
        )),
        summary: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_live_2026-11-21/summary.json"
        )),
        reject: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_live_2026-11-21/hooks_reject.json"
        )),
        chain_doc: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_live_2026-11-21/README.md"
        )),
    },
    Source {
        version: Version::V5,
        dir: "tests/data/executor_v5_bsc_live_2026-11-23",
        readme: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_bsc_live_2026-11-23/README.md"
        )),
        summary: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_bsc_live_2026-11-23/summary.json"
        )),
        reject: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_bsc_live_2026-11-23/hooks_reject.json"
        )),
        chain_doc: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_bsc_live_2026-11-23/README.md"
        )),
    },
    Source {
        version: Version::V5,
        dir: "tests/data/executor_v5_base_live_2026-11-29",
        readme: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_base_live_2026-11-29/README.md"
        )),
        summary: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_base_live_2026-11-29/summary.json"
        )),
        reject: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_base_live_2026-11-29/hooks_reject.json"
        )),
        chain_doc: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_base_live_2026-11-29/README.md"
        )),
    },
    Source {
        version: Version::V5,
        dir: "tests/data/executor_v5_ethereum_2026-11-26",
        readme: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_ethereum_2026-11-26/README.md"
        )),
        summary: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_ethereum_2026-11-26/summary.json"
        )),
        reject: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_ethereum_2026-11-26/hooks_reject.json"
        )),
        chain_doc: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/executor_v5_ethereum_2026-11-26/README.md"
        )),
    },
];

/// Вердикты записи по классам (порядок live_rule::CLASSES); Err — запись не разобрана.
pub type Verdicts = Result<Vec<Verdict>, String>;

/// Разобранная запись.
pub struct Judged {
    pub version: Version,
    /// Каталог записи (для текстов).
    pub dir: &'static str,
    /// chainId сети записи; Err — сеть из записи не прочитана.
    pub chain: Result<u64, String>,
    /// Вердикты по классам (порядок live_rule::CLASSES); Err — запись не разобрана.
    pub verdicts: Verdicts,
}

/// Сеть записи по тексту chain_doc и summary.json: строка «- chainId: N» (ровно одна) и поле chain_id строк
/// summary.json (у каждой строки, где оно есть, — то же N). Принимает: текст со строкой chainId (README или
/// README_repo.md) и summary.json. Возвращает: chainId. Ошибки (текст): строки нет или их несколько, число не
/// читается, summary.json не JSON, chain_id строки другой.
pub fn chain_in(doc: &str, summary: &str) -> Result<u64, String> {
    const MARK: &str = "- chainId:";
    let found: Vec<&str> = doc
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix(MARK))
        .map(|rest| rest.split_whitespace().next().unwrap_or_default())
        .collect();
    let [one] = found.as_slice() else {
        return Err(format!(
            "в README записи (или README_repo.md) строк «{MARK} N» {} — нужна ровно одна",
            found.len()
        ));
    };
    let chain: u64 = one.parse().map_err(|e| format!("chainId «{one}»: {e}"))?;
    let rows: Vec<Value> =
        serde_json::from_str(summary).map_err(|e| format!("summary.json: {e}"))?;
    for r in &rows {
        let c = &r["chain_id"];
        if !c.is_null() && c.as_u64() != Some(chain) {
            return Err(format!(
                "summary.json: chain_id строки {c} ≠ chainId записи {chain}"
            ));
        }
    }
    Ok(chain)
}

/// Все вшитые записи, разобранные один раз за запуск. Ошибок нет (ошибки — в полях записи).
pub fn all() -> &'static [Judged] {
    static ALL: OnceLock<Vec<Judged>> = OnceLock::new();
    ALL.get_or_init(|| {
        SOURCES
            .iter()
            .map(|s| {
                let chain = chain_in(s.chain_doc, s.summary);
                let verdicts = match &chain {
                    Err(e) => Err(format!("сеть записи не прочитана — {e}")),
                    Ok(_) if s.version == Version::V6 && !code::engine_sha256_v6().is_some_and(|expected| {
                        let mut matches = s.readme.lines().filter_map(|line| line.split_once("SHA-256 runtime: ")).map(|(_, tail)| tail.split('.').next());
                        matches.next() == Some(Some(expected)) && matches.next().is_none()
                    }) => Err("SHA-256 движка V6 отличается от записи приёмки".into()),
                    // Решение 584 (Б4): запись v7 — три строки SHA (фронт, движок, модуль) этой сборки (code_v7.rs bound).
                    Ok(_) if s.version == Version::V7 && !super::code_v7::bound(s.readme) => {
                        Err("SHA-256 фронта, движка или модуля v7 отличается от записи приёмки".into())
                    }
                    Ok(_) => live_rule::judge(
                        s.readme,
                        s.summary,
                        s.reject,
                        code::runtime_sha256_of(s.version),
                    ),
                };
                Judged {
                    version: s.version,
                    dir: s.dir,
                    chain,
                    verdicts,
                }
            })
            .collect()
    })
}

/// Запись для пары (версия, сеть). Принимает: версию кода, chainId сети кошелька (None — сеть площадки не задана).
/// Возвращает: запись или None — записи для пары нет. Ошибок нет.
pub fn find(v: Version, chain: Option<u64>) -> Option<&'static Judged> {
    let c = chain?;
    all()
        .iter()
        .find(|j| j.version == v && j.chain.as_ref().ok() == Some(&c))
}

/// Запись этой версии, чья сеть не прочитана (её ошибка видна вместо «записи нет»). Ошибок нет.
pub fn broken(v: Version) -> Option<&'static Judged> {
    all().iter().find(|j| j.version == v && j.chain.is_err())
}

/// Имя пары для текстов: «v4 в сети chainId 42161» (сеть не задана — «в сети, где dex.evm_chain_id не задана»).
/// Ошибок нет.
pub fn pair(v: Version, chain: Option<u64>) -> String {
    match chain {
        Some(c) => format!("{} в сети chainId {c}", v.label()),
        None => format!("{} в сети, где dex.evm_chain_id не задана", v.label()),
    }
}

/// «Не проверен» по всем классам для пары без записи — один список на пару за запуск (пар — единицы: версии × сети
/// площадок). Ошибок нет.
pub fn missing(v: Version, chain: Option<u64>) -> &'static Verdicts {
    type Cache = HashMap<(Version, Option<u64>), &'static Verdicts>;
    static SEEN: Mutex<Option<Cache>> = Mutex::new(None);
    let mut g = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    let cache = g.get_or_insert_with(HashMap::new);
    if let Some(&r) = cache.get(&(v, chain)) {
        return r;
    }
    let why = format!(
        "записи приёмки для версии {} нет — не проверен",
        pair(v, chain)
    );
    let list: Vec<Verdict> = CLASSES
        .iter()
        .map(|c| Verdict {
            class: *c,
            pools: 0,
            proven: 0,
            accepted: false,
            why: why.clone(),
        })
        .collect();
    let r: &'static Verdicts = Box::leak(Box::new(Ok(list)));
    cache.insert((v, chain), r);
    r
}
