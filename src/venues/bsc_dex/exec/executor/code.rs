//! Файл: venues/bsc_dex/exec/executor/code.rs
//! Что делает: артефакты сборки исполнителя из репозитория (contracts/out/, собраны contracts/build.sh) — код создания
//! (развёртывание), код в сети (подставляется в симуляцию сухой сделки, сверяется с развёрнутым), слот владельца в
//! хранилище (из раскладки solc) и проверка хеша: SHA-256 каждого файла должен совпасть с записанным в
//! ArbExecutor.sha256 — иначе байткод не используется (кто-то поменял артефакт без пересборки).
//! Решение 272: версии исполнителя — v1 (contracts/out/v1/, только execute; развёрнутые до решения 272) и v2
//! (contracts/out/v2/, + executeNative; решение 395 — артефакты заморожены, не пересобираются). Решение 395 (t181): v3
//! (v2 + шаги UNI_V4 / INF_CL / INF_BIN пулов внутри менеджеров Uniswap V4 и PancakeSwap Infinity; с решения 441 —
//! contracts/out/v3/). Развёртывается и подставляется в симуляцию только текущая сборка contracts/out/ (решение 488 —
//! v5); код в сети сверяется со всеми пятью версиями.
//! Решение 441 (T433-F2): v4 — v3 + шаг BALANCER_V3 (contracts/ArbExecutor.sol, номер 23). Артефакты v3 заморожены в
//! contracts/out/v3/ (копия contracts/out/ на ветке t223-f2 до пересборки).
//! Решение 457: сборка v4 (шаги FLUID = 22, BALANCER_V3 = 23, LB20 = 24, EKUBO = 25; конвейер via-IR, solc 0.8.37,
//! runtime 21 775 байт) — заморожена в contracts/out/v4/ (решение 488).
//! Решение 488 (T488-01): contracts/out/ — сборка v5 (v4 + шаги AERO_BASIC = 26, BALANCER_V3_BUF = 27, CURVE_ETH = 28,
//! BASIN = 29, WOMBAT = 30, SHELL = 31; конвейер via-IR, solc 0.8.37, runs 1 + strip revert, runtime 24 542 байта, было
//! 21 775). version_of: out/v1…v4/ → V1…V4 (развёрнутые в сети), out/ → V5.
//! Решение 400 (t185): приёмка сборки на живых пулах — по классам шага из записи симуляции (live_proof.rs, live_rule.rs);
//! здесь — только SHA-256 текущего bin-runtime (runtime_sha256), к которому привязана запись.
//! Решение 584 (Б): v7 — contracts/out/v7/ (фронт + движок v6 + модуль), артефакты и привязка записи — code_v7.rs.
//! Кто вызывает: exec/executor/{deploy, deploy_gate, dry, live_proof}.rs, тесты.
//! От чего зависит: sha2, serde_json, contracts/out/*.
//! Настройки: нет.

use std::sync::OnceLock;

use alloy_primitives::{B256, Bytes, U256};
use sha2::{Digest, Sha256};

/// Код создания (hex, как пишет solc).
const BIN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/ArbExecutor.bin"
));
/// Код в сети (deployedBytecode).
const RUNTIME: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/ArbExecutor.bin-runtime"
));
/// Раскладка хранилища (storageLayout solc).
const LAYOUT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/ArbExecutor.layout.json"
));
/// Хеши артефактов и версия компилятора (первая строка «solc …»).
const SHA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/ArbExecutor.sha256"
));

/// Решение 395 (t181): код в сети версии v2 (до шагов UNI_V4 / INF_CL / INF_BIN) и его хеши — копия contracts/out/ на
/// HEAD 982e0503, не пересобираются.
const RUNTIME_V2: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/v2/ArbExecutor.bin-runtime"
));
const SHA_V2: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/v2/ArbExecutor.sha256"
));

/// Решение 441: код в сети версии v3 (до шага BALANCER_V3) и его хеши — копия contracts/out/ до пересборки v4, не
/// пересобираются.
const RUNTIME_V3: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/v3/ArbExecutor.bin-runtime"
));
const SHA_V3: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/v3/ArbExecutor.sha256"
));

/// Решение 488: код в сети версии v4 (до шагов v5) и его хеши — копия contracts/out/ до пересборки v5, не
/// пересобираются.
const RUNTIME_V4: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/v4/ArbExecutor.bin-runtime"
));
const SHA_V4: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/v4/ArbExecutor.sha256"
));

/// Решение 272: код в сети версии v1 (до executeNative) и его хеши — не пересобираются.
const RUNTIME_V1: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/v1/ArbExecutor.bin-runtime"
));
const SHA_V1: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/contracts/out/v1/ArbExecutor.sha256"
));

const SHA_V6: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v6/ArbExecutor.sha256"));
const RUNTIME_V6: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v6/ArbExecutor.bin-runtime"));
const ENGINE_V6: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v6/ArbExecutorV6Engine.bin-runtime"));

const BIN_V6: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/v6/ArbExecutor.bin"));

pub fn deploy_version(ctx: &super::super::super::ctx::Ctx) -> Result<Version, String> {
    use crate::gateway::errors::ErrorCode;
    match ctx.text("dex.executor_deploy_version") {
        Ok(v) if v == "v6" => Ok(Version::V6),
        Ok(v) if v == "v7" => Ok(Version::V7),
        Ok(v) if v == "v5" => current_version(),
        Ok(v) => Err(format!("неподдерживаемая версия исполнителя: {v}")),
        Err(e) if e.code == ErrorCode::NotConfigured => current_version(),
        Err(e) => Err(e.message),
    }
}

pub fn deploy_sha256(v: Version) -> String {
    match v {
        Version::V6 => hex::encode(Sha256::digest(BIN_V6.as_bytes())),
        Version::V7 => super::code_v7::deploy_sha256(),
        _ => creation_sha256(),
    }
}

pub fn creation_for(v: Version, wnative: alloy_primitives::Address) -> Result<Bytes, String> {
    if v == Version::V7 { return super::code_v7::creation(wnative); }
    if v != Version::V6 { return creation_with(wnative); }
    let mut bytes = checked_in(SHA_V6, "v6/ArbExecutor.bin", "ArbExecutor.bin", BIN_V6)?.to_vec();
    bytes.extend_from_slice(wnative.into_word().as_slice());
    Ok(bytes.into())
}

/// V6 shells delegate all pool calls to a fixed engine. Attest this bytecode separately.
pub fn engine_v6() -> Result<Bytes, String> {
    checked_in(SHA_V6, "v6/ArbExecutorV6Engine.bin-runtime", "ArbExecutorV6Engine.bin-runtime", ENGINE_V6)
}

pub fn engine_sha256_v6() -> Option<&'static str> {
    recorded_in(SHA_V6, "ArbExecutorV6Engine.bin-runtime")
}

fn runtime_v6() -> Result<Bytes, String> {
    checked_in(SHA_V6, "v6/ArbExecutor.bin-runtime", "ArbExecutor.bin-runtime", RUNTIME_V6)
}

/// Версия исполнителя по коду в сети (решение 272). Hash — ключ памяти pools/exec_callback.rs (версия, сигнатура).
/// Порядок (Ord) — порядок выпуска: V1 < V2 < V3 < V4 < V5; каждая следующая — надмножество предыдущей (решение 395).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Version {
    /// Только execute (contracts/out/v1/): нативный BNB монетой сделки не идёт.
    V1,
    /// execute + executeNative (contracts/out/v2/): нативный BNB монетой сделки идёт.
    V2,
    /// Решение 395 (t181): v2 + шаги UNI_V4 / INF_CL / INF_BIN пулов внутри менеджеров Uniswap V4 и PancakeSwap Infinity
    /// (решение 441 — contracts/out/v3/).
    V3,
    /// Решения 440, 441, 456: v3 + шаги FLUID = 22, BALANCER_V3 = 23, LB20 = 24, EKUBO = 25 (решение 457, via-IR;
    /// решение 488 — заморожена в contracts/out/v4/).
    V4,
    /// Решение 488 (T488-01): v4 + шаги AERO_BASIC = 26 (решение 470), BALANCER_V3_BUF = 27 (решение 474),
    /// CURVE_ETH = 28 (решение 472), BASIN = 29 (решение 485), WOMBAT = 30 (решение 484), SHELL = 31 (решение 486) —
    /// contracts/out/ — текущая сборка, её разворачивает кнопка «Развернуть исполнитель». Записи приёмки v5 на живых
    /// пулах ещё нет (T488-02): шаги в коде есть, исполняются только классы, принятые записью (решение 400).
    V5,
    /// Atomic-tip shell and route engine, both verified on chain.
    V6,
    /// Решение 584 (Б): фронт v6 + модуль нативной currency0 (ArbExecutorV7Native) + движок v6 побайтно
    /// (contracts/out/v7/, exec/executor/code_v7.rs).
    V7,
}

impl Version {
    /// Метка версии для записи кошелька и интерфейса: «v1» / «v2». Ошибок нет.
    pub fn label(self) -> &'static str {
        match self {
            Version::V1 => "v1",
            Version::V2 => "v2",
            Version::V3 => "v3",
            Version::V4 => "v4",
            Version::V5 => "v5",
            Version::V6 => "v6",
            Version::V7 => "v7",
        }
    }

    /// Есть ли executeNative (решение 272): у v2 и всех следующих (v3, v4, v5 — надмножества, решение 395). Ошибок нет.
    pub fn native(self) -> bool {
        self >= Version::V2
    }

    /// Версия по метке записи кошелька. None — метки нет (не сверена) или незнакомая. Ошибок нет.
    pub fn parse(s: &str) -> Option<Version> {
        match s {
            "v1" => Some(Version::V1),
            "v2" => Some(Version::V2),
            "v3" => Some(Version::V3),
            "v4" => Some(Version::V4),
            "v5" => Some(Version::V5),
            "v6" => Some(Version::V6),
            "v7" => Some(Version::V7),
            _ => None,
        }
    }
}

/// Версия исполнителя по коду в сети: побайтно равен коду v5 (текущая сборка contracts/out/, решение 488), v4
/// (out/v4/), v3 (out/v3/), v2 или v1 из репозитория. Принимает: код по адресу. Возвращает: Some(версия) или None —
/// код не наш. Ошибки (текст): артефакт не сверен по хешу.
pub fn version_of(have: &Bytes) -> Result<Option<Version>, String> {
    // Решение 488: замороженные v1…v4 — раньше текущей сборки (out/ — v5, с out/vN/ не совпадает); порядок проверок от
    // старших версий к текущей.
    if *have == runtime_v1()? {
        return Ok(Some(Version::V1));
    }
    if *have == runtime_v2()? {
        return Ok(Some(Version::V2));
    }
    if *have == runtime_v3()? {
        return Ok(Some(Version::V3));
    }
    if *have == runtime_v4()? {
        return Ok(Some(Version::V4));
    }
    if *have == runtime()? {
        return Ok(Some(Version::V5));
    }
    if *have == runtime_v6()? { return Ok(Some(Version::V6)); }
    if *have == super::code_v7::runtime()? { return Ok(Some(Version::V7)); }
    Ok(None)
}

/// Решение 399 / 400: записанный SHA-256 текущего bin-runtime (ArbExecutor.sha256) — запись симуляции на живых пулах
/// относится к сборке, только если её README содержит этот SHA (exec/executor/live_rule.rs). Ошибок нет (None — строки
/// нет).
pub fn runtime_sha256() -> Option<&'static str> {
    recorded("ArbExecutor.bin-runtime")
}

/// Решение 441 (ревью, п. 1): записанный SHA-256 bin-runtime данной версии — запись симуляции на живых пулах
/// (решение 400) сверяется с кодом той версии, что стоит у кошелька: v3 — contracts/out/v3/ArbExecutor.sha256,
/// v4 — contracts/out/v4/ArbExecutor.sha256 (замороженные копии), v5 — contracts/out/ArbExecutor.sha256 (текущая
/// сборка, решение 488). У v1 / v2 шагов менеджеров нет — None. Ошибок нет (None — строки нет или версия без шагов).
pub fn runtime_sha256_of(v: Version) -> Option<&'static str> {
    match v {
        Version::V1 | Version::V2 => None,
        Version::V3 => recorded_in(SHA_V3, "ArbExecutor.bin-runtime"),
        Version::V4 => recorded_in(SHA_V4, "ArbExecutor.bin-runtime"),
        Version::V5 => runtime_sha256(),
        Version::V6 => recorded_in(SHA_V6, "ArbExecutor.bin-runtime"),
        Version::V7 => super::code_v7::runtime_sha256(),
    }
}

/// Версия текущей сборки contracts/out/ (её разворачивает кнопка «Развернуть исполнитель»): совпала с out/v3/ — V3,
/// с out/v4/ — V4, иначе V5 (решение 488: сборка v5 — V5). Ошибки (текст): артефакт не сверен по хешу.
pub fn current_version() -> Result<Version, String> {
    // Байткод и хеши всех трёх сборок вшиты через include_str!, результат постоянен для этого бинаря.
    static VERSION: OnceLock<Result<Version, String>> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            let cur = runtime()?;
            Ok(if cur == runtime_v3()? {
                Version::V3
            } else if cur == runtime_v4()? {
                Version::V4
            } else {
                Version::V5
            })
        })
        .clone()
}

/// Код в сети данной версии (для поиска селекторов, pools/exec_callback.rs). Решение 488: v5 — текущая сборка
/// contracts/out/, v4 — замороженная копия contracts/out/v4/. Ошибки (текст): артефакт не сверен по хешу.
pub fn runtime_of(v: Version) -> Result<Bytes, String> {
    match v {
        Version::V1 => runtime_v1(),
        Version::V2 => runtime_v2(),
        Version::V3 => runtime_v3(),
        Version::V4 => runtime_v4(),
        Version::V5 => runtime(),
        Version::V6 => runtime_v6(),
        Version::V7 => super::code_v7::runtime(),
    }
}

/// Код в сети версии v4 (решение 488: замороженная копия). Ошибки: как checked (хеш — из contracts/out/v4/ArbExecutor.sha256).
pub fn runtime_v4() -> Result<Bytes, String> {
    checked_in(
        SHA_V4,
        "v4/ArbExecutor.bin-runtime",
        "ArbExecutor.bin-runtime",
        RUNTIME_V4,
    )
}

/// Код в сети версии v3 (решение 441: замороженная копия). Ошибки: как checked (хеш — из contracts/out/v3/ArbExecutor.sha256).
pub fn runtime_v3() -> Result<Bytes, String> {
    checked_in(
        SHA_V3,
        "v3/ArbExecutor.bin-runtime",
        "ArbExecutor.bin-runtime",
        RUNTIME_V3,
    )
}

/// Код в сети версии v2 (решение 395: замороженная копия). Ошибки: как checked (хеш — из contracts/out/v2/ArbExecutor.sha256).
pub fn runtime_v2() -> Result<Bytes, String> {
    checked_in(
        SHA_V2,
        "v2/ArbExecutor.bin-runtime",
        "ArbExecutor.bin-runtime",
        RUNTIME_V2,
    )
}

/// Код в сети версии v1 (решение 272). Ошибки: как checked (хеш — из contracts/out/v1/ArbExecutor.sha256).
pub fn runtime_v1() -> Result<Bytes, String> {
    checked_in(
        SHA_V1,
        "v1/ArbExecutor.bin-runtime",
        "ArbExecutor.bin-runtime",
        RUNTIME_V1,
    )
}

/// Версия компилятора из ArbExecutor.sha256. Ошибок нет (пусто — строки нет).
pub fn solc() -> &'static str {
    SHA.lines()
        .next()
        .and_then(|l| l.strip_prefix("solc "))
        .unwrap_or_default()
}

/// SHA-256 кода создания (hex) — показывается человеку перед развёртыванием. Ошибок нет.
pub fn creation_sha256() -> String {
    hex::encode(Sha256::digest(BIN.as_bytes()))
}

/// Записанный хеш файла из ArbExecutor.sha256. Ошибок нет (None — строки нет).
fn recorded(name: &str) -> Option<&'static str> {
    recorded_in(SHA, name)
}

/// Записанный хеш файла из данного файла хешей. Ошибок нет (None — строки нет).
pub(super) fn recorded_in(sha: &'static str, name: &str) -> Option<&'static str> {
    sha.lines()
        .filter_map(|l| l.split_once("  "))
        .find(|(_, n)| *n == name)
        .map(|(h, _)| h)
}

/// Содержимое файла после сверки хеша и разбор hex. Ошибки (текст): хеш не записан или не совпал, не hex.
fn checked(name: &str, text: &str) -> Result<Bytes, String> {
    checked_in(SHA, name, name, text)
}

/// То же по данному файлу хешей. Принимает: файл хешей, путь для текста (от contracts/out/), имя в файле хешей, текст.
pub(super) fn checked_in(sha: &'static str, path: &str, name: &str, text: &str) -> Result<Bytes, String> {
    let have = hex::encode(Sha256::digest(text.as_bytes()));
    match recorded_in(sha, name) {
        Some(want) if want == have => {}
        Some(want) => {
            return Err(format!(
                "contracts/out/{path}: SHA-256 {have} ≠ записанному {want} — пересоберите contracts/build.sh"
            ));
        }
        None => {
            let file = path
                .rsplit_once('/')
                .map_or("ArbExecutor.sha256".to_string(), |(d, _)| {
                    format!("{d}/ArbExecutor.sha256")
                });
            return Err(format!("contracts/out/{file}: нет хеша {name}"));
        }
    }
    hex::decode(text.trim())
        .map(Bytes::from)
        .map_err(|e| format!("contracts/out/{path}: не hex ({e})"))
}

/// Код создания исполнителя без аргументов конструктора (его SHA-256 видит человек). Ревью 272 (А1): конструктор v2
/// принимает адрес обёртки — полный код транзакции создания собирает creation_with. Ошибки: как checked.
pub fn creation() -> Result<Bytes, String> {
    checked("ArbExecutor.bin", BIN)
}

/// Код транзакции создания: код создания + аргумент конструктора constructor(address wnative_) в кодировке ABI (слово
/// 32 байта, адрес справа — Solidity ABI spec, «Formal Specification of the Encoding», address = uint160). Владелец —
/// развёртывающий кошелёк. Принимает: адрес обёртки (dex.native_wrapped). Ошибки: как checked.
pub fn creation_with(wnative: alloy_primitives::Address) -> Result<Bytes, String> {
    let mut v = creation()?.to_vec();
    v.extend_from_slice(B256::left_padding_from(wnative.as_slice()).as_slice());
    Ok(Bytes::from(v))
}

/// Код исполнителя в сети — текущая сборка contracts/out/ (решение 488 — v5, via-IR, runs 1 + strip revert). Ошибки: как checked.
pub fn runtime() -> Result<Bytes, String> {
    checked("ArbExecutor.bin-runtime", RUNTIME)
}

/// Слот хранилища переменной `owner` (раскладка solc; смещение в слоте должно быть 0). Ошибки (текст): раскладка не
/// сверена по хешу, не разбирается, нет `owner` или смещение не 0.
pub fn owner_slot() -> Result<B256, String> {
    slot_of("owner")
}

/// Ревью 272 (А1): слот хранилища переменной `wnative` (адрес обёртки из конструктора v2; у v1 её нет). Сухая сделка
/// подставляет его (dry.rs), сверка читает (onchain.rs). Ошибки (текст): как owner_slot.
pub fn wnative_slot() -> Result<B256, String> {
    slot_of("wnative")
}

/// Слот переменной хранилища по имени (раскладка solc v2, смещение 0). Ошибки (текст): раскладка не сверена по хешу,
/// не разбирается, нет переменной или смещение не 0.
fn slot_of(label: &str) -> Result<B256, String> {
    let have = hex::encode(Sha256::digest(LAYOUT.as_bytes()));
    if recorded("ArbExecutor.layout.json") != Some(have.as_str()) {
        return Err("contracts/out/ArbExecutor.layout.json: SHA-256 не совпал с записанным".into());
    }
    let v: serde_json::Value =
        serde_json::from_str(LAYOUT).map_err(|e| format!("раскладка хранилища: {e}"))?;
    let var = v["storage"]
        .as_array()
        .and_then(|a| a.iter().find(|s| s["label"] == label))
        .ok_or_else(|| format!("раскладка хранилища: нет переменной {label}"))?;
    if var["offset"].as_u64() != Some(0) {
        return Err(format!("раскладка хранилища: {label} не с начала слота"));
    }
    let slot: U256 = var["slot"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("раскладка хранилища: слот {label} не число"))?;
    Ok(B256::from(slot))
}
