<!--
  Файл: ui/src/pages/Allowances.svelte
  Что делает: решение 586 (TASKS №275, вариант 2 владельца) — экран «Разрешения»: по кошельку площадки DEX список
    выданных разрешений (ERC-20 approve и разрешения внутри Permit2): монета, получатель и откуда он (настройка DEX,
    исполнитель, пул маршрута; «(было)» — прежнее значение из истории настроек), остаток на голове (без ограничения —
    максимум типа), срок у Permit2, последняя сделка бота с монетой, «используется сейчас». «Отозвать» — только у
    неиспользуемых: GET /api/venues/{id}/allowances/revoke (кому уходит транзакция, вызов, газ, цена, стоимость) → окно
    подтверждения → POST того же адреса; итог — транзакция и остаток после (уже 0 — без транзакции). Размер approve в
    сделках не меняется. Действие с деньгами — только по кнопке человека и после подтверждения в окне.
  Кто вызывает: App.svelte (меню «Ещё»).
  От чего зависит: lib/{api, dex.svelte, fmt}.js, components/{Modal, ErrorText}.svelte; GET /api/wallets,
    GET /api/venues/{id}/allowances?wallet=.
  Настройки: нет (список — по настройкам DEX и истории сделок; чтение — dex.multicall3).
-->
<script>
  import { get, post, seg } from '../lib/api.js';
  import { dex } from '../lib/dex.svelte.js';
  import Modal from '../components/Modal.svelte';
  import ErrorText from '../components/ErrorText.svelte';

  let wallets = $state([]);
  let venue = $state('');
  let wallet = $state('');
  let rows = $state(null);
  let busy = $state(false);
  let error = $state('');
  let quote = $state(null);
  let picked = $state(null);
  let done = $state(null);

  const venues = $derived(Object.entries(dex.byVenue).filter(([, v]) => v.families).map(([id]) => id).sort());
  const q = $derived(`?wallet=${seg(wallet)}`);

  $effect(() => {
    get('/api/wallets').then((v) => (wallets = v.wallets ?? [])).catch((e) => (error = e.message));
  });

  /** Список выданных разрешений кошелька на площадке (остаток на голове). */
  async function load() {
    error = ''; done = null; busy = true; rows = null;
    try { rows = await get(`/api/venues/${seg(venue)}/allowances${q}`); } catch (e) { error = e.message; }
    busy = false;
  }

  /** Строка → что отозвать. */
  const req = (r) => ({ kind: r.kind, token: r.token, spender: r.spender, ...(r.via ? { via: r.via } : {}) });

  /** Оценка отзыва — ничего не отправляет. */
  async function ask(r) {
    error = ''; done = null; busy = true; picked = r;
    const p = new URLSearchParams(req(r)).toString();
    try { quote = await get(`/api/venues/${seg(venue)}/allowances/revoke${q}&${p}`); } catch (e) { error = e.message; picked = null; }
    busy = false;
  }

  /** Отзыв по подтверждению: транзакция от кошелька, итог — квитанция и остаток после. */
  async function revoke() {
    error = ''; busy = true;
    try {
      done = await post(`/api/venues/${seg(venue)}/allowances/revoke${q}`, req(picked));
      quote = null; picked = null;
      await load();
    } catch (e) { error = e.message; }
    busy = false;
  }

  const when = (t) => (t ? new Date(t).toLocaleString('ru-RU') : '—');
  const left = (r) => (r.unlimited ? 'без ограничения' : r.amount);
  const until = (s) => (s ? new Date(s * 1000).toLocaleString('ru-RU') : '');
</script>

<h2>Разрешения кошелька</h2>
<p class="muted">Кому кошелёк разрешил списывать свои монеты (approve) и сколько осталось. Отозвать можно только
  неиспользуемые: получатель, которого нет в текущих настройках. Рабочие разрешения бот выдаёт сам при сделке.</p>
<form class="inline" onsubmit={(e) => { e.preventDefault(); load(); }}>
  <label>Площадка DEX
    <select bind:value={venue}>{#each venues as v}<option value={v}>{v}</option>{/each}</select>
  </label>
  <label>Кошелёк
    <select bind:value={wallet}>{#each wallets as w}<option value={w.id}>{w.name} ({w.id})</option>{/each}</select>
  </label>
  <button disabled={busy || !venue || !wallet}>{busy && !quote ? 'Читаю…' : 'Показать'}</button>
</form>
<ErrorText text={error} />
{#if done}<p class={done.chain && done.left !== '0' ? 'err' : 'ok'} role="status">{done.text}</p>{/if}

{#if rows}
  {#if rows.length === 0}<p>Выданных разрешений не найдено (блок чтения — голова сети).</p>{:else}
    <table>
      <thead><tr><th>Монета</th><th>Получатель</th><th>Откуда</th><th>Остаток</th><th>Последняя сделка</th><th>Сейчас</th><th></th></tr></thead>
      <tbody>
        {#each rows as r (r.kind + r.token + r.spender + (r.via ?? ''))}
          <tr>
            <td>{r.ticker ?? ''} <code>{r.token}</code></td>
            <td><code>{r.spender}</code>{#if r.via}<br /><span class="muted">внутри Permit2 <code>{r.via}</code></span>{/if}</td>
            <td>{r.role}</td>
            <td>{left(r)}{#if r.expiration}<br /><span class="muted">до {until(r.expiration)}</span>{/if}</td>
            <td>{when(r.last_used)}</td>
            <td>{r.in_use ? 'используется' : 'не используется'}</td>
            <td>{#if !r.in_use}<button disabled={busy} onclick={() => ask(r)}>Отозвать</button>{/if}</td>
          </tr>
        {/each}
      </tbody>
    </table>
    <p class="muted">Блок чтения: {rows[0].block}.</p>
  {/if}
{/if}

{#if quote}
  <Modal title="Отозвать разрешение — подтверждение" onclose={() => { quote = null; picked = null; }}>
    <p>Кошелёк отправит транзакцию, которая обнулит разрешение. Газ платит кошелёк.</p>
    <table>
      <tbody>
        <tr><th>Кошелёк</th><td><code>{quote.wallet}</code></td></tr>
        <tr><th>Транзакция на адрес</th><td><code>{quote.to}</code></td></tr>
        <tr><th>Вызов</th><td><code>{quote.call}</code></td></tr>
        <tr><th>Остаток сейчас</th><td>{quote.amount}</td></tr>
        <tr><th>Газ (лимит) и цена</th><td>{quote.gas}, {quote.gas_price_wei} wei</td></tr>
        <tr><th>Стоимость</th><td>{quote.cost} {quote.gas_ticker}</td></tr>
      </tbody>
    </table>
    {#if quote.amount === '0'}<p class="muted">Остаток уже 0 — транзакция не уйдёт.</p>{/if}
    <button disabled={busy} onclick={revoke}>{busy ? 'Отправляю…' : 'Подтвердить и отправить'}</button>
    <button disabled={busy} onclick={() => { quote = null; picked = null; }}>Отмена</button>
  </Modal>
{/if}
