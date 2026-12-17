<!--
  Файл: ui/src/components/BorrowerDeploy.svelte
  Что делает: решение 566 (проект DEX↔DEX 4.5, Б3, 13) — заёмщик FlashCycle кошелька DEX в сети площадки на экране
    «Маппинг кошельков»: адрес, исполнитель внутри и версия (без версии — «не сверен», циклы займа не идут); «Развернуть
    заёмщик» → GET /api/venues/{id}/borrower/quote?wallet= (газ, цена, стоимость, кошелёк, nonce, будущий адрес, SHA-256
    кода заёмщика вместе с исполнителем, solc, обёртка) → окно подтверждения → POST /api/venues/{id}/borrower/deploy
    {sha256, wnative}; после блока бот сверяет код и владельцев и сам записывает адрес у кошелька. Предупреждение
    quote.warning — запрет (кошелёк привязан к строке не DEX ↔ DEX — Б3; нет записи живой симуляции заёмщика сети;
    исполнитель не принят) — «Подтвердить и отправить» недоступна. «Проверить подключение» заёмщика — POST
    /api/check/borrower/{venue}?wallet=; «Снять» и «Записать после проверки» — PUT /api/wallets/{id}/borrower
    {venue, address}. Действие с деньгами — только по кнопке человека и после подтверждения в окне.
  Кто вызывает: components/WalletRow.svelte (одна площадка DEX), components/WalletChain.svelte (сеть кошелька).
  От чего зависит: lib/api.js, components/{Modal, ErrorText, CheckConnection}.svelte.
  Настройки: нет (адрес заёмщика — у кошелька; кредиторы — dex_dex.lenders на вкладке сети).
-->
<script>
  import { get, post, put, seg } from '../lib/api.js';
  import Modal from './Modal.svelte';
  import ErrorText from './ErrorText.svelte';
  import CheckConnection from './CheckConnection.svelte';

  /** venue — площадка DEX сети; wallet — id кошелька; flash — запись заёмщика этой сети (w.flash[venue]) или null. */
  let { venue, wallet, flash = null, ondone } = $props();
  const q = $derived(`?wallet=${seg(wallet)}`);
  let quote = $state(null);
  let done = $state(null);
  let busy = $state(false);
  let error = $state('');
  let addr = $state('');

  /** Оценка развёртывания — ничего не отправляет. */
  async function ask() {
    error = ''; done = null; busy = true;
    try { quote = await get(`/api/venues/${seg(venue)}/borrower/quote${q}`); } catch (e) { error = e.message; }
    busy = false;
  }

  /** Отправка транзакции создания с хешем и обёрткой, которые человек видел в окне. */
  async function deploy() {
    error = ''; busy = true;
    try {
      done = await post(`/api/venues/${seg(venue)}/borrower/deploy${q}`, { sha256: quote.bytecode_sha256, wnative: quote.wnative });
      quote = null;
      ondone?.();
    } catch (e) { error = e.message; }
    busy = false;
  }

  /** Записать или снять адрес заёмщика (без сверки — не допущен до «Проверить подключение»). */
  async function setAddr(address) {
    error = '';
    try { await put(`/api/wallets/${seg(wallet)}/borrower`, { venue, address }); ondone?.(); } catch (e) { error = e.message; }
  }
</script>

<p>Заёмщик FlashCycle (режим займа DEX ↔ DEX):
  {#if flash}<code>{flash.borrower}</code>
    {#if flash.version}<span class="ok">сверен: исполнитель <code>{flash.executor}</code> {flash.version}</span>{:else}<span class="warn-text">не сверен — нажмите «Проверить подключение» заёмщика</span>{/if}
    <button onclick={() => setAddr(null)}>Снять</button>
  {:else}не развёрнут в этой сети{/if}
</p>
<button disabled={busy} onclick={ask}>{busy && !quote ? 'Считаю…' : 'Развернуть заёмщик'}</button>
<CheckConnection url={`/api/check/borrower/${encodeURIComponent(venue)}${q}`} />
<form class="inline" onsubmit={(e) => { e.preventDefault(); setAddr(addr); addr = ''; }}>
  <input bind:value={addr} placeholder="адрес уже развёрнутого заёмщика (0x…)" />
  <button disabled={!addr}>Записать после проверки</button>
</form>
<ErrorText text={error} />
{#if done}<p class={done.code_ok ? 'ok' : 'err'} role="status">{done.text}</p>{/if}

{#if quote}
  <Modal title="Развернуть заёмщик FlashCycle — подтверждение" onclose={() => (quote = null)}>
    <p>Кошелёк отправит транзакцию создания заёмщика (внутри — свой исполнитель) и станет его владельцем. Кошелёк с заёмщиком — только для DEX ↔ DEX. После блока отменить нельзя.</p>
    <table>
      <tbody>
        <tr><th>Кошелёк (владелец)</th><td><code>{quote.wallet}</code></td></tr>
        <tr><th>Площадка DEX</th><td><code>{quote.venue}</code></td></tr>
        <tr><th>Адрес заёмщика (при nonce {quote.nonce})</th><td><code>{quote.address}</code></td></tr>
        <tr><th>Газ (лимит) и цена</th><td>{quote.gas}, {quote.gas_price_wei} wei</td></tr>
        <tr><th>Стоимость в нативной монете</th><td>{quote.cost_bnb}</td></tr>
        <tr><th>Код</th><td>{quote.bytecode_len} байт, SHA-256 <code>{quote.bytecode_sha256}</code>, solc {quote.solc}</td></tr>
        <tr><th>Обёртка нативной монеты</th><td><code>{quote.wnative}</code> (в исполнитель внутри; сменить нельзя)</td></tr>
      </tbody>
    </table>
    {#if quote.note}<p class="muted">{quote.note}</p>{/if}
    {#if quote.warning}<p class="warn-text">{quote.warning}</p>{/if}
    <button disabled={busy || !!quote.warning} title={quote.warning ?? ''} onclick={deploy}>{busy ? 'Отправляю…' : 'Подтвердить и отправить'}</button>
    <button disabled={busy} onclick={() => (quote = null)}>Отмена</button>
  </Modal>
{/if}
