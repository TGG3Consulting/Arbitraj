//! Файл: settings/catalog/dex_oracle.rs
//! Что делает: настройки оракульных AMM (решение 585 ч. 4: nabla_module, brownfi_v2_module, brownfi_v3_module) —
//! запас свежести цены оракула и шаги бинпоиска модуля BrownFi. Отдельный файл: каталог dex.rs общий для параллельных
//! задач семейств DEX (решение 433; Н9 критики 585 ч. 4). Значений нет.
//! Кто вызывает: settings/catalog/mod.rs.
//! От чего зависит: settings/catalog/mod.rs (короткая запись d и наборы областей).
//! Настройки: это и есть их список (зеркало docs/SETTINGS.md).

use super::{DX, d};
use crate::settings::schema::{Kind as K, Limit as L, SettingDef};

/// Настройки решения 585 ч. 4. Порядок — как в docs/SETTINGS.md.
#[rustfmt::skip]
pub static DEX_ORACLE: &[SettingDef] = &[
    d("DEX", "dex.oracle_fresh_margin_s", K::Integer, L::NonNegative, "секунд", DX, "Решение 585 ч. 4 (ответ владельца А по Pyth): оракульные AMM (nabla_module, brownfi_v2_module, brownfi_v3_module) — запас свежести цены оракула. На блоке чтения запас = время цены ленты + предел возраста из контракта (BrownFi — publishTime Pyth и minPriceAge() фабрики; Nabla — updatedAt ленты Chainlink и предел адаптера роутера getPriceFeed) − время блока; запас меньше этого числа — пул не котируется (причина «цена оракула устарела» у кандидата и предпроверки, событие dex.oracle_stale на переходе). Метод значения: (feed.max_block_age_ms + время до включения транзакции) в секундах, вверх. Не задана — пул не котируется с причиной «настройка не задана»").optional(),
    d("DEX", "dex.oracle_amm_search_steps", K::Integer, L::Positive, "шагов", DX, "Решение 585 ч. 4 (суд: BrownFi — вариант А): число шагов бинпоиска выхода под точный вход у пары BrownFi V2/V3 (swap пары задаёт выход): столько пробных swap делает модуль contracts/BrownFiModule.sol — и в котировке (quote в eth_simulateV1), и при исполнении (шаг BALANCER, число — в старших битах poolId). Больше шагов — точнее выход и больше газа шага. 1…255 (больше — значение не принимается). Не задана — пары BrownFi не котируются и не исполняются").optional().max(255),
];
