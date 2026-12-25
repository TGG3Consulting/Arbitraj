// Файл: ui/src/lib/closedTake.js
// Что делает: решение 670 — показывать ли у сделки «Беру на себя» для закрытой продажи: монета продаётся на площадке DEX сети Ethereum.
// Кто вызывает: components/ClosedTake.svelte. От чего зависит: ничего (чистая функция). Настройки: читает dex.evm_chain_id.

/** Принимает: сделку, схему, значения («имя|вид|id»). */
export function canTake(deal, schema, values) {
  const chain = values?.[`dex.evm_chain_id|Venue|${deal.at}`] ?? schema?.dex_profiles?.find((p) => p.venue === deal.at)?.evm_chain_id;
  return Number(chain) === 1 && (deal.step === 'Selling' || deal.builder_wait === true);
}
