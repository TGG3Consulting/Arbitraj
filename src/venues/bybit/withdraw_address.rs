//! Файл: venues/bybit/withdraw_address.rs
//! Что делает: до покупки (предпроверка, core/precheck_deposit.rs withdraw_destination) проверяет по адресной книге
//! Bybit, что вывод монеты в этой сети на этот адрес разрешён. Живой KOR 29.11.2026: монета куплена на Bybit, вывод в
//! кошелёк Base отклонён кодом 131002 «Withdraw address chain or destination tag are not equal» — деньги ушли в монету,
//! которую нельзя вывести. Теперь нет подходящей записи — направления нет, причина — какие сети у этого адреса в книге.
//! Кто вызывает: mod.rs (check_withdraw_destination контракта).
//! От чего зависит: rest.rs (подписанный GET), num.rs, ctx.rs, errors.rs.
//! Настройки: нет своих.
//!
//! Официальная документация:
//! - «Withdraw» https://bybit-exchange.github.io/docs/v5/asset/withdraw — address: «forceChain=0 or 1: fill wallet
//!   address, and make sure you add address in the address book first», «use the exact same address added in address
//!   book»; «Make sure you have whitelisted your wallet address».
//! - «Get Withdrawal Address List» GET /v5/asset/withdraw/query-address
//!   https://bybit-exchange.github.io/docs/v5/asset/withdraw/withdraw-address — chain («With only chain, returns both
//!   regular and universal addresses»), limit [1, 50], cursor / nextPageCursor; rows[]: coin («baseCoin» — universal
//!   address), chain, address, tag, status («0: normal, 1: new address, withdrawals prohibited for 24 hours»),
//!   addressType («0: on-chain», «1: internal transfer», «2: internal transfer and on-chain»).
//! - «Error Codes» https://bybit-exchange.github.io/docs/v5/error — 131002 «Withdraw address chain or destination tag
//!   are not equal», 131083 «Withdraw only allowed from address book».
//!
//! Адрес сравнивается без учёта регистра букв (как адресная книга HTX, venues/htx/withdraw_address.rs): адрес EVM один
//! и тот же в любом регистре; запрос вывода уходит с адресом из кошелька как есть.

use std::collections::HashSet;

use serde_json::Value;

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

const PATH: &str = "/v5/asset/withdraw/query-address";
/// Страница — наибольшая по документации («limit … [1, 50]»).
const PAGE: &str = "50";
/// coin универсального адреса — значение протокола («baseCoin denotes a universal address»).
const UNIVERSAL: &str = "baseCoin";

/// Что делает: проверка назначения вывода (шапка). Принимает: окружение, тикер Bybit, имя сети Bybit (chain), адрес.
/// Возвращает: Ok — запись есть. Ошибки: WithdrawRejected — подходящей записи нет (в тексте — сети этого адреса в
/// книге); BadResponse — ответ не разобран или повтор курсора; коды Bybit, связь.
pub async fn check(ctx: &Ctx, coin: &str, chain: &str, address: &str) -> GatewayResult<()> {
    let mut cursor: Option<String> = None;
    let mut seen = HashSet::new();
    let mut other = Vec::new();
    loop {
        let mut p: rest::Params = vec![("chain", chain.to_string()), ("limit", PAGE.to_string())];
        if let Some(c) = &cursor {
            p.push(("cursor", c.clone()));
        }
        let data = rest::get(ctx, PATH, p, Op::Other).await?;
        let rows = num::arr(&data, "rows")?;
        match verdict(rows, coin, chain, address) {
            Verdict::Allowed => return Ok(()),
            Verdict::Other(mut v) => other.append(&mut v),
        }
        let next = num::text_opt(&data, "nextPageCursor");
        match next {
            Some(n) if !rows.is_empty() => {
                if !seen.insert(n.clone()) {
                    return Err(super::errors::bad("адресная книга: повтор курсора", &n));
                }
                cursor = Some(n);
            }
            _ => break,
        }
    }
    let seen = if other.is_empty() {
        "записей с этим адресом нет".to_string()
    } else {
        format!("записи с этим адресом: {}", other.join(", "))
    };
    Err(ctx.tag(GatewayError::new(
        ErrorCode::WithdrawRejected,
        None,
        format!(
            "в адресной книге Bybit нет разрешённой записи для вывода {coin} в сети {chain} на {address} ({seen}) — \
             добавьте адрес для сети {chain} (Bybit требует адрес из адресной книги для вывода)"
        ),
    )))
}

/// Итог страницы книги.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Есть запись: адрес, сеть, монета (или универсальный адрес), без тега, ончейн, статус «normal».
    Allowed,
    /// Нет — записи того же адреса, не подошедшие (для текста причины): «монета/сеть (статус, тип)».
    Other(Vec<String>),
}

/// Что делает: чистый разбор строк страницы (без сети, для тестов). Принимает: rows ответа, тикер, сеть, адрес.
/// Возвращает: Verdict. Ошибок нет.
pub fn verdict(rows: &[Value], coin: &str, chain: &str, address: &str) -> Verdict {
    let mut other = Vec::new();
    for r in rows {
        let same_addr =
            num::text_opt(r, "address").is_some_and(|a| a.eq_ignore_ascii_case(address));
        if !same_addr {
            continue;
        }
        let row_coin = num::text_opt(r, "coin").unwrap_or_default();
        let row_chain = num::text_opt(r, "chain").unwrap_or_default();
        let status = num::text_opt(r, "status").unwrap_or_default();
        let kind = num::text_opt(r, "addressType").unwrap_or_default();
        let ok = row_chain == chain
            && (row_coin == coin || row_coin == UNIVERSAL)
            && num::text_opt(r, "tag").is_none()
            && status == "0"
            && (kind == "0" || kind == "2");
        if ok {
            return Verdict::Allowed;
        }
        other.push(format!(
            "{row_coin}/{row_chain} (status {status}, addressType {kind})"
        ));
    }
    Verdict::Other(other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Строки — в форме примера официальной документации (USDT на ETH и универсальный адрес baseCoin на ETH).
    #[test]
    fn address_must_be_listed_for_the_same_chain() {
        let a = "0xA9c3000000000000000000000000000000002817";
        let row = |coin: &str, chain: &str| json!({"coin":coin,"chain":chain,"address":a,"tag":"","remark":"","status":0,"addressType":0,"verified":0});
        // Живой KOR: адрес в книге, но для другой сети — запрета нет только для BASE.
        let eth = [row("KOR", "ETH")];
        assert_eq!(
            verdict(&eth, "KOR", "BASE", a),
            Verdict::Other(vec!["KOR/ETH (status 0, addressType 0)".into()])
        );
        assert_eq!(
            verdict(&[row("KOR", "BASE")], "KOR", "BASE", &a.to_lowercase()),
            Verdict::Allowed
        );
        assert_eq!(
            verdict(&[row(UNIVERSAL, "BASE")], "KOR", "BASE", a),
            Verdict::Allowed
        );
        assert!(matches!(
            verdict(&[row("USDT", "BASE")], "KOR", "BASE", a),
            Verdict::Other(_)
        ));
        let mut new = row("KOR", "BASE");
        new["status"] = json!(1);
        assert!(matches!(
            verdict(&[new], "KOR", "BASE", a),
            Verdict::Other(_)
        ));
        let mut internal = row("KOR", "BASE");
        internal["addressType"] = json!(1);
        assert!(matches!(
            verdict(&[internal], "KOR", "BASE", a),
            Verdict::Other(_)
        ));
        let mut tagged = row("KOR", "BASE");
        tagged["tag"] = json!("1");
        assert!(matches!(
            verdict(&[tagged], "KOR", "BASE", a),
            Verdict::Other(_)
        ));
        assert_eq!(verdict(&[], "KOR", "BASE", a), Verdict::Other(vec![]));
    }

    /// Живой KOR 29.11.2026 (tests/data/base_circle_2026-11-29/bybit_withdraw_create_131002.json): ответ POST
    /// /v5/asset/withdraw/create как есть → разбор адаптера (errors.rs from_code, Op::Withdraw) → WithdrawRejected;
    /// ядро считает его «вывод не создан» (OpError::withdraw_unsent — то же правило, по которому
    /// core/settlement_withdrawal.rs refused закрывает запись шага в архив, а settlement_stuck.rs продаёт монету здесь).
    #[test]
    fn live_131002_is_a_definite_refusal() {
        let raw: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../tests/data/base_circle_2026-11-29/bybit_withdraw_create_131002.json"
        ))
        .unwrap();
        let body = raw[0]["m"].as_str().unwrap();
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let code = v["retCode"].as_i64().unwrap();
        let msg = v["retMsg"].as_str().unwrap();
        let e =
            super::super::errors::from_code(code, msg, super::super::errors::Op::Withdraw, body);
        assert_eq!(e.code, ErrorCode::WithdrawRejected);
        assert!(e.message.contains("131002") && e.message.contains("destination tag"));
        assert!(crate::core::op_error::OpError::from(&e).withdraw_unsent());
    }
}
