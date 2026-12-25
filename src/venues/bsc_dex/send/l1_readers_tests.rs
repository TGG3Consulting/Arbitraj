//! Файл: venues/bsc_dex/send/l1_readers_tests.rs
//! Что проверяет: решение 585 — пять настроек catalog::send::L1_UNUSED у dex.gas_mode = eip1559_l1 не обязательны:
//! 1. optional и SendCfg::read — необязательны ровно они и только у eip1559_l1;
//! 2. сторож мест чтения (П2): в src и ui/src (.rs, .js, .svelte) для каждого файла сверяются два числа — сколько раз
//!    в нём стоит полное имя настройки в кавычках и сколько раз хвост имени (max_wait_blocks …) или сам список
//!    L1_UNUSED / l1_unused встречается иначе (тексты, поля, константы). Новое место, в том числе в известном файле, —
//!    падение: проверить его у eip1559_l1 и поправить KNOWN. Строки-комментарии «//» не считаются;
//! 3. имя настройки «send.…» не собирается из частей: кавычка + «send.» с «{», «$» или обрывом на точке либо «_».
//!
//! Чего текстовый сторож НЕ ловит: замену одного чтения другим при том же числе; имя, собранное из частей без «send.» и
//! без целого хвоста («cancel_max_» + «gas_gwei»); имя, пришедшее данными (цикл по каталогу, запрос API); чтение поля
//! уже прочитанного SendCfg под другим именем (max_wait, bump_pct). Тестовые файлы исключены только по точным путям TESTS.
//!
//! Кто вызывает: cargo test (модуль tests в cancel_cfg.rs). От чего зависит: исходники src и ui/src. Моков нет.

use super::*;
use crate::gateway::errors::GatewayError;
use crate::settings::catalog::send::L1_UNUSED;
use std::path::{Path, PathBuf};

/// Известные места: файл, число полных имён в кавычках, число прочих упоминаний. Почему у eip1559_l1 безопасно:
/// tx.rs — SendCfg::read через optional; cancel_cfg.rs — ladder_cfg у eip1559_l1 сразу None; day_reserve_math.rs — потолок
/// у сети без отмен не читается (cancels), надбавка в отмену не входит; resubscribe_wallets.rs — повтор только
/// legacy-отмены (первый байт RLP ≥ 0xc0); track.rs, track_step.rs, result.rs — тексты и поле SendCfg; остальное — каталог,
/// список L1_UNUSED для интерфейса и подписи.
const KNOWN: [(&str, usize, usize); 13] = [
    ("src/api/settings.rs", 0, 2),
    ("src/core/day_reserve_math.rs", 2, 1),
    ("src/settings/catalog/send.rs", 10, 9),
    ("src/venues/bsc_dex/exec/result.rs", 0, 1),
    ("src/venues/bsc_dex/resubscribe_wallets.rs", 2, 0),
    ("src/venues/bsc_dex/send/cancel_cfg.rs", 2, 0),
    ("src/venues/bsc_dex/send/track.rs", 0, 4),
    ("src/venues/bsc_dex/send/track_step.rs", 0, 6),
    ("src/venues/bsc_dex/send/tx.rs", 7, 6),
    ("ui/src/components/SettingCard.svelte", 0, 1),
    ("ui/src/components/WalletQueue.svelte", 0, 2),
    ("ui/src/lib/settings.svelte.js", 0, 2),
    ("ui/src/lib/settingsGroups.js", 0, 2),
];

/// Тестовые файлы с этими именами (модули под cfg(test)).
const TESTS: [&str; 4] = [
    "src/core/dexdex_core_tests.rs",
    "src/venues/bsc_dex/exec/variant_send_replay_tests.rs",
    "src/venues/bsc_dex/send/l1_readers_tests.rs",
    "src/venues/bsc_dex/send/ladder_tests.rs",
];

fn err(code: ErrorCode) -> GatewayResult<u64> {
    Err(GatewayError::new(code, None, "x"))
}

/// У eip1559_l1 «не задана» — значение «не используется»; у других сетей и при неверном значении — отказ, как раньше.
#[test]
fn only_missing_and_only_l1() {
    assert_eq!(optional(true, err(ErrorCode::NotConfigured), 0).unwrap(), 0);
    assert!(optional(false, err(ErrorCode::NotConfigured), 0).is_err());
    assert!(optional(true, err(ErrorCode::BadResponse), 0).is_err());
    assert_eq!(optional(true, Ok(7u64), 0).unwrap(), 7);
    assert_eq!(optional(false, Ok(7u64), 0).unwrap(), 7);
}

/// Необязательны ровно настройки списка L1_UNUSED: SendCfg::read читает их только через optional.
#[test]
fn send_cfg_reads_exactly_the_list() {
    // Только тело SendCfg::read: ladder_cfg этого файла читает надбавку и число отмен только у legacy.
    let all = include_str!("tx.rs");
    let start = all
        .find("pub fn read(ctx: &Ctx) -> GatewayResult<Self>")
        .unwrap();
    let end = start + all[start..].find("\n}\n").unwrap();
    let src = &all[start..end];
    for name in L1_UNUSED {
        let lazy = format!("int(\"{name}\")");
        let lazy_dec = format!("dec(\"{name}\")");
        assert!(
            src.contains(&lazy) || src.contains(&lazy_dec),
            "{name}: не через optional"
        );
        assert!(!src.contains(&format!("ctx.int(\"{name}\")")), "{name}");
        assert!(!src.contains(&format!("ctx.dec(\"{name}\")")), "{name}");
    }
}

/// Все файлы кода папки. Паника — папка не читается.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, out);
        } else if p
            .extension()
            .is_some_and(|x| x == "rs" || x == "js" || x == "svelte")
        {
            out.push(p);
        }
    }
}

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Сколько раз слово стоит отдельно (не часть более длинного имени).
fn words(code: &str, word: &str) -> usize {
    code.match_indices(word)
        .filter(|(i, _)| {
            !code[..*i].ends_with(word_char) && !code[i + word.len()..].starts_with(word_char)
        })
        .count()
}

/// Числа файла: полные имена в кавычках и прочие упоминания хвостов и списка.
fn counts(code: &str) -> (usize, usize) {
    let full = |n: &&str| -> usize {
        let quoted = |q: char| code.matches(&format!("{q}{n}{q}")).count();
        ['"', '\'', '`'].map(quoted).iter().sum()
    };
    let reads: usize = L1_UNUSED.iter().map(full).sum();
    let tails = L1_UNUSED.iter().map(|n| n.trim_start_matches("send."));
    let all: usize = tails
        .chain(["L1_UNUSED", "l1_unused"])
        .map(|w| words(code, w))
        .sum();
    (reads, all - reads)
}

/// Собирается ли в коде имя «send.…» из частей (шапка, п. 3).
fn glued(code: &str) -> bool {
    ['"', '\'', '`'].iter().any(|q| {
        code.split(&format!("{q}send.")).skip(1).any(|rest| {
            let part = rest.trim_start_matches(word_char);
            let name = &rest[..rest.len() - part.len()];
            let open = name.is_empty() || name.ends_with('_');
            part.starts_with(['{', '$']) || (open && part.starts_with(['"', '\'', '`']))
        })
    })
}

#[test]
fn every_reader_is_known() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    walk(&root.join("src"), &mut files);
    walk(&root.join("ui/src"), &mut files);
    let mut found = Vec::new();
    for f in files {
        let rel = f.strip_prefix(root).unwrap().to_string_lossy();
        let rel = rel.replace('\\', "/");
        if TESTS.contains(&rel.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        let code: Vec<&str> = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        let code = code.join("\n");
        assert!(
            !glued(&code),
            "{rel}: имя настройки send.… собрано из частей"
        );
        let (reads, other) = counts(&code);
        if reads + other > 0 {
            found.push((rel, reads, other));
        }
    }
    found.sort();
    let want: Vec<_> = KNOWN.map(|(f, r, o)| (f.to_string(), r, o)).into();
    assert_eq!(found, want, "места чтения настроек L1_UNUSED");
}

/// Сторож видит то, что прежний пропускал: второе чтение, хвост без «send.», собранное имя.
#[test]
fn guard_sees_added_and_assembled_reads() {
    let one = "ctx.int(\"send.max_wait_blocks\")";
    assert_eq!(counts(one), (1, 0));
    assert_eq!(counts(&format!("{one}; {one}")), (2, 0));
    assert_eq!(counts("let n = \"max_wait_blocks\";"), (0, 1));
    assert_eq!(counts("let max_wait_blocks_seen = 1;"), (0, 0));
    for bad in [
        "f(\"send.{n}\")",
        "`send.${n}`",
        "'send.' + n",
        "\"send.cancel_\" + n",
    ] {
        assert!(glued(bad), "{bad}");
    }
    assert!(glued("\"send.cancel_max_{}\""));
    assert!(!glued(one));
}
