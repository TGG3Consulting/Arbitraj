//! Подписанные поручения в контексте разбора (Н9: вынесено из exec/swap_ctx.rs без смены поведения).
//! Кто вызывает: send (замещение и отмена), exec/market_receipt.rs. От чего зависит: exec/swap_ctx.rs, Proof / Saved
//! источников. Настройки: нет.
use super::SwapCtx;
use crate::venues::bsc_dex::{
    exec::{aktionariat_wallet, aqua_wallet, empire_wallet, shiba_payment, signed_call::Erc20Call},
    native_rfq, tokenlon,
};

impl SwapCtx {
    /// Решение 497 (R1; аудит 3D 2.1): особое состояние рынка (модульные/подписанные поручения, RFQ, доказательства
    /// рынка) — замещения нет, на сроке только пустая отмена. Ошибок нет.
    pub(in crate::venues::bsc_dex) fn special(&self) -> bool {
        self.registered_v3.is_some()
            || self.module_order().is_some()
            || self.tokenlon.is_some()
            || self.native_rfq.is_some()
            || self.shiba.is_some()
            || self.ammalgam.is_some()
            || self.empire.is_some()
            || self.prop.is_some()
    }

    /// Что делает: исходный вызов модуля или кошелька из записи. Возвращает: None — запись без такого вызова.
    pub(in crate::venues::bsc_dex) fn module_order(&self) -> Option<Erc20Call> {
        let native = self.native_rfq.as_deref();
        let empire = self.empire.as_deref().or(self.ammalgam.as_deref());
        native
            .map(native_rfq::settlement::Saved::signed)
            .or_else(|| self.zeroex.as_deref().map(|p| p.call))
            .or_else(|| self.tokenlon.as_deref().map(tokenlon::settlement::Saved::signed))
            .or_else(|| self.shiba.as_deref().map(shiba_payment::Proof::signed))
            .or_else(|| self.aqua.as_deref().map(aqua_wallet::Proof::signed))
            .or_else(|| self.aktionariat.as_deref().map(aktionariat_wallet::Proof::signed))
            .or_else(|| empire.map(empire_wallet::Proof::signed))
    }
}
