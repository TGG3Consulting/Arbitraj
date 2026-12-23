//! Файл: venues/bsc_dex/quote/swap_mode.rs
//! Что делает: режим котировки площадки. Вынесено из quote/mod.rs (Н9, решение 585 ч. 4).
//! Кто вызывает: quote/mod.rs. От чего зависит: ctx.rs. Настройки: dex.swap_mode [площадка DEX].
use crate::gateway::errors::GatewayResult;

use super::Quoting;

impl Quoting {
    /// Режим котировки dex.swap_mode. Возвращает: «direct» или «smart».
    /// Ошибки: NotConfigured — не задан или неизвестное значение.
    pub(super) fn swap_mode(&self) -> GatewayResult<String> {
        let mode = self.ctx.text("dex.swap_mode")?;
        if mode != "direct" && mode != "smart" {
            return Err(self.ctx.not_set(
                "dex.swap_mode",
                format!("dex.swap_mode = «{mode}»: известны «direct» и «smart»"),
            ));
        }
        Ok(mode)
    }
}
