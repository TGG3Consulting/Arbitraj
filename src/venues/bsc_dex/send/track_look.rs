//! Файл: venues/bsc_dex/send/track_look.rs
//! Что делает: один взгляд трекера на квитанции своих хешей (исходная и отмены) с глубиной денежного круга:
//! квитанция есть и глубина набрана — итог; квитанция есть, но блоков после неё меньше send.deposit_confirmations —
//! состояние «ждём» (журнал — информация, одна запись на переход; не сбой, отмены не идут); квитанции нет; узел не
//! ответил — сбой (журнал — предупреждение, причина для «исход неизвестен»).
//! Кто вызывает: send/track.rs (legacy), send/track_l1.rs (eip1559_l1 и OP Stack/Ethereum).
//! От чего зависит: send/receipt.rs (find_depth), send/canonical_receipt.rs (Depth), send/track_util.rs (Quiet).
//! Настройки: send.deposit_confirmations — через send/canonical_receipt.rs, только в денежном круге.

use alloy_primitives::B256;

use super::super::ctx::Ctx;
use super::canonical_receipt::Depth;
use super::receipt::{self, Receipt};
use super::track_util::Quiet;

/// Что увидел трекер.
pub enum Look {
    /// Квитанция своего хеша (индекс в списке) с набранной глубиной — итог.
    Landed(usize, Box<Receipt>),
    /// Квитанции нет.
    Absent,
    /// Ждём глубину или узел не ответил — следующий блок.
    Again,
}

/// Что делает: читает квитанции своих хешей и раскладывает по Look; пишет журнал без спама.
/// Принимает: контекст, свои хеши, журнал трекера. Возвращает: Look. Ошибок нет (сбой узла — Again с причиной).
pub async fn look(ctx: &Ctx, ours: &[B256], quiet: &mut Quiet) -> Look {
    match receipt::find_depth(ctx, ours).await {
        Ok(Some((i, r, Depth::Ready))) => Look::Landed(i, Box::new(r)),
        Ok(Some((_, r, Depth::Shallow { have, need }))) => {
            let msg = format!(
                "в блоке {}, ждём глубину send.deposit_confirmations: {have} из {need}",
                r.block_number
            );
            quiet.wait("depth", msg).await;
            Look::Again
        }
        Ok(None) => {
            quiet.ok("receipt").await;
            Look::Absent
        }
        Err(e) => {
            let why = format!("квитанция не прочитана: {}", e.message);
            quiet.warn("receipt", why).await;
            Look::Again
        }
    }
}
