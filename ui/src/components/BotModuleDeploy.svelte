<!--
  Файл: ui/src/components/BotModuleDeploy.svelte
  Что делает: решение 610 — модуль рынка, который размещает кошелёк бота (виды lib/moduleDeploy.js BOT_MODULES): без
    своего модуля DEX не подключается. «Оценить размещение» → GET /api/venues/{id}/module?wallet=&dex= (аргументы
    конструктора из справочника сети, газ, цена, стоимость, будущий адрес, SHA-256, хеш кода в сети) → окно подтверждения
    с пределом цены газа (стоимость пересчитывается по нему, плата L1 — отдельной строкой) → POST {dex, sha256, max_gas_price_wei}; после блока бот сверяет код и сам записывает dex.router и
    dex.module_runtime_hashes. «Записать после проверки» — PUT {dex, address}: модуль уже стоит в сети (исход отправки был
    неизвестен). Действие с деньгами — только по кнопке человека и после подтверждения в окне.
  Кто вызывает: components/DexFamilies.svelte. От чего зависит: lib/{api, settings.svelte, moduleDeploy}.js,
    components/{Modal, ErrorText, ModuleReserve}.svelte, GET /api/wallets. Настройки: показывает dex.kind, dex.router.
  Решения 704, 705: EtherVista и Ring торгуют и до размещения; запись модуля меняет их dex.kind.
-->
<script>
  import { get, post, put, seg } from '../lib/api.js';
  import { store } from '../lib/settings.svelte.js';
  import { BEFORE_MODULE, costOf, hasReserve, placedModule, reserveShown, toCoin, toGwei, toWei } from '../lib/moduleDeploy.js';
  import Modal from './Modal.svelte';
  import ErrorText from './ErrorText.svelte';
  import ModuleReserve from './ModuleReserve.svelte';

  /** id — DEX (область «DEX»); venue — площадка DEX сети. */
  let { id, venue } = $props();
  let wallets = $state([]);
  let wallet = $state('');
  let quote = $state(null);
  let gwei = $state('');
  let address = $state('');
  let done = $state(null);
  let busy = $state(false);
  let error = $state('');

  const kind = $derived(store.values['dex.kind|Dex|' + id]);
  const router = $derived(store.values['dex.router|Dex|' + id]);
  const placed = $derived(placedModule(kind, router, store.values['dex.quoter|Dex|' + id]));
  const reserve = $derived(reserveShown(kind, router));
  /** Решения 704, 705: DEX торгует и без модуля, но круги исполнителя её не берут. */
  const optional = $derived(Object.hasOwn(BEFORE_MODULE, kind ?? ''));
  /** Стоимость при пределе, который сейчас в поле. */
  const cost = $derived(quote && costOf(quote.gas, gwei, quote.l1_fee_wei));
  const url = $derived(`/api/venues/${seg(venue)}/module?wallet=${seg(wallet)}`);

  /** Список кошельков — при открытии блока. */
  async function open(e) {
    if (!e.currentTarget.open || wallets.length) return;
    try { wallets = (await get('/api/wallets')).wallets ?? []; } catch (err) { error = err.message; }
  }

  async function run(fn) {
    error = ''; done = null; busy = true;
    try { await fn(); } catch (e) { error = e.message; }
    busy = false;
  }

  /** Оценка — ничего не отправляет. */
  const ask = () => run(async () => {
    quote = await get(`${url}&dex=${seg(id)}`);
    gwei = toGwei(quote.gas_price_wei);
  });

  /** Размещение с хешем данных и пределом, которые человек видел в окне. */
  const deploy = () => run(async () => {
    done = await post(url, { dex: id, sha256: quote.sha256, max_gas_price_wei: toWei(gwei) });
    quote = null;
  });

  /** Модуль уже стоит по адресу: сверка кода и запись. */
  const record = () => run(async () => {
    done = await put(url, { dex: id, address });
    address = '';
  });
</script>

<details ontoggle={open}>
  <summary>Модуль рынка {placed ? '' : optional ? '— не размещён, DEX не торгует в кругах исполнителя' : '— не размещён, DEX не подключится'}</summary>
  {#if optional}<p class="muted">После размещения бот сам сменит <code>dex.kind</code> на <code>{BEFORE_MODULE[kind]}</code> — и DEX войдёт в круги DEX ↔ DEX (исполнитель версии 5 и выше).{#if hasReserve(BEFORE_MODULE[kind])} Затем внесите запас ETH на модуль: им распоряжается только кошелёк, который разместил модуль.{/if}</p>{/if}
  {#if placed}<p>Записан <code>{placed}</code>. Чтобы разместить новый, {reserve ? 'сначала заберите запас ETH (ниже), потом ' : ''}очистите <code>dex.router</code>.</p>{/if}
  {#if reserve}<p class="warn-text">Запас ETH лежит на модуле. Пока он там, не меняйте <code>dex.router</code> и <code>dex.module_runtime_hashes</code>: без них бот не найдёт модуль, чтобы вернуть деньги.</p>{/if}
  <label>Кошелёк
    <select bind:value={wallet} disabled={busy}><option value="">— выберите —</option>{#each wallets as w}<option value={w.id}>{w.name} ({w.id})</option>{/each}</select>
  </label>
  <button disabled={busy || !wallet || !!placed} onclick={ask}>{busy && !quote ? 'Считаю…' : 'Оценить размещение'}</button>
  <form class="inline" onsubmit={(e) => { e.preventDefault(); record(); }}>
    <input bind:value={address} placeholder="адрес уже размещённого модуля (0x…)" />
    <button disabled={busy || !wallet || !address.trim() || !!placed}>Записать после проверки</button>
  </form>
  {#if !quote}<ErrorText text={error} />{/if}
  {#if reserve}<ModuleReserve {id} {venue} {wallet} />{/if}
  {#if done}<p class={done.saved ? 'ok' : 'err'} role="status">{done.text}</p>{/if}
</details>

{#if quote}
  <Modal title="Разместить модуль — подтверждение" onclose={() => (quote = null)}>
    <p>Кошелёк отправит транзакцию создания контракта. Модуль навсегда привязан к адресам ниже; после блока отменить нельзя.</p>
    <table>
      <tbody>
        <tr><th>Модуль</th><td>{quote.module} для DEX <code>{quote.dex}</code></td></tr>
        <tr><th>Сеть</th><td>{venue}, chainId {quote.chain_id}</td></tr>
        <tr><th>Кошелёк</th><td><code>{quote.wallet}</code></td></tr>
        <tr><th>Адрес модуля (при nonce {quote.nonce})</th><td><code>{quote.address}</code></td></tr>
        {#each quote.args as a}
          <tr><th>Аргумент {a.name}</th><td><code>{a.value}</code> <span class="muted">{a.from}</span></td></tr>
        {/each}
        <tr><th>Газ (лимит) и цена сейчас</th><td>{quote.gas}, {toGwei(quote.gas_price_wei)} Gwei</td></tr>
        <tr><th>Стоимость при вашем пределе, не больше</th><td>{cost ? `${cost} ${quote.gas_ticker}` : '— предел не задан'}</td></tr>
        {#if quote.l1_fee_wei}
          <tr><th>В том числе плата L1</th><td>{toCoin(quote.l1_fee_wei)} {quote.gas_ticker} — предел не покрывает плату L1: сеть спишет её отдельно, по своей цене</td></tr>
        {/if}
        <tr><th>Данные транзакции</th><td>{quote.bytecode_len} байт, SHA-256 <code>{quote.sha256}</code>, solc {quote.solc}</td></tr>
        <tr><th>Хеш кода в сети</th><td><code>{quote.runtime_hash}</code></td></tr>
      </tbody>
    </table>
    {#if quote.note}<p class="warn-text">{quote.note}. Модуль разместится, но торговать DEX не начнёт.</p>{/if}
    <label>Предел цены газа, Gwei <input bind:value={gwei} size="12" autocomplete="off" /></label>
    <p class="muted">Цена выше предела — транзакция не уйдёт.</p>
    <ErrorText text={error} />
    <button disabled={busy || !toWei(gwei)} onclick={deploy}>{busy ? 'Отправляю…' : 'Подтвердить и отправить'}</button>
    <button disabled={busy} onclick={ask}>Оценить заново</button>
    <button disabled={busy} onclick={() => (quote = null)}>Отмена</button>
  </Modal>
{/if}
