<!--
  Файл: ui/src/components/LateBuy.svelte
  Что делает: решение 627 — на экране «Монеты»: монеты, чьи покупки стоят, потому что закрытая покупка Ethereum вошла в
    блок после закрытия сделки (coin.late_buy — текст с кошельком, сделкой и транзакцией; пишет venues/bsc_dex/closed/stop.rs).
    «Снять стоп» очищает настройку: нажимать, когда с монетами на кошельке разобрались. Работает через обычный
    PUT /api/settings (область «монета»), изменения видны сразу во всех вкладках и пишутся в историю настроек.
  Кто вызывает: pages/Coins.svelte.
  От чего зависит: lib/settings.svelte.js, lib/coinNames.svelte.js, components/ErrorText.svelte.
  Настройки: coin.late_buy (src/settings/catalog/send.rs).
-->
<script>
  import { store, setValue, defOf } from '../lib/settings.svelte.js';
  import { names, coinName, ensure } from '../lib/coinNames.svelte.js';
  import ErrorText from './ErrorText.svelte';

  ensure();

  const LATE = 'coin.late_buy';

  let error = $state('');
  let busy = $state(false);

  /** Монеты со стопом: [{id, text}] по алфавиту. */
  const list = $derived.by(() => {
    const prefix = `${LATE}|Coin|`;
    return Object.entries(store.values)
      .filter(([k, v]) => k.startsWith(prefix) && typeof v === 'string' && v)
      .map(([k, v]) => ({ id: k.slice(prefix.length), text: v }))
      .sort((a, b) => a.id.localeCompare(b.id));
  });

  /** Снимает стоп монеты у всех кошельков. */
  async function clear(id) {
    busy = true;
    error = '';
    try {
      await setValue(LATE, { kind: 'Coin', id }, null);
    } catch (e) {
      error = e.message;
    }
    busy = false;
  }
</script>

<section class="card">
  <h2>Вошло после закрытия сделки</h2>
  {#if !defOf(LATE)}
    <p class="err">Настройки {LATE} нет в схеме бэкенда.</p>
  {:else}
    <p class="muted">{defOf(LATE).description}</p>
    {#each list as c (c.id)}
      <div class="row">
        <strong>{names.map[c.id] ? coinName({ ticker: names.map[c.id].ticker, bsc_contract: c.id }) : c.id}</strong>
        <span>{c.text}</span>
        <button class="quiet" disabled={busy} onclick={() => clear(c.id)}>Снять стоп</button>
      </div>
    {:else}
      <p class="muted">Таких покупок нет.</p>
    {/each}
    <ErrorText text={error} />
  {/if}
</section>
