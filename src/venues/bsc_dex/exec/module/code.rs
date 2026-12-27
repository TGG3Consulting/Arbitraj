//! Файл: venues/bsc_dex/exec/module/code.rs
//! Что делает: решение 610 — сборки модулей рынка из репозитория (contracts/out/newfam/*.json, contracts/build-hanji.mjs;
//! CI newfam-modules собирает заново и сравнивает) и список видов DEX, чей модуль размещает бот. Файл сборки сверяется по
//! contracts/out/newfam/modules.sha256: не совпал — байткода нет. Ожидаемый код в сети — runtime сборки, в котором на
//! места immutable (immutableReferences) подставлены аргументы конструктора.
//! Кто вызывает: exec/module/{args, deploy}.rs. От чего зависит: sha2, contracts/out/newfam. Настройки: нет.

use std::collections::BTreeMap;

use alloy_primitives::{B256, Bytes, hex, keccak256};
use serde::Deserialize;
use sha2::{Digest, Sha256};

macro_rules! built {
    ($name:literal) => {
        ($name, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/newfam/", $name, ".json")))
    };
}

const FILES: &[(&str, &str)] = &[
    built!("NablaModule"),
    built!("BrownFiModule"),
    built!("CloberV1Module"),
    built!("LighterV1Module"),
    built!("MangroveModule"),
    built!("O1NativeAdapter"),
    built!("EtherVistaAdapter"),
    built!("RingAdapter"),
];
const SHA: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/contracts/out/newfam/modules.sha256"));

/// Откуда аргумент конструктора: настройка DEX, настройка площадки, n-й крючок dex.launch_roles, свойство вида, адрес кошелька,
/// который размещает модуль (решение 704: владелец запаса ETH).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Dex(&'static str),
    Venue(&'static str),
    Hook(usize),
    Kind(bool),
    Wallet,
}

/// Модуль вида: контракт и аргументы конструктора по порядку (имя immutable контракта, откуда значение).
pub struct Spec {
    pub kind: &'static str,
    pub module: &'static str,
    pub args: &'static [(&'static str, Source)],
    /// Решение 704: immutable, которые конструктор читает сам (не его аргументы), — для ожидаемого кода в сети.
    pub fixed: &'static [(&'static str, Source)],
    /// Решения 704, 705: вид DEX до размещения (она торгует и без модуля, но без шага исполнителя). После записи модуля
    /// dex.kind становится `kind`.
    pub before: Option<&'static str>,
    /// Решение 705: у вида до размещения dex.router — официальный роутер; он переходит в эту настройку, dex.router — модуль.
    pub official: Option<&'static str>,
}

/// Поля, которых нет у большинства видов.
const PLAIN: Spec = Spec { kind: "", module: "", args: &[], fixed: &[], before: None, official: None };

const FACTORY: Source = Source::Dex("dex.factory");

/// Виды DEX, чей модуль размещает бот.
pub const SPECS: &[Spec] = &[
    Spec { kind: "nabla_module", module: "NablaModule", args: &[("portal", FACTORY)], ..PLAIN },
    Spec { kind: "brownfi_v2_module", module: "BrownFiModule", args: &[("factory", FACTORY), ("v3", Source::Kind(false))], ..PLAIN },
    Spec { kind: "brownfi_v3_module", module: "BrownFiModule", args: &[("factory", FACTORY), ("v3", Source::Kind(true))], ..PLAIN },
    Spec { kind: "clober_v1_module", module: "CloberV1Module", args: &[("factory", FACTORY)], ..PLAIN },
    Spec { kind: "lighter_v1_module", module: "LighterV1Module", args: &[("factory", FACTORY), ("router", Source::Dex("dex.quoter"))], ..PLAIN },
    Spec { kind: "mangrove_module", module: "MangroveModule", args: &[("mangrove", FACTORY)], ..PLAIN },
    Spec {
        kind: "launch_o1_wrapped",
        module: "O1NativeAdapter",
        args: &[
            ("manager", Source::Dex("dex.pool_manager")),
            ("wrapped", Source::Venue("dex.native_wrapped")),
            ("currentHook", Source::Hook(0)),
            ("legacyHookA", Source::Hook(1)),
            ("legacyHookB", Source::Hook(2)),
        ],
        ..PLAIN
    },
    // Решение 704: владелец запаса ETH — кошелёк, который размещает модуль (contracts/EtherVistaAdapter.sol).
    Spec {
        kind: "ethervista_v5",
        module: "EtherVistaAdapter",
        args: &[("router", Source::Dex("dex.quoter")), ("owner", Source::Wallet)],
        fixed: &[("factory", FACTORY), ("weth", Source::Venue("dex.native_wrapped"))],
        before: Some("ethervista_native"),
        ..PLAIN
    },
    Spec {
        kind: "ring_few_v5",
        module: "RingAdapter",
        args: &[("factory", FACTORY), ("few", Source::Dex("dex.few_factory"))],
        before: Some("ring_few_v2"),
        official: Some("dex.quoter"),
        ..PLAIN
    },
];

/// Модуль вида `kind` (или вида до размещения). None — у вида модуля в списке нет. Ошибок нет.
pub fn spec(kind: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.kind == kind || s.before == Some(kind))
}

/// Место immutable в коде.
#[derive(Deserialize)]
struct Place {
    start: usize,
    length: usize,
}

/// Файл сборки contracts/build-hanji.mjs.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Built {
    pub solc: String,
    creation: String,
    runtime: String,
    immutable_names: BTreeMap<String, String>,
    immutable_references: BTreeMap<String, Vec<Place>>,
}

/// Сборка модуля после сверки SHA-256 файла. Ошибки (текст): файла нет в списке, хеш не совпал, не по формату.
pub fn built(module: &str) -> Result<Built, String> {
    let file = format!("{module}.json");
    let (_, text) = FILES.iter().find(|(n, _)| *n == module).ok_or_else(|| format!("сборки {file} нет в программе"))?;
    let have = hex::encode(Sha256::digest(text.as_bytes()));
    let want = SHA.lines().filter_map(|l| l.split_once("  ")).find(|(_, n)| *n == file).map(|(h, _)| h);
    if want != Some(have.as_str()) {
        return Err(format!("contracts/out/newfam/{file}: SHA-256 {have} не тот, что в modules.sha256"));
    }
    serde_json::from_str(text).map_err(|e| format!("contracts/out/newfam/{file}: {e}"))
}

impl Built {
    /// Данные транзакции создания: код создания и слова аргументов (ABI: каждый аргумент — 32 байта). Ошибки: не hex.
    pub fn creation(&self, args: &[(&str, B256)]) -> Result<Bytes, String> {
        let mut out = hex::decode(&self.creation).map_err(|e| format!("код создания: {e}"))?;
        for (_, word) in args {
            out.extend_from_slice(word.as_slice());
        }
        Ok(out.into())
    }

    /// Код, который должен оказаться в сети: на места immutable подставлены аргументы. Ошибки: не hex; immutable без
    /// аргумента или без места в коде.
    pub fn runtime(&self, args: &[(&str, B256)]) -> Result<Bytes, String> {
        let mut out = hex::decode(&self.runtime).map_err(|e| format!("код в сети: {e}"))?;
        for (id, places) in &self.immutable_references {
            let name = self.immutable_names.get(id).ok_or_else(|| format!("immutable {id} без имени"))?;
            let (_, word) = args.iter().find(|(n, _)| n == name).ok_or_else(|| format!("immutable {name} без аргумента"))?;
            for p in places {
                let slot = out.get_mut(p.start..p.start + p.length).filter(|s| s.len() == 32);
                slot.ok_or_else(|| format!("immutable {name}: место {} вне кода", p.start))?.copy_from_slice(word.as_slice());
            }
        }
        if self.immutable_references.len() != args.len() {
            return Err(format!("аргументов {}, а immutable в коде {}", args.len(), self.immutable_references.len()));
        }
        Ok(out.into())
    }

    /// keccak256 кода в сети. Ошибки: как runtime.
    pub fn runtime_hash(&self, args: &[(&str, B256)]) -> Result<B256, String> {
        self.runtime(args).map(keccak256)
    }
}
