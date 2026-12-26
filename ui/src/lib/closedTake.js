// Файл: ui/src/lib/closedTake.js
// Что делает: решение 670 — показывать ли у сделки «Беру на себя» для закрытой продажи: монета продаётся на площадке DEX сети Ethereum.
// Решение 685: waitsWithdraw — та же команда у сделки, которая ждёт открытия вывода с биржи («Решу сам»).
// Кто вызывает: components/ClosedTake.svelte. От чего зависит: ничего (чистая функция). Настройки: читает dex.evm_chain_id.

/** Решение 685: ждёт ли сделка открытия вывода с биржи (core/withdraw_closed.rs waiting). Принимает: сделку, сейчас (мс). */
export function waitsWithdraw(deal, now = Date.now()) {
  const until = deal.withdraw_closed?.until;
  return deal.step === 'Stuck' && !!until && Date.parse(until) > now;
}

/** Принимает: сделку, схему, значения («имя|вид|id»). */
export function canTake(deal, schema, values) {
  const chain = values?.[`dex.evm_chain_id|Venue|${deal.at}`] ?? schema?.dex_profiles?.find((p) => p.venue === deal.at)?.evm_chain_id;
  return Number(chain) === 1 && (deal.step === 'Selling' || deal.builder_wait === true);
}
