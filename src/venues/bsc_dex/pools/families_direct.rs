//! Файл: venues/bsc_dex/pools/families_direct.rs
//! Что делает: исполняется ли вид DEX прямым модулем кошелька (Family::direct_module) — вынесено из families.rs
//! (правило 200 строк, Н9 критики 585 ч. 4).
//! Кто вызывает: exec/*, quote/* (через Family::direct_module).
//! От чего зависит: families.rs (Family, Proto), family_variant.rs (Variant).
//! Настройки: нет.

use super::families::{Family, Proto};
use super::family_variant::Variant;

impl Family {
    pub fn direct_module(&self) -> bool {
        ((self.variant.wallet_module() || matches!(self.variant,Variant::Virtuals | Variant::ElasticV5)) && self.tradable)
            || matches!(self.variant, Variant::SolidlyCl | Variant::BaseNativeV3)
            || matches!(self.proto, Proto::Elfomo | Proto::Lunar | Proto::BaiBai)
    }
}
