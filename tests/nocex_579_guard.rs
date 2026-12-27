//! Файл: tests/nocex_579_guard.rs
//! Что делает: решение 579, сторож Т8 (проект nocex/design.md §6; суд 11:50 Б2, Р3-Н4) — живой BSC с биржами при живом
//! рынке не меняется: тексты тел функций и целые файлы списка tests/data/nocex_579/live_bsc_fn_sha256.txt — байт в байт
//! как в коде 2eb9826af (хэши посчитаны по тексту из git этого коммита). Строка списка: «sha256 файл имя#k» — тело k-й
//! функции `fn имя` файла (от `{` до парной `}`), или «sha256 файл *» — файл целиком. Имя может стать новым при выносе
//! тела (Р3-Н4) — тогда меняется только имя в строке, хэш тот же.
//! Сторож охраняет живой BSC от изменений решения 579. Исключение — только правка другого ПРИНЯТОГО решения: в строке новый
//! хэш, после «#» — прежний хэш из 2eb9826af, номер решения и что изменилось (релиз 1223: три строки хвостов — решения 270
//! п. 1 и 282 п. 1; четыре функции venue.rs — вызовы ext_source решения 585 ч. 4, у trade_logs ещё решение 627; pools/market.rs — и решение 694, запуск круга спящих; остальные 30 — как в 2eb9826af).
//! Список: resubscribe.rs subscribe_locked, stop, watch; resubscribe_rule.rs rebuild_on; resubscribe_wallets.rs и pools/market.rs целиком;
//! parts.rs pools, quoting, env; wallet/balances.rs all, single; venue.rs balance, balances, quote*, trade, withdraw*,
//! resolve_trade, resolve_withdraw, trade_logs, dex_executor_* (с этапа 2 — дословно в venue_executor.rs
//! executor_quote_market, executor_deploy_market; с этапа 4 — executor_classes_market), dex_cycles; universe_link.rs cex_configured, live,
//! cycle_quoting; quote/rate.rs from_usdt; tokens.rs usdt; quote/usd_path.rs to_anchor; core/subscribe.rs и
//! core/sub_state.rs целиком.
//! Кто вызывает: cargo test.
//! От чего зависит: файлы проекта, sha2, hex. Моков нет.

use sha2::{Digest, Sha256};

/// Путь от корня проекта. Ошибок нет.
fn root(rel: &str) -> String {
    format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"))
}

/// Тела функций `fn name` файла по порядку: от первой `{` после имени до парной `}`. Ошибок нет.
fn bodies<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    let pat = format!("fn {name}");
    let mut out = Vec::new();
    for (i, _) in text.match_indices(&pat) {
        let after = &text[i + pat.len()..];
        let head = i == 0 || matches!(text.as_bytes()[i - 1], b' ' | b'\t' | b'\n' | b'\r');
        if !head || !(after.starts_with('(') || after.starts_with('<')) {
            continue;
        }
        let open = i + text[i..].find('{').unwrap();
        let mut depth = 0i32;
        let mut end = open;
        for (j, c) in text[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + j;
                        break;
                    }
                }
                _ => {}
            }
        }
        out.push(&text[open..=end]);
    }
    out
}

#[test]
fn live_bsc_bodies_untouched() {
    let list =
        std::fs::read_to_string(root("tests/data/nocex_579/live_bsc_fn_sha256.txt")).unwrap();
    let mut n = 0;
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let mut it = line.split(' ');
        let (want, file, what) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
        let text = std::fs::read_to_string(root(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        let got = if what == "*" {
            hex::encode(Sha256::digest(text.as_bytes()))
        } else {
            let (name, k) = what.split_once('#').unwrap();
            let all = bodies(&text, name);
            let body = all
                .get(k.parse::<usize>().unwrap())
                .unwrap_or_else(|| panic!("{file}: нет fn {name} №{k}"));
            hex::encode(Sha256::digest(body.as_bytes()))
        };
        assert_eq!(
            got, want,
            "{file} {what} изменён — живой BSC при живом рынке не меняется (решение 579, О-1 (б))"
        );
        n += 1;
    }
    assert_eq!(n, 37, "список сторожа 579 неполный: {n}");
}
