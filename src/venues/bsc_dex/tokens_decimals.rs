//! Файл: venues/bsc_dex/tokens_decimals.rs
//! Что делает: чтение decimals токена из контракта (ERC-20 decimals()) в кэш Tokens — вынесено из tokens.rs (решение 630:
//! чтение владеет своими данными, чтобы идти отдельной задачей — node/kept_read.rs).
//! Кто вызывает: tokens.rs (decimals).
//! От чего зависит: node/{call, abi}.rs, tokens.rs.
//! Настройки: нет.

use alloy_primitives::Address;

use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::node::abi::IERC20;
use super::node::call;
use super::tokens::Tokens;

impl Tokens {
    /// decimals из контракта — в кэш (уже там — без узла). Принимает: окружение, адрес. Ошибки: узел, контракт не ERC-20.
    pub(super) async fn ask_decimals(self, ctx: Ctx, token: Address) -> GatewayResult<u8> {
        if let Some(d) = self.decimals_known(token) {
            return Ok(d);
        }
        let d = call::view(&ctx, token, &IERC20::decimalsCall {}, "latest").await?;
        self.remember_decimals(token, d);
        Ok(d)
    }
}
