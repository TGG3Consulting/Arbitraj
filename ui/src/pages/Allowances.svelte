<!--
  Файл: ui/src/pages/Allowances.svelte
  Что делает: решение 586 (TASKS №275, вариант 2 владельца) — экран «Разрешения»: по кошельку площадки DEX список
    выданных разрешений (ERC-20 approve и разрешения внутри Permit2): монета, получатель и откуда он (настройка DEX,
    текущий и прежние исполнители кошелька, пул маршрута; «(было)» — прежнее значение из истории настроек), остаток на
    голове (в монетах; без ограничения — максимум типа или больше всего выпуска монеты), срок у Permit2, последняя сделка бота с монетой, «используется сейчас».
    «Проверить адрес» — тот же список для одного введённого получателя по всем известным монетам кошелька (ручные
    approve, адреса вне настроек). «Отозвать» — только у неиспользуемых и не нужных незавершённой сделке (hold): GET /api/venues/{id}/allowances/revoke (кому уходит транзакция, вызов, газ, цена, стоимость) → окно
    подтверждения с пределом цены газа → POST того же адреса; итог — транзакция и остаток после (уже 0 — без транзакции). Размер approve в
    сделках не меняется. Действие с деньгами — только по кнопке человека и после подтверждения в окне.
  Кто вызывает: App.svelte (меню «Ещё»).
  От чего зависит: lib/{api, dex.svelte, fmt}.js, components/{Modal, ErrorText}.svelte; GET /api/wallets,
    GET /api/venues/{id}/allowances?wallet=[&check=].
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
  let list = $state(null);
  let address = $state('');
  let checked = $state('');
  let busy = $state(false);
  let error = $state('');
  let quote = $state(null);
  let picked = $state(null);
  let done = $state(null);
  let gwei = $state('');

  const venues = $derived(Object.entries(dex.byVenue).filter(([, v]) => v.families).map(([id]) => id).sort());
  const q = $derived(`?wallet=${seg(wallet)}`);

  $effect(() => {
    get('/api/wallets').then((v) => (wallets = v.wallets ?? [])).catch((e) => (error = e.message));
  });

  // Другая площадка или кошелёк — прежний список не их: отзыв ушёл бы с нового выбора.
  $effect(() => { venue; wallet; list = null; });

  /** Список выданных разрешений кошелька на площадке (остаток на голове); check — только этот получатель. */
  async function load(check = '') {
    error = ''; done = null; busy = true; list = null; checked = check;
    const only = check ? `&check=${seg(check)}` : '';
    try { list = await get(`/api/venues/${seg(venue)}/allowances${q}${only}`); } catch (e) { error = e.message; }
    busy = false;
  }

  /** Строка → что отозвать. */
  const req = (r) => ({ kind: r.kind, token: r.token, spender: r.spender, ...(r.via ? { via: r.via } : {}) });

  /** Оценка отзыва — ничего не отправляет. */
  async function ask(r) {
    error = ''; done = null; busy = true; picked = r;
    const p = new URLSearchParams(req(r)).toString();
    try { quote = await get(`/api/venues/${seg(venue)}/allowances/revoke${q}&${p}`); gwei = toGwei(quote.gas_price_wei); } catch (e) { error = e.message; picked = null; }
    busy = false;
  }

  /** Отзыв по подтверждению: транзакция от кошелька, итог — квитанция и остаток после. */
  async function revoke() {
    error = ''; busy = true;
    try {
      const result = await post(`/api/venues/${seg(venue)}/allowances/revoke${q}`, { ...req(picked), max_gas_price_wei: toWei(gwei) });
      quote = null; picked = null;
      await load(checked);
      done = result;
    } catch (e) { error = e.message; }
    busy = false;
  }

  /** Закрыть окно подтверждения. */
  const close = () => { quote = null; picked = null; error = ''; };

  const when = (t) => (t ? new Date(t).toLocaleString('ru-RU') : '—');
  const left = (r) => (r.unlimited ? 'без ограничения' : r.coins ?? `${r.amount} (минимальные единицы)`);
  /** wei ↔ Gwei строкой, без потери точности. */
  const toGwei = (wei) => {
    const w = String(wei).padStart(10, '0');
    return `${w.slice(0, -9)}.${w.slice(-9)}`.replace(/\.?0+$/, '');
  };
  const toWei = (g) => {
    const m = /^(\d+)(?:[.,](\d{1,9}))?$/.exec(String(g).trim());
    return m ? BigInt(m[1] + (m[2] ?? '').padEnd(9, '0')).toString() : null;
  };
  const until = (s) => `${s * 1000 < Date.now() ? 'срок истёк' : 'до'} ${new Date(s * 1000).toLocaleString('ru-RU')}`;
  const now = (r) => (r.in_use ? 'используется' : r.hold ? `не используется; ${r.hold}` : 'не используется');
</script>

<h2>Разрешения кошелька</h2>
<p class="muted">Кому кошелёк разрешил списывать свои монеты (approve) и сколько осталось. Отозвать можно только
  неиспользуемые: получателя нет в текущих настройках (например, прежний исполнитель кошелька) и разрешение не нужно
  незавершённой сделке. Рабочие разрешения бот выдаёт сам при сделке.</p>
<form class="inline" onsubmit={(e) => { e.preventDefault(); load(); }}>
  <label>Площадка DEX
    <select bind:value={venue} disabled={busy}>{#each venues as v}<option value={v}>{v}</option>{/each}</select>
  </label>
  <label>Кошелёк
    <select bind:value={wallet} disabled={busy}>{#each wallets as w}<option value={w.id}>{w.name} ({w.id})</option>{/each}</select>
  </label>
  <button disabled={busy || !venue || !wallet}>{busy && !quote ? 'Читаю…' : 'Показать'}</button>
</form>
<form class="inline" onsubmit={(e) => { e.preventDefault(); load(address.trim()); }}>
  <label>Проверить адрес
    <input bind:value={address} placeholder="0x…" size="44" autocomplete="off" />
  </label>
  <button disabled={busy || !venue || !wallet || !address.trim()}>Проверить</button>
  <span class="muted">Старый исполнитель, роутер или любой адрес, которому вы сами давали approve: проверяются все
    известные монеты кошелька. Адрес роутера KyberSwap бот узнаёт только из ответа её API: после перезапуска он появится
    здесь с первой котировкой, до неё — «введён вручную».</span>
</form>
{#if !quote}<ErrorText text={error} />{/if}
{#if done}<p class={done.chain && done.left !== '0' ? 'err' : 'ok'} role="status">{done.text}</p>{/if}

{#if list}
  {#if checked}<p>Проверен адрес <code>{checked}</code>.</p>{/if}
  {#if list.rows.length === 0}<p>Выданных разрешений не найдено.</p>{:else}
    <table>
      <thead><tr><th>Монета</th><th>Получатель</th><th>Откуда</th><th>Остаток</th><th>Последняя сделка</th><th>Сейчас</th><th></th></tr></thead>
      <tbody>
        {#each list.rows as r (r.kind + r.token + r.spender + (r.via ?? ''))}
          <tr>
            <td>{r.ticker ?? ''} <code>{r.token}</code></td>
            <td><code>{r.spender}</code>{#if r.via}<br /><span class="muted">внутри Permit2 <code>{r.via}</code></span>{/if}</td>
            <td>{r.role}</td>
            <td>{left(r)}{#if r.supply_unread}<br /><span class="muted">выпуск не прочитан или равен 0 — сравнить не с чем</span>{/if}{#if r.expiration}<br /><span class="muted">{until(r.expiration)}</span>{/if}</td>
            <td>{when(r.last_used)}</td>
            <td>{now(r)}</td>
            <td>{#if !r.in_use}<button disabled={busy || !!r.hold} title={r.hold ?? ''} onclick={() => ask(r)}>Отозвать</button>{/if}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
  <p class="muted">Блок чтения: {list.block}. Проверено пар монета–получатель: {list.checked}.</p>
  {#if list.unread}<p class="err">Не ответили: {list.unread} — по этим парам остаток неизвестен.</p>{/if}
{/if}

{#if quote}
  <Modal title="Отозвать разрешение — подтверждение" onclose={close}>
    <p>Кошелёк отправит транзакцию, которая обнулит разрешение. Газ платит кошелёк.</p>
    <table>
      <tbody>
        <tr><th>Кошелёк</th><td><code>{quote.wallet}</code></td></tr>
        <tr><th>Транзакция на адрес</th><td><code>{quote.to}</code></td></tr>
        <tr><th>Вызов</th><td><code>{quote.call}</code></td></tr>
        <tr><th>Остаток сейчас</th><td>{quote.amount}</td></tr>
        <tr><th>Газ (лимит) и цена</th><td>{quote.gas}, не дороже {toGwei(quote.gas_price_wei)} Gwei</td></tr>
        <tr><th>Стоимость сейчас, не больше</th><td>{quote.cost} {quote.gas_ticker}</td></tr>
      </tbody>
    </table>
    {#if quote.amount === '0'}<p class="muted">Остаток уже 0 — транзакция не уйдёт.</p>{/if}
    <label>Предел цены газа, Gwei <input bind:value={gwei} size="12" autocomplete="off" /></label>
    <p class="muted">Лимит газа считается заново при отправке; цена выше предела — транзакция не уйдёт.</p>
    <ErrorText text={error} />
    <button disabled={busy || !toWei(gwei)} onclick={revoke}>{busy ? 'Отправляю…' : 'Подтвердить и отправить'}</button>
    <button disabled={busy} onclick={() => ask(picked)}>Оценить заново</button>
    <button disabled={busy} onclick={close}>Отмена</button>
  </Modal>
{/if}
