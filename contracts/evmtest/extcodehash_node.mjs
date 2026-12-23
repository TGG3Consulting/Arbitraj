// Файл: contracts/evmtest/extcodehash_node.mjs
// Что делает: решение 583 (Т-и) — тот же запрос, что шлёт бот (src/venues/bsc_dex/check/facts_disk.rs hashes): eth_call с
//   подменой кода (stateOverride, код HASHER) на настоящих узлах Ethereum, блок закреплён (finalized первого узла).
//   Адреса: пять пулов (Uniswap V2 и V3, SushiSwap V2, PancakeSwap V3), PoolManager V4, Universal Router и Permit2 из
//   config/first_run_dex.json, счёт без кода. Ожидание — независимо от HASHER: keccak256(eth_getCode) на том же блоке.
//   Проверяется: ответ каждого узла совпал с ожиданием и друг с другом, chainId = 1. Запись —
//   tests/data/lowload_583_hasher/node_ethereum.json (её читает tests/lowload_583_review.rs).
// Кто вызывает: человек или агент: `node extcodehash_node.mjs <куда писать> <узел 1> <узел 2> …` (только чтение, без ключей).
// От чего зависит: ethereum-cryptography (keccak256). Настройки: нет.

import { writeFileSync } from 'node:fs';
import { keccak256 } from 'ethereum-cryptography/keccak.js';

const HASHER = '0x60005b8036111560155780353f81526020016002565b6000f3';
const TO = '0x00000000000000000000000000000000000c0de5';
const LIST = {
  'Uniswap V3 USDC/WETH 0,05 %': '0x88e6a0c2ddd26feeb64f039a2c41296fcb3f5640',
  'Uniswap V3 WETH/USDT 0,3 %': '0x4e68ccd3e89f51c3074ca5072bbac773960dfa36',
  'Uniswap V2 USDC/WETH': '0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc',
  'SushiSwap V2 USDC/WETH': '0x397ff1542f962076d0bfe58ea045ffa2d347aca0',
  'PancakeSwap V3 USDC/WETH 0,05 %': '0x1ac1a8feaaea1900c4166deeed0c11cc10669d36',
  'PoolManager V4': '0x000000000004444c5dc75cb358380d2e3de08a90',
  'Universal Router 2.1.2': '0x23617e59a5925b2a4bf75d73ff6711cd0b29de85',
  Permit2: '0x000000000022d473030f116ddee9f6b43ac78ba3',
  'счёт без кода (адрес вызова + 1)': '0x00000000000000000000000000000000000c0de6',
};
const [out, ...urls] = process.argv.slice(2);
const hex = (b) => '0x' + Buffer.from(b).toString('hex');
async function rpc(url, method, params) {
  const r = await fetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
  });
  const v = await r.json();
  if (v.error || v.result === undefined) throw new Error(`${url} ${method}: ${JSON.stringify(v.error ?? v)}`);
  return v.result;
}
const list = Object.values(LIST);
const block = await rpc(urls[0], 'eth_getBlockByNumber', ['finalized', false]);
const input = '0x' + list.map((a) => a.slice(2).padStart(64, '0')).join('');
const params = [{ to: TO, input }, block.number, { [TO]: { code: HASHER } }];
const codes = [];
for (const a of list) codes.push(await rpc(urls[0], 'eth_getCode', [a, block.number]));
const got = [];
for (const u of urls) {
  if ((await rpc(u, 'eth_chainId', [])) !== '0x1') throw new Error(`${u}: не Ethereum`);
  got.push(await rpc(u, 'eth_call', params));
}
// Счёт без кода и баланса не существует — EXTCODEHASH 0 (EIP-1052); у счёта с кодом — keccak256(код).
const expected = codes.map((c) => (c === '0x' ? '0x' + '0'.repeat(64) : hex(keccak256(Buffer.from(c.slice(2), 'hex')))));
const words = list.map((_, i) => '0x' + got[0].slice(2 + i * 64, 2 + (i + 1) * 64));
if (new Set(got).size !== 1) throw new Error('узлы ответили по-разному');
words.forEach((w, i) => {
  if (w !== expected[i]) throw new Error(`${list[i]}: ${w}, ожидалось ${expected[i]}`);
});
const record = {
  note: 'настоящие узлы Ethereum, eth_call с подменой кода на закреплённом блоке — contracts/evmtest/extcodehash_node.mjs (решение 583, Т-и)',
  nodes: urls,
  chain_id: 1,
  block: { number: block.number, hash: block.hash, timestamp: block.timestamp },
  names: Object.keys(LIST),
  addresses: list,
  code_bytes: codes.map((c) => (c.length - 2) / 2),
  params,
  expected,
  returned: got[0],
};
writeFileSync(out, JSON.stringify(record, null, 1) + '\n');
console.log(`блок ${Number(block.number)}: ${list.length} адресов, узлов ${urls.length} — всё совпало`);
