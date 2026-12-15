//! Файл: gateway/own_nets.rs
//! Что делает: решение 431 (шаг 3 двух сетей) — имена «своих» сетей биржи: как биржа называет сеть каждой сети ядра.
//! Правило имени настройки одно на всё: сеть по умолчанию (монета без сети, core/chain.rs) — venue.bsc_network (как
//! раньше); другая сеть `c` (id сети — dex.chain её площадки DEX) — `venue.<c>_network`; для Arbitrum (dex.chain =
//! «arbitrum») — venue.arbitrum_network. Адаптер биржи ставит адрес контракта у записи КАЖДОЙ своей сети (OwnNets), а к
//! какой сети ядра относится запись, решает только ядро (core/net_chain.rs). Сеть запроса (Asset.chain) → имя сети биржи
//! — name_of (адрес депозита, история депозитов).
//! Решение 533 (шаг 8): в новой базе (метка storage/base_mark.rs) venue.bsc_network — имя сети, как любое другое: не
//! обязательна (процесс без BSC — без настроек BSC), нужна хоть одна своя сеть; монета без сети имени сети не получает
//! (name_of — отказ, не молчаливое BSC). Старая база — как раньше.
//! Кто вызывает: адаптеры бирж (wallet.rs, networks_parse.rs, fund_move.rs, deposits.rs), core/net_chain.rs,
//! core/transfers.rs, core/rebuild*.rs.
//! От чего зависит: settings (store, read), core/types (ChainId), gateway/errors.
//! Настройки: venue.bsc_network (старая база — обязательная, как раньше; новая — как другие), venue.<сеть>_network
//! (необязательные) — по площадке.

use crate::core::types::ChainId;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::errors::GatewayResult;

/// Имя сети BSC у биржи (сеть по умолчанию; решение 108).
pub const BSC: &str = "venue.bsc_network";

/// Имена сетей других сетей ядра у биржи — по правилу `venue.<id сети>_network` (setting_of). Каждое имя — запись
/// каталога настроек (тест в этом файле). Новая сеть = новая строка здесь и в каталоге.
pub const OTHER: [&str; 3] = [
    "venue.arbitrum_network",
    "venue.base_network",
    "venue.ethereum_network",
];

/// Что делает: имя настройки «имя сети у биржи» для сети ядра. Принимает: сеть в каноническом виде (None — сеть по
/// умолчанию). Возвращает: venue.bsc_network или venue.<id>_network. Ошибок нет.
pub fn setting_of(chain: Option<&ChainId>) -> String {
    match chain {
        None => BSC.to_string(),
        Some(c) => format!("venue.{}_network", c.0),
    }
}

/// Что делает: меняет ли настройка имена своих сетей (толчок справочника сетей и пересборки). Ошибок нет.
pub fn affects(name: &str) -> bool {
    name == BSC || OTHER.contains(&name)
}

/// Имена своих сетей биржи: первая — сеть BSC (venue.bsc_network), если задана; дальше — заданные имена других сетей.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnNets {
    names: Vec<String>,
    /// Первое имя — сеть BSC (в новой базе без venue.bsc_network — нет, решение 533).
    bsc: bool,
}

impl OwnNets {
    /// Что делает: своя ли сеть (BSC или другая заданная) — у неё адрес контракта ставится. Ошибок нет.
    pub fn has(&self, network: &str) -> bool {
        self.names.iter().any(|n| n == network)
    }

    /// Что делает: это сеть BSC (venue.bsc_network) — для журнальных пометок «сети BSC …» как раньше. Ошибок нет.
    pub fn is_bsc(&self, network: &str) -> bool {
        self.bsc && self.names.first().is_some_and(|n| n == network)
    }

    /// Что делает: имя сети BSC («» — не задана, только новая база). Ошибок нет.
    pub fn bsc(&self) -> &str {
        match self.bsc {
            true => self.names.first().map_or("", String::as_str),
            false => "",
        }
    }

    /// Что делает: все имена (BSC первой). Ошибок нет.
    pub fn names(&self) -> &[String] {
        &self.names
    }
}

/// Одно имя — только сеть BSC (как до решения 431; разборы в тестах зовутся с «BEP20»).
impl From<&str> for OwnNets {
    fn from(bsc: &str) -> Self {
        OwnNets {
            names: vec![bsc.to_string()],
            bsc: true,
        }
    }
}

impl From<&String> for OwnNets {
    fn from(bsc: &String) -> Self {
        OwnNets::from(bsc.as_str())
    }
}

impl From<String> for OwnNets {
    fn from(bsc: String) -> Self {
        OwnNets {
            names: vec![bsc],
            bsc: true,
        }
    }
}

impl From<&OwnNets> for OwnNets {
    fn from(n: &OwnNets) -> Self {
        n.clone()
    }
}

/// Что делает: имена своих сетей биржи из настроек. Принимает: хранилище, область площадки.
/// Возвращает: OwnNets — BSC (старая база — обязательна, как раньше; в режиме подсказки решения 200 — пустая; новая
/// база — если задана, решение 533) и заданные непустые имена других сетей (не заданы — не входят).
/// Ошибки: NotConfigured — старая база: не задана venue.bsc_network; новая: не задано ни одного имени сети.
pub fn read(s: &Store, at: At) -> GatewayResult<OwnNets> {
    let legacy = s.legacy_base();
    let first = match s.text(BSC, at) {
        Ok(n) if legacy || !n.is_empty() => Some(n),
        Ok(_) => None,
        Err(e) if legacy => return Err(e),
        Err(_) => None,
    };
    let bsc = first.is_some();
    let mut names: Vec<String> = first.into_iter().collect();
    for o in OTHER {
        if let Ok(n) = s.text(o, at)
            && !n.is_empty()
            && !names.contains(&n)
        {
            names.push(n);
        }
    }
    // Решение 533: новая база — хоть одна своя сеть (подсказка имён решения 200 — и без них).
    if names.is_empty() && !crate::settings::hint::empty_allowed(BSC) {
        return Err(super::errors::GatewayError::not_set(
            at.venue.map(|v| crate::core::types::VenueId(v.into())),
            BSC,
            "Новая база: у биржи не задано ни одного имени сети (venue.bsc_network, venue.<сеть>_network) — \
             задайте имя сети своего бота по живому ответу справочника сетей биржи (решение 533)"
                .into(),
        ));
    }
    Ok(OwnNets { names, bsc })
}

/// Что делает: имя сети биржи для сети монеты запроса. Принимает: хранилище, область площадки, сеть монеты
/// (Asset.chain; None — сеть по умолчанию, только старая база). Возвращает: имя. Ошибки: NotConfigured — настройка не
/// задана; новая база и монета без сети (решение 533: не молчаливое BSC).
pub fn name_of(s: &Store, at: At, chain: Option<&ChainId>) -> GatewayResult<String> {
    if chain.is_none() && !s.legacy_base() {
        return Err(super::errors::GatewayError::new(
            super::errors::ErrorCode::NotConfigured,
            at.venue.map(|v| crate::core::types::VenueId(v.into())),
            "Новая база: у монеты нет сети — имя сети биржи не определить, сети по умолчанию нет (решения 532, 533)"
                .into(),
        ));
    }
    let key = setting_of(chain);
    let name = s.text(&key, at)?;
    if name.trim().is_empty()
        || std::iter::once(BSC)
            .chain(OTHER)
            .any(|other| other != key && s.text(other, at).is_ok_and(|n| n == name))
    {
        return Err(super::errors::GatewayError::not_set(
            at.venue.map(|v| crate::core::types::VenueId(v.into())),
            &key,
            format!("Имя сети {name:?} должно однозначно определять одну сеть этой биржи"),
        ));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Имена других сетей — по правилу setting_of и есть в каталоге настроек.
    #[test]
    fn other_follow_rule_and_catalog() {
        assert_eq!(setting_of(None), BSC);
        assert_eq!(
            setting_of(Some(&ChainId("arbitrum".into()))),
            "venue.arbitrum_network"
        );
        for o in OTHER {
            assert!(crate::settings::catalog::find(o).is_some(), "{o}");
            assert!(affects(o));
        }
    }

    /// Одно имя — только BSC.
    #[test]
    fn from_str_is_bsc_only() {
        let n = OwnNets::from("BEP20");
        assert!(n.has("BEP20") && n.is_bsc("BEP20") && !n.has("ARBITRUM"));
        assert_eq!(n.bsc(), "BEP20");
    }
}
