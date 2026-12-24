// Файл: ui/src/lib/settingIdle.js
// Что делает: решение 627 — почему заданная (или нужная) настройка площадки DEX сейчас не действует: подпись под её полем.
//   Только сеть Ethereum. exec.dex_buy_bound_max_pct без готового закрытого пути или send.private_buy_min_usd: ослабленная цена
//   ушла бы в открытый канал, поэтому у своего сборщика граница не применяется (closed/path.rs enter). send.private_miss_max и send.private_miss_pause_s при включённых
//   строителях: без них закрытый путь не готов (closed/builders.rs lane).
// Кто вызывает: lib/settings.svelte.js (idleAt) → components/SettingCard.svelte. От чего зависит: ничего (чистая функция).
// Настройки: читает названные выше, dex.evm_chain_id, channel.enabled каналов eth_*.

const BOUND = 'exec.dex_buy_bound_max_pct';
const WIDE = 'send.private_buy_min_usd';
const MISS = ['send.private_miss_max', 'send.private_miss_pause_s'];

/** Причина словами или ''. Принимает: описание настройки, id площадки, схему, значения («имя|вид|id»). */
export function idleWhy(def, v, schema, values) {
  const at = (name) => values[`${name}|Venue|${v}`] ?? null;
  const chain = at('dex.evm_chain_id') ?? schema?.dex_profiles?.find((p) => p.venue === v)?.evm_chain_id;
  if (Number(chain) !== 1) return '';
  const builders = Object.keys(values).some((k) => k.startsWith('channel.enabled|Channel|eth_') && values[k] === true);
  if (def.name === BOUND && at(BOUND) !== null) {
    const unset = [WIDE, ...MISS].filter((name) => at(name) === null);
    const need = [...(unset.length ? [`задайте ${unset.join(', ')}`] : []), ...(builders ? [] : ['включите строителей (каналы eth_*)'])];
    if (need.length) return `у своего сборщика не применяется — ${need.join('; ')}. Иначе цена выше плана ушла бы в открытый канал.`;
  }
  if (MISS.includes(def.name) && builders && MISS.some((name) => at(name) === null)) {
    return `закрытая отправка не готова — задайте ${MISS.join(' и ')}. Пока покупки и круги идут открытым каналом.`;
  }
  return '';
}
