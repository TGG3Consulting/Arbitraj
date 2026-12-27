<!--
  Файл: ui/src/components/ModuleReserve.svelte
  Что делает: решение 704 — запас ETH модуля EtherVista. Роутер EtherVista берёт плату за продажу вперёд: модуль платит её
    из запаса и каждой продажей восстанавливает; без запаса продажи нет. «Показать запас» → GET
    /api/venues/{id}/module/reserve?wallet=&dex=; «Внести» и «Забрать» → окно подтверждения с пределом цены газа → POST
    {dex, amount_wei, take, max_gas_price_wei}. Действие с деньгами — только по кнопке человека.
  Кто вызывает: components/BotModuleDeploy.svelte. От чего зависит: lib/{api, moduleDeploy}.js, components/{Modal, ErrorText}.svelte.
-->
<script>
  import { get, post, seg } from '../lib/api.js';
  import { coinToWei, toCoin, toWei } from '../lib/moduleDeploy.js';
  import Modal from './Modal.svelte';
  import ErrorText from './ErrorText.svelte';

  /** id — DEX; venue — площадка DEX сети; wallet — кошелёк, выбранный в карточке модуля. */
  let { id, venue, wallet } = $props();
  let have = $state(null);
  let amount = $state('0.02');
  let gwei = $state('');
  /** null — окна нет; 'in' — внести, 'out' — забрать. */
  let ask = $state(null);
  let done = $state('');
  let error = $state('');
  let busy = $state(false);

  const url = $derived(`/api/venues/${seg(venue)}/module/reserve?wallet=${seg(wallet)}`);
  // Кошелёк сменили — прежний ответ не про него.
  $effect(() => { wallet; have = null; ask = null; });

  async function run(fn) {
    error = ''; done = ''; busy = true;
    try { await fn(); } catch (e) { error = e.message; }
    busy = false;
  }

  const show = () => run(async () => { have = await get(`${url}&dex=${seg(id)}`); });

  const send = () => run(async () => {
    const r = await post(url, { dex: id, amount_wei: coinToWei(amount), take: ask === 'out', max_gas_price_wei: toWei(gwei) });
    ask = null;
    done = r.text;
    have = await get(`${url}&dex=${seg(id)}`);
  });
</script>

<p><strong>Запас ETH модуля</strong> <span class="muted">— из него платится сбор EtherVista при продаже; продажа его восстанавливает. Без запаса бот только покупает на этой DEX, продать не может.</span></p>
<button disabled={busy || !wallet} onclick={show}>{busy && !ask ? 'Читаю…' : 'Показать запас'}</button>
{#if have}
  <p>Сейчас: <strong>{toCoin(have.balance_wei)} {have.gas_ticker}</strong>. Владелец запаса <code>{have.owner}</code>{have.mine ? ' — выбранный кошелёк.' : ' — другой кошелёк: выберите его, чтобы внести или забрать.'}</p>
  {#if have.mine}
    <label>Сумма, {have.gas_ticker} <input bind:value={amount} size="10" autocomplete="off" /></label>
    <button disabled={busy || !coinToWei(amount)} onclick={() => { error = ''; ask = 'in'; }}>Внести</button>
    <button disabled={busy || !coinToWei(amount)} onclick={() => { error = ''; ask = 'out'; }}>Забрать</button>
  {/if}
{/if}
{#if !ask}<ErrorText text={error} />{/if}
{#if done}<p class="ok" role="status">{done}</p>{/if}

{#if ask}
  <Modal title={ask === 'in' ? 'Внести запас — подтверждение' : 'Забрать запас — подтверждение'} onclose={() => (ask = null)}>
    <p>Кошелёк отправит транзакцию на модуль <code>{have.module}</code>: {ask === 'in' ? 'внести' : 'забрать'} <strong>{amount} {have.gas_ticker}</strong>.</p>
    <label>Предел цены газа, Gwei <input bind:value={gwei} size="12" autocomplete="off" /></label>
    <p class="muted">Цена выше предела — транзакция не уйдёт.</p>
    <ErrorText text={error} />
    <button disabled={busy || !toWei(gwei)} onclick={send}>{busy ? 'Отправляю…' : 'Подтвердить и отправить'}</button>
    <button disabled={busy} onclick={() => (ask = null)}>Отмена</button>
  </Modal>
{/if}
