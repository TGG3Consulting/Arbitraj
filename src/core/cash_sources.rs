//! Файл: core/cash_sources.rs
//! Что делает: решение 176 — списки «Откуда» и «Куда» ручного перевода USDT: биржи реестра и кошельки DEX с экрана
//! «Маппинг кошельков» (решение 132), у каждой — свободные USDT торгового счёта (у кошелька — USDT кошелька) из памяти
//! панели «Балансы» (balances_cache.rs: запрос к площадке — только если ответ старше допустимого возраста).
//! «Откуда» — только с USDT больше нуля; «Куда» — все, кроме «откуда»; от кошелька — только биржи (кошелёк ↔
//! кошелёк ядро не переводит, cash_transfer_plan::account).
//! Решение 770: у биржи со списком валют рядом — суммы по каждой валюте (sums); валюту перевода человек выбирает в пакете П7.4.
//! Кто вызывает: api/cash_transfer.rs (интерфейс), notify/ctl/transfer*.rs (Telegram).
//! От чего зависит: balances_cache.rs, cash_transfer_plan.rs (End), settings (accounts, venue.quote_asset),
//! notify/human.rs (имя биржи).
//! Настройки: venue.quote_asset (тикер USDT по площадке), ui.balances_refresh_ms (возраст — передаёт вызывающий).

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::core::types::{DexAccountId, VenueId};
use crate::settings::read::At;
use crate::settings::scope::Scope;

use super::cash_transfer_check::End;
use super::engine::Core;

/// Площадка перевода с остатком USDT.
#[derive(Debug, Clone)]
pub struct Source {
    pub end: End,
    /// Как показать человеку: «BingX», «Кошелёк DEX «MEXC» (mexc)».
    pub label: String,
    /// Свободно USDT; None — не прочитано (причина в error).
    pub usdt: Option<Decimal>,
    /// Решение 770: у биржи со списком валют — свободно по каждой её валюте, основная первой. Без списка — пусто.
    pub sums: Vec<(String, Decimal)>,
    pub accepts_usdt: bool,
    pub error: Option<String>,
}

impl Source {
    /// JSON для интерфейса. Ошибок нет.
    pub fn to_json(&self) -> Value {
        let mut out = json!({ "venue": self.end.venue.0, "wallet": self.end.wallet.as_ref().map(|w| w.0.clone()),
            "accepts_usdt": self.accepts_usdt, "key": self.end.key(), "label": self.label, "usdt": self.usdt, "error": self.error });
        if !self.sums.is_empty() {
            out["sums"] = json!(self.sums);
        }
        out
    }
}

/// Совместимость получателя с прямым возвратом по явно заданной валюте площадки и валюте её сети (решение 530).
fn accepts(core: &Core, v: &VenueId) -> bool {
    let quote = core
        .inner
        .deps
        .settings
        .get_exact("venue.quote_asset", &Scope::Venue(v.0.clone()));
    super::net_cash::of_venue(core, v).is_ok_and(|net| {
        super::settlement::direct_return(&net, &net, quote.as_ref().and_then(Value::as_str)).is_ok()
    })
}

/// Валюта площадки `ticker` годится для ручного перевода — равна валюте сети площадки. Возвращает: валюту сети.
/// Ошибки: текст причины (валюта сети не задана или другая).
fn transfer_currency(core: &Core, v: &VenueId, ticker: &str) -> Result<String, String> {
    let net = super::net_cash::of_venue(core, v)?;
    super::settlement::direct_return(&net, ticker, None).map_err(|_| {
        format!("Расчётная валюта площадки — {ticker}, валюта сети — {net}: ручной перевод — только в валюте сети.")
    })?;
    Ok(net)
}

/// Свободно по каждой валюте биржи со списком (решение 770) — из последнего снимка панели, нового запроса нет. Списка нет или торговый счёт не
/// прочитан — пусто. Ошибок нет.
fn sums(core: &Core, v: &VenueId) -> Vec<(String, Decimal)> {
    let s = &core.inner.deps.settings;
    if !crate::settings::venue_quotes::is_set(s, &v.0) {
        return vec![];
    }
    let Some(b) = core.cached_venue_balances(v) else { return vec![] };
    let all = crate::settings::venue_quotes::list(s, At { venue: Some(&v.0), coin: None }).unwrap_or_default();
    all.into_iter().filter_map(|cur| b.trading_free(&cur).map(|x| (cur, x))).collect()
}

/// Возвращает: биржи по id, затем кошельки по имени. Ошибок нет: сбой — в Source::error.
/// Все источники и получатели ручного перевода; USDT берётся только из снимка соответствующей валюты.
pub async fn all(core: &Core, max_age: Option<Duration>) -> Vec<Source> {
    let mut out = Vec::new();
    for v in core.cex_ids() {
        let at = At {
            venue: Some(&v.0),
            coin: None,
        };
        let quote = core.inner.deps.settings.text("venue.quote_asset", at);
        let (usdt, error) = match quote
            .map_err(|e| e.message)
            .and_then(|q| transfer_currency(core, &v, &q))
        {
            Err(e) => (None, Some(e)),
            Ok(net) => match core.venue_balances(&v, max_age).await {
                Err(e) => (None, Some(e)),
                Ok(b) => match (b.trading_free(&net), b.error) {
                    (Some(x), _) => (Some(x), None),
                    (None, e) => (
                        None,
                        Some(e.unwrap_or_else(|| "торговый счёт не прочитан".into())),
                    ),
                },
            },
        };
        let accepts_usdt = accepts(core, &v);
        let label = crate::notify::human::venue(&v.0);
        out.push(Source {
            sums: sums(core, &v),
            end: End {
                venue: v,
                wallet: None,
            },
            label,
            accepts_usdt,
            usdt,
            error,
        });
    }
    // Решение 430: кошельки — на каждой площадке DEX (кошелёк один на все сети, USDT — по сети). Одна DEX — как раньше
    // (подпись без сети); несколько — к подписи добавляется сеть площадки.
    let dexes = super::chain::dexes(core);
    let many = dexes.len() > 1;
    let accounts = core.inner.deps.settings.accounts();
    let mut wallets = accounts.wallets();
    wallets.sort_by(|a, b| a.name.cmp(&b.name));
    for dex in dexes {
        let accepts_usdt = accepts(core, &dex);
        let configured = core
            .inner
            .deps
            .settings
            .text(
                "venue.quote_asset",
                At {
                    venue: Some(&dex.0),
                    coin: None,
                },
            )
            .map_err(|e| e.message)
            .and_then(|q| transfer_currency(core, &dex, &q));
        let net = if many {
            match super::chain::chain_at(&core.inner.deps.settings, &dex) {
                Ok(c) => format!(", сеть {c}"),
                Err(_) => format!(", {}", dex.0),
            }
        } else {
            String::new()
        };
        for w in &wallets {
            let rows = accounts.rows_of(&w.id).join(", ");
            let label = if rows.is_empty() {
                format!("Кошелёк DEX «{}»{net}", w.name)
            } else {
                format!("Кошелёк DEX «{}» ({rows}){net}", w.name)
            };
            let (usdt, error) = match &configured {
                Err(e) => (None, Some(e.clone())),
                Ok(net) => match core.wallet_balances_on(&dex, &w.id, max_age).await {
                    Ok(b) if b.quote.as_deref() == Some(net.as_str()) => (b.usdt, b.error),
                    Ok(_) => (
                        None,
                        Some("Валюта снимка баланса изменилась, обновите список".into()),
                    ),
                    Err(e) => (None, Some(e)),
                },
            };
            let end = End {
                venue: dex.clone(),
                wallet: Some(DexAccountId(w.id.clone())),
            };
            out.push(Source {
                sums: vec![],
                end,
                accepts_usdt,
                label,
                usdt,
                error,
            });
        }
    }
    out
}

/// «Откуда»: площадки с USDT больше нуля. Принимает: все площадки. Ошибок нет.
pub fn from_list(all: &[Source]) -> Vec<&Source> {
    all.iter()
        .filter(|s| s.usdt.is_some_and(|u| u > Decimal::ZERO))
        .collect()
}

/// «Куда»: все, кроме «откуда»; от кошелька — только биржи. Принимает: все площадки, «откуда». Ошибок нет.
pub fn to_list<'a>(all: &'a [Source], from: &End) -> Vec<&'a Source> {
    all.iter()
        .filter(|s| {
            s.accepts_usdt && s.end != *from && (from.wallet.is_none() || s.end.wallet.is_none())
        })
        .collect()
}

/// Имя площадки перевода для человека. Принимает: все площадки, конец. Ошибок нет: нет в списке — ключ.
pub fn label_of(all: &[Source], end: &End) -> String {
    all.iter()
        .find(|s| s.end == *end)
        .map(|s| s.label.clone())
        .unwrap_or_else(|| end.key())
}

/// Площадка по ключу End::key (из короткого номера кнопки Telegram или из интерфейса). Ошибок нет.
pub fn by_key<'a>(all: &'a [Source], key: &str) -> Option<&'a Source> {
    all.iter().find(|s| s.end.key() == key)
}

#[cfg(test)]
mod denomination_tests {
    /// Решение 530: прямой перевод — только в валюте сети; другая валюта отправителя или получателя — отказ.
    #[test]
    fn manual_transfer_uses_the_network_currency_rule() {
        for net in ["USDT", "USDC"] {
            assert!(super::super::settlement::direct_return(net, net, None).is_ok());
            assert!(super::super::settlement::direct_return(net, net, Some(net)).is_ok());
            for other in ["USDC", "USDT0", "WETH", "USDT"]
                .into_iter()
                .filter(|o| *o != net)
            {
                assert!(super::super::settlement::direct_return(net, other, None).is_err());
                assert!(super::super::settlement::direct_return(net, net, Some(other)).is_err());
            }
        }
    }
}
