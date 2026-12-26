// Решение 670: кнопка «Беру на себя» у закрытой продажи — только пока монета продаётся в Ethereum. node:test.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {canTake,waitsWithdraw} from '../src/lib/closedTake.js';

const read=path=>readFileSync(new URL(path,import.meta.url),'utf8');
const schema={dex_profiles:[{venue:'eth_dex',evm_chain_id:1},{venue:'base_dex',evm_chain_id:8453}]};

test('имена команды, поля и шага — из кода', () => {
  assert.match(read('../../src/core/types/control.rs'),/ClosedTake \{ deal_id: String \}/);
  assert.match(read('../../src/core/deal.rs'),/pub builder_wait: bool/);
  assert.match(read('../../src/core/deal.rs'),/^ {4}Selling,/m);
});

test('только идущая продажа Ethereum', () => {
  assert.equal(canTake({at:'eth_dex',step:'Selling'},schema,{}),true);
  assert.equal(canTake({at:'eth_dex',step:'Stuck',builder_wait:true},schema,{}),true);
  for (const deal of [{at:'eth_dex',step:'Transfer'},{at:'eth_dex',step:'Closed'},{at:'base_dex',step:'Selling'},{at:'mexc',step:'Selling'}]) {
    assert.equal(canTake(deal,schema,{}),false,JSON.stringify(deal));
  }
  assert.equal(canTake({at:'my_dex',step:'Selling'},schema,{'dex.evm_chain_id|Venue|my_dex':1}),true);
});

test('решение 685: ожидание открытия вывода — до своего срока и только у застрявшей', () => {
  assert.match(read('../../src/core/deal.rs'),/pub withdraw_closed: Option<Box</);
  assert.match(read('../../src/core/withdraw_closed.rs'),/pub until: Option<DateTime<Utc>>/);
  const now=Date.parse('2026-12-26T10:00:00Z');
  const deal={at:'bingx',step:'Stuck',withdraw_closed:{again:true,until:'2026-12-26T10:00:01.123456789Z'}};
  assert.equal(waitsWithdraw(deal,now),true);
  assert.equal(waitsWithdraw(deal,now+2000),false);
  assert.equal(waitsWithdraw({...deal,step:'Selling'},now),false);
  for (const mark of [undefined,{again:true}]) assert.equal(waitsWithdraw({...deal,withdraw_closed:mark},now),false);
});
