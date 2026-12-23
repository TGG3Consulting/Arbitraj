//! Файл: venues/bsc_dex/pools/module_kinds/mod.rs
//! Что делает: общее для видов с модулем шага (EulerSwap, книги ончейн, оракульные AMM, Stabull, Maverick V1, launch_*):
//! обязательные настройки (needs), проверка кандидата (verify), «перечитать целиком» по событию (events), проверка перед
//! отправкой (gate). Вынесено из families, verify_stable_u, events и exec/solidly_gate (Н9, решение 585 ч. 4).
//! Кто вызывает: эти файлы. От чего зависит: модули видов. Настройки — в шапках файлов.
pub mod events;
pub mod gate;
pub mod needs;
pub mod verify;
