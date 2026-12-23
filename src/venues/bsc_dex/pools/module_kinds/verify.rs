//! Файл: venues/bsc_dex/pools/module_kinds/verify.rs
//! Что делает: проверка кандидата видов с модулем шага: Flux Native, EulerSwap, книги ончейн, Stabull, BrownFi, Nabla, Maverick V1.
//! Вынесено из verify_stable_u.rs (Н9, решение 585 ч. 4).
//! Кто вызывает: pools/verify_stable_u.rs. От чего зависит: проверки видов. Настройки — в их шапках.
use super::super::super::ctx::Ctx;
use super::super::family_variant::Variant;
use super::super::verify::{Candidate, Verdict};

/// Итог проверки вида. None — вид не из этого списка. Ошибок нет.
pub(in crate::venues::bsc_dex::pools) async fn verify(ctx: &Ctx, c: &Candidate) -> Option<Verdict> {
    let v = c.family.variant;
    Some(match v {
        _ if v.flux_native() => Box::pin(super::super::flux_native::verify(ctx, c)).await,
        _ if v.euler() => Box::pin(super::super::euler_swap::verify(ctx, c)).await,
        _ if v.book_levels() => Box::pin(super::super::books::load::verify(ctx, c)).await,
        Variant::Stabull => Box::pin(super::super::stabull::verify(ctx, c)).await,
        _ if v.brownfi() => Box::pin(super::super::brownfi::verify(ctx, c)).await,
        _ if v.oracle_amm() => Box::pin(super::super::nabla::verify(ctx, c)).await,
        Variant::MaverickOne => Box::pin(super::super::maverick_one::verify(ctx, c)).await,
        _ => return None,
    })
}
