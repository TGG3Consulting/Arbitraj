<!--
  Файл: ui/src/components/DexProceeds.svelte
  Что делает: блок «Копилка выручки» на экране циклов DEX ↔ DEX (решение 571, этап 7): по каждой площадке-DEX
    (GET /api/venues/kinds → GET /api/venues/{id}/proceeds) — валюта обмена (dex_dex.proceeds_token) и доля газа
    (dex_dex.convert_gas_max_pct) или причина «не задана валюта»; по (кошелёк, база): сколько базы, оценка в USD-монете
    сети, циклов, состояние (копится / обменивается / пауза / не задана валюта), последняя причина «копится» (газ обмена,
    «окупится от»), резерв идущего обмена, последний обмен. Кнопки «Обменять сейчас» (POST …/proceeds/convert — обмен в
    ближайшем проходе без цикла: цикл приоритетнее) и «Возобновить обмен выручки» (POST …/proceeds/resume — снять паузу
    обмена кошелька после risk.max_errors_in_row неудач). Перечитывается при открытии, по «Обновить», после кнопок и по
    записям журнала core.proceeds.
  Кто вызывает: components/DexCycles.svelte.
  От чего зависит: lib/api.js (get, post, seg), lib/live.svelte.js (onLive), lib/fmt.js (fmtPrice), components/ErrorText.svelte.
  Настройки: показ — dex_dex.proceeds_token, dex_dex.convert_gas_max_pct, risk.max_errors_in_row (экран «Настройки»).
-->
<script>
  import { get, post, seg } from '../lib/api.js';
  import { onLive } from '../lib/live.svelte.js';
  import { fmtPrice } from '../lib/fmt.js';
  import ErrorText from './ErrorText.svelte';

  let rows = $state([]);
  let error = $state('');

  /** Что делает: копилки всех площадок-DEX. Ошибки — в error (400 у площадки — пропуск). */
  async function load() {
    try {
      const venues = (await get('/api/venues/kinds')).filter((v) => v.kind === 'Dex');
      rows = (await Promise.all(venues.map(async (v) => {
        try {
          return { venue: v.id, ...(await get(`/api/venues/${seg(v.id)}/proceeds`)) };
        } catch (e) {
          if (e.status !== 400) error = e.message;
          return null;
        }
      }))).filter(Boolean);
    } catch (e) {
      if (!e.aborted) error = e.message;
    }
  }

  /** Что делает: кнопка площадки (convert / resume), затем перечитать. Ошибки — в error. */
  async function act(venue, what, body) {
    error = '';
    try {
      await post(`/api/venues/${seg(venue)}/proceeds/${what}`, body);
      await load();
    } catch (e) {
      error = e.message;
    }
  }

  $effect(() => {
    load();
    return onLive((msg) => {
      if (msg.type === 'journal' && msg.data?.kind === 'core.proceeds') load();
    });
  });
</script>

<h3>Копилка выручки — решение 571</h3>
<button onclick={load}>Обновить</button>
{#each rows as r (r.venue)}
  <p>
    <code>{r.venue}</code>:
    {#if r.cfg_error}<span class="err">обмена нет — {r.cfg_error}</span>
    {:else}обмен в {r.currency}, газ обмена не больше {fmtPrice(r.gas_max_pct)} % суммы{/if}
    <button onclick={() => act(r.venue, 'convert')}>Обменять сейчас</button>
  </p>
  {#each r.pots as p (p.id)}
    <p class="leg">
      Кошелёк <code>{p.wallet}</code>: {fmtPrice(p.qty)} {p.base.ticker} ≈ {fmtPrice(p.usd)} (циклов {p.cycles}) —
      <strong class:err={p.state === 'пауза'}>{p.state}</strong>
      {#if p.converting}<span class="muted">(сделка {p.converting}, резерв {fmtPrice(p.reserved)} {p.base.ticker})</span>{/if}
      {#if p.state === 'пауза'}<button onclick={() => act(r.venue, 'resume', { wallet: p.wallet })}>Возобновить обмен выручки</button>{/if}
    </p>
    {#if p.reason}<p class="leg muted">{p.reason}</p>{/if}
    {#if p.last}<p class="leg muted">Последний обмен: {p.last}</p>{/if}
  {:else}
    <p class="leg muted">Копилок нет — выручки циклов ещё не было.</p>
  {/each}
{:else}
  <p class="muted">Площадок DEX нет.</p>
{/each}
<ErrorText text={error} />

<style>
  .leg { margin: 2px 0 2px 16px; }
</style>
