//! Файл: settings/catalog/dex_rfq_api.rs
//! Что делает: решение 585 ч. 4 (группа 3) — настройки источников котировок по API: Swaap Maker V2 и Renegade
//! (подписанный calldata со своего кошелька, venues/bsc_dex/rfq_api/). Область — площадка DEX (V, .dex_venue()).
//! Значений нет; не задана *.trading — источник выключен (ни HTTP, ни событий).
//! Отдельный файл: каталог dex.rs > 200 строк и правится параллельно.
//! Кто вызывает: settings/catalog/mod.rs.
//! От чего зависит: settings/catalog/mod.rs (короткая запись d и наборы областей).
//! Настройки: это и есть их список (зеркало docs/SETTINGS.md, группы «Swaap RFQ», «Renegade RFQ»).
//! Официальные источники: docs.swaap.xyz (RFQ API), docs.renegade.fi (addresses v2, Solver RFQ, Rate Limits).

use super::{V, d};
use crate::settings::schema::{Kind as K, Limit as L, SettingDef};

/// Настройки решения 585 ч. 4, группа 3. Порядок — как в docs/SETTINGS.md.
#[rustfmt::skip]
pub static DEX_RFQ_API: &[SettingDef] = &[
    d("Swaap RFQ", "swaap.trading", K::Bool, L::None, "да/нет", V, "Решение 585 ч. 4: разрешить торговому ядру подписанные котировки Swaap (только финальная котировка пути сделки). Не задана — нет").optional().dex_venue(),
    d("Swaap RFQ", "swaap.base_url", K::Url, L::None, "HTTPS URL", V, "Базовый адрес RFQ API Swaap (docs.swaap.xyz: https://api.swaap.xyz). Ключ уходит только на адрес из «Первого запуска» этой площадки").optional().dex_venue(),
    d("Swaap RFQ", "swaap.roles", K::TextList, L::None, "контракты", V, "Строка «router <адрес> <keccak кода>» (прокси — ещё адрес и keccak реализации). Контракт из ответа API (router) принимается, только если он есть здесь и код на блоке совпал").optional().dex_venue(),
    d("Swaap RFQ", "swaap.quote_budget_ms", K::Integer, L::Positive, "мс", V, "Бюджет firm-запроса и симуляции в финальной котировке; не уложился — обычный маршрут").optional().dex_venue(),
    d("Swaap RFQ", "swaap.min_validity_ms", K::Integer, L::Positive, "мс", V, "Минимальный остаток срока котировки при допуске и перед отправкой").optional().dex_venue(),
    d("Swaap RFQ", "swaap.gas_budget_native", K::Decimal, L::Positive, "монета газа", V, "Предельная комиссия газа за обмен Swaap в нативной монете сети").optional().dex_venue(),
    d("Swaap RFQ", "swaap.tolerance", K::Decimal, L::Positive, "доля", V, "Допуск цены запроса /v1/rfq/quote (tolerance, 0 < t < 1). Худшие пределы сделки считаются с ним: продажа — выход ⌊net·(1 − t)⌋, покупка — дебет ⌈spent·(1 + t)⌉. Не задана — котировки нет").optional().dex_venue(),
    d("Renegade RFQ", "renegade.trading", K::Bool, L::None, "да/нет", V, "Решение 585 ч. 4: разрешить торговому ядру внешние совпадения Renegade (только финальная котировка пути сделки). Не задана — нет").optional().dex_venue(),
    d("Renegade RFQ", "renegade.auth_url", K::Url, L::None, "HTTPS URL", V, "Auth-сервер Renegade сети площадки (docs.renegade.fi addresses v2; Arbitrum One — https://arbitrum-one.v2.auth-server.renegade.fi)").optional().dex_venue(),
    d("Renegade RFQ", "renegade.roles", K::TextList, L::None, "контракты", V, "Строка «router <адрес> <keccak кода>» для контракта расчёта (settlement_tx.to; Darkpool v2). Чужой адрес в ответе — отказ").optional().dex_venue(),
    d("Renegade RFQ", "renegade.quote_budget_ms", K::Integer, L::Positive, "мс", V, "Бюджет котировки, сборки и симуляции; он же срок подписи запроса (x-renegade-auth-expiration)").optional().dex_venue(),
    d("Renegade RFQ", "renegade.min_validity_ms", K::Integer, L::Positive, "мс", V, "Минимальный остаток срока совпадения (deadline) при допуске и перед отправкой").optional().dex_venue(),
    d("Renegade RFQ", "renegade.gas_budget_native", K::Decimal, L::Positive, "монета газа", V, "Предельная комиссия газа за обмен Renegade в нативной монете сети").optional().dex_venue(),
];
