<!--
  Файл: ui/src/components/SellBand.svelte
  Что делает: решение 521 — ручные кнопки продажи, остановленные коридором цены биржи (ордер не отправлен: граница
    продажи, нужная цена, лучший покупатель), и кнопки решения: [Лучшая цена] (только чтение), [Продать по рынку]
    (показ % убытка по свежему стакану, ордера нет), затем [Да, продать по рынку] (ордер — только после него; убыток
    ухудшился больше manual.market_loss_slack_pp — новый % и та же кнопка). Остальные кнопки записи — в таблицах экрана,
    как раньше. POST /api/manual/command SellBandBest / SellBandMarket / SellBandConfirm (та же команда ядра, что у
    Telegram). «Обновить» перечитывает (GET /api/manual/sell-band).
  Кто вызывает: pages/Manual.svelte.
  От чего зависит: lib/api.js.
  Настройки: manual.market_loss_slack_pp, notify.dialog_ttl_s (читает ядро).
-->
<script>
  import { get, post } from '../lib/api.js';

  // tick — итог последней команды экрана: после нажатия «Продать» перечитать остановки.
  let { tick = null } = $props();
  let data = $state({ blocks: [], tickets: [] });
  let err = $state('');
  let result = $state('');
  let busy = $state(false);

  /** Перечитывает остановки и тикеты. */
  async function load() {
    try {
      data = await get('/api/manual/sell-band');
      err = '';
    } catch (e) {
      err = String(e?.message ?? e);
    }
  }
  $effect(() => { tick; load(); });

  /** Команда решения 521 по ключу. */
  async function run(kind, key) {
    busy = true;
    try {
      const r = await post('/api/manual/command', { action: { [kind]: { key } } });
      result = r.details;
    } catch (e) {
      result = String(e?.message ?? e);
    }
    busy = false;
    load();
  }

  /** Тикет ключа (показанный убыток). */
  const ticket = (key) => data.tickets.find((t) => t.key === key);
</script>

{#if err}<p class="err">{err}</p>{/if}
{#if data.blocks.length}
  <section class="card">
    <h2>Коридор цены биржи — ордер не отправлен (решение 521)</h2>
    {#each data.blocks as b (b.key)}
      <div class="row">
        <p>{b.text}</p>
        <button disabled={busy} onclick={() => run('SellBandBest', b.key)}>Лучшая цена</button>
        <button disabled={busy} onclick={() => run('SellBandMarket', b.key)}>Продать по рынку</button>
        {#if ticket(b.key)}
          <p>{ticket(b.key).text}</p>
          <button disabled={busy} onclick={() => run('SellBandConfirm', b.key)}>Да, продать по рынку</button>
        {/if}
      </div>
    {/each}
    {#if result}<p class="muted">{result}</p>{/if}
    <button onclick={load}>Обновить</button>
  </section>
{/if}
