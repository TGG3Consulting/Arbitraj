//! Файл: venues/bsc_dex/ctx_place.rs
//! Что делает: решение 435 (шаг 5б двух сетей, задача 433-г) — площадка окружения адаптера DEX: свой id (bsc_dex,
//! arb_dex…) и id всех площадок DEX процесса. Один код адаптера обслуживает несколько площадок DEX (по одной на сеть,
//! решение 433): id приходит из main.rs, а не из константы; по нему ищутся настройки площадки, журнал, сырые сообщения
//! и записи venue_state.
//! Сеть по умолчанию (решение 430): площадка DEX одна — её сеть, без чтения настроек; несколько — dex.default_chain
//! (default_chain). По ней каналы отправки без channel.chain относятся к сети по умолчанию (send/channels.rs, 433-е).
//! Ключ области «DEX» с сетью (433-з, план step5-plan.md 1.2): id DEX индексатора у площадки сети по умолчанию — как
//! есть (все живые настройки BSC прежние), у площадки другой сети — «id@сеть» (camelot@arbitrum): id GeckoTerminal у
//! сетей пересекаются. Перевод — на входе id от индексатора (directory/fetch.rs dex_key); вид пула Family.id — уже ключ,
//! все чтения области «DEX» идут по нему; свои ключи площадки — own_dex (families::all, dex_ids::extra).
//! asset_chain — сеть монеты в событиях площадки (None у сети по умолчанию, иначе dex.chain). Решение 532: в новой базе
//! сети по умолчанию нет (dex_key::suffix_in) — default_chain = нет, события и проверки несут Some(dex.chain).
//! Подписка на изменения настроек площадки (watch): отбор по имени и по области — своя площадка, свои ключи DEX,
//! общие области (settings/dex_key.rs place_filter): правка dex.* другой сети не будит наблюдателей этой.
//! Кто вызывает: ctx.rs (venue, at, log), wallet/* (asset_chain), main.rs (создание окружений), send/channels.rs
//! (serves), directory/fetch.rs (dex_key), pools/families.rs и pools/dex_ids.rs (dex_suffix, own_dex), наблюдатели
//! настроек адаптера (watch: pools/index_watch.rs, graph_owner.rs, fee_watch.rs и др.), тесты (Place::BSC — одна
//! площадка bsc_dex).
//! От чего зависит: ctx.rs (чтение настроек), settings/dex_key.rs (правило суффикса сети — одно на площадку, интерфейс и
//! проверку ключа при записи, решение 490; свои ключи и отбор по области — owns, place_filter), settings/live.rs (Watch).
//! Настройки: dex.chain [площадка DEX], dex.default_chain (вся система; только при нескольких площадках DEX); список
//! площадок DEX — dex.venues (читает main.rs).

use crate::gateway::errors::GatewayResult;
use crate::settings::dex_key;
use crate::settings::live::{ScopeFilter, Watch};
use crate::settings::read::At;

use super::ctx::Ctx;

/// Id площадки записей без сети старой базы (сеть BSC, решение 516 п. 9) — имя, под которым живут все прежние
/// настройки, секреты и записи живой базы. Решение 531: особая только в старой базе (legacy_records; всегда в составе
/// процесса — dex_venues.rs); в новой базе bsc_dex — обычная площадка из dex.venues, как любая другая.
pub const BSC_ID: &str = "bsc_dex";

/// Площадка окружения: свой id и id всех площадок DEX процесса (строки живут весь процесс).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Id этой площадки DEX (область «площадка» её настроек).
    pub id: &'static str,
    /// Id всех площадок DEX процесса, включая эту (по порядку регистрации; первая — bsc_dex).
    pub all: &'static [&'static str],
}

impl Place {
    /// Одна площадка bsc_dex — как до решения 435 (процесс без dex.venues, тесты на записях BSC).
    pub const BSC: Place = Place {
        id: BSC_ID,
        all: &[BSC_ID],
    };

    /// Площадка DEX в процессе одна. Ошибок нет.
    pub fn alone(&self) -> bool {
        self.all.len() <= 1
    }
}

impl Ctx {
    /// Сеть площадки — сеть по умолчанию (решение 430): площадка DEX в процессе одна — да, без чтения настроек (как до
    /// решения 435); несколько — dex.chain площадки равна dex.default_chain. Принимает: окружение.
    /// Ошибки: NotConfigured — при нескольких площадках не задана dex.chain или dex.default_chain.
    /// Решение 490: это «суффикса ключа нет» — правило одно, settings/dex_key.rs suffix.
    pub fn default_chain(&self) -> GatewayResult<bool> {
        Ok(self.dex_suffix()?.is_none())
    }

    /// Сеть монеты в событиях и статусах площадки (Asset.chain): сеть по умолчанию — None (как раньше; ядро понимает
    /// None как сеть по умолчанию, core/transfers.rs, core/venue_ticker.rs asset_back); другая сеть — Some(dex.chain)
    /// (аудит исполнения Base/Ethereum 28.11.2026, п. 5). Сеть не определить (не заданы dex.chain / dex.default_chain
    /// при нескольких площадках) — dex.chain площадки, если задана, иначе None. Ошибок нет.
    pub fn asset_chain(&self) -> Option<crate::core::types::ChainId> {
        if self.default_chain().unwrap_or(false) {
            return None;
        }
        self.text("dex.chain").ok().map(crate::core::types::ChainId)
    }

    /// Что делает: решение 531 — это площадка записей без сети старой базы (bsc_dex в базе без метки новой базы,
    /// settings/store.rs legacy_base): у неё прежнее поведение там, где параметр сети не задан (время блока, прогрев
    /// продажи, подпись «BSC»). В новой базе — нет ни у одной площадки: всё из настроек сети. Ошибок нет.
    pub fn legacy_records(&self) -> bool {
        self.place.id == BSC_ID && self.settings.legacy_base()
    }

    /// Что делает: имя сети площадки в подписях («узел …», «сети …»; аудит settle-node п. 7): площадка записей без сети
    /// старой базы — «BSC», как раньше (legacy_records); другая — dex.chain (не задана или пуста — id площадки). Чтение
    /// без tag (tag сам зовёт эту функцию). Ошибок нет.
    pub fn net_label(&self) -> String {
        if self.legacy_records() {
            return "BSC".into();
        }
        match self.settings.text("dex.chain", self.at()) {
            Ok(c) if !c.trim().is_empty() => c.trim().to_string(),
            _ => self.place.id.to_string(),
        }
    }

    /// Суффикс ключа области «DEX» этой площадки (433-з): None — сеть по умолчанию (ключ = id индексатора, как раньше);
    /// Some(«@сеть») — другая сеть (dex.chain). Решение 490: правило — settings/dex_key.rs suffix (то же отдаёт
    /// интерфейсу GET /api/venues/{id}/dex-key-suffix). Принимает: окружение.
    /// Ошибки: NotConfigured — при нескольких площадках DEX не задана dex.chain или dex.default_chain.
    pub fn dex_suffix(&self) -> GatewayResult<Option<String>> {
        dex_key::suffix_in(
            self.settings.legacy_base(),
            self.place.alone(),
            || self.text("dex.chain"),
            || {
                self.settings
                    .text("dex.default_chain", At::default())
                    .map_err(|e| self.tag(e))
            },
        )
    }

    /// Решение 435 (433-к): окружение другой площадки DEX того же процесса — те же настройки, секреты, HTTP, журнал и
    /// сырые сообщения; своё: площадка, очередь узла, резервный узел, подтверждённые сети, справочник; без счёта.
    /// Решение 570: окружение рынка (service = None), свой счётчик уступки urgent; convert = false (решение 571).
    /// Принимает: id площадки (из dex.venues, строка живёт весь процесс). Ошибок нет.
    pub fn for_place(&self, id: &'static str) -> Ctx {
        Ctx {
            place: Place {
                id,
                all: self.place.all,
            },
            pace: Default::default(),
            failover: Default::default(),
            chains: Default::default(),
            index: Default::default(),
            evm_chain: Default::default(),
            service: None,
            urgent: Default::default(),
            convert: false,
            universe: false,
            account: None,
            ..self.clone()
        }
    }

    /// Что делает: подписка на изменения настроек этой площадки — имена по префиксам и отбор по области (своя площадка,
    /// свои ключи DEX, общие области; settings/dex_key.rs place_filter). Принимает: префиксы имён (пустой — все имена).
    /// Возвращает: подписку. Ошибок нет.
    pub fn watch(&self, prefixes: Vec<String>) -> Watch {
        Watch::new(self.settings.subscribe(), prefixes).scoped(self.scope_filter())
    }

    /// Что делает: отбор изменений по области для этой площадки (для подписки, открытой заранее: Watch::new(rx, …)
    /// .scoped(…)). Возвращает: фильтр settings/dex_key.rs place_filter. Ошибок нет.
    pub fn scope_filter(&self) -> ScopeFilter {
        dex_key::place_filter(
            self.settings.clone(),
            self.place.id.to_string(),
            self.place.alone(),
        )
    }

    /// Ключ области «DEX» для id DEX индексатора (433-з): «id» у сети по умолчанию, «id@сеть» у другой.
    /// Принимает: id индексатора. Ошибки: как dex_suffix.
    pub fn dex_key(&self, raw: &str) -> GatewayResult<String> {
        let raw = key_of(raw, self.dex_suffix()?.as_deref());
        crate::settings::indexer_id::Bindings::read(&self.settings)
            .scope(&raw)
            .map(str::to_owned)
            .map_err(|why| self.err(crate::gateway::errors::ErrorCode::NotApplicable, why))
    }
}

/// Ключ области «DEX» по id индексатора и суффиксу площадки (None — сеть по умолчанию). Ошибок нет.
pub fn key_of(raw: &str, suffix: Option<&str>) -> String {
    match suffix {
        None => raw.to_string(),
        Some(s) => format!("{raw}{s}"),
    }
}

/// Ключ области «DEX» принадлежит площадке с этим суффиксом (433-з): сети по умолчанию — ключи без «@» (id индексатора
/// «@» не содержат), другой сети — ключи, оканчивающиеся на «@сеть». Принимает: ключ, суффикс. Ошибок нет.
/// Правило одно — settings/dex_key.rs owns (им же отбирает изменения подписка watch).
pub fn own_dex(key: &str, suffix: Option<&str>) -> bool {
    dex_key::owns(key, suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ключи сети по умолчанию — id индексатора как есть; другой сети — с «@сеть»; чужие ключи не свои.
    #[test]
    fn dex_keys_split_networks() {
        assert_eq!(key_of("camelot", None), "camelot");
        assert_eq!(key_of("camelot", Some("@arbitrum")), "camelot@arbitrum");
        assert!(own_dex("pancakeswap_v2", None));
        assert!(!own_dex("camelot@arbitrum", None));
        assert!(own_dex("camelot@arbitrum", Some("@arbitrum")));
        assert!(!own_dex("pancakeswap_v2", Some("@arbitrum")));
        assert!(!own_dex("@arbitrum", Some("@arbitrum")));
    }
}
