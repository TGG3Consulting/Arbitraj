// Решение 627: подпись «почему настройка не действует» — только у Ethereum. Имена настроек и id сети — из кода
// (src/settings/catalog, src/settings/evm_profiles.rs), не из теста. node:test.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {idleWhy} from '../src/lib/settingIdle.js';

const read=path=>readFileSync(new URL(path,import.meta.url),'utf8');
const catalog=read('../../src/settings/catalog/send.rs')+read('../../src/settings/catalog/trade.rs');
const [bound,wide,max,pause]=['exec.dex_buy_bound_max_pct','send.private_buy_min_usd','send.private_miss_max','send.private_miss_pause_s'];
const schema={dex_profiles:[{venue:'eth_dex',evm_chain_id:1},{venue:'base_dex',evm_chain_id:8453}]};
const why=(name,v,values)=>idleWhy({name},v,schema,values);

test('имена есть в каталоге', () => {
  for (const name of [bound,wide,max,pause]) assert.ok(catalog.includes(`"${name}"`),name);
  assert.match(read('../../src/settings/evm_profiles.rs'),/ETHEREUM_MAINNET: u64 = 1;/);
});

test('граница 591 без порога, предела невходов или строителей не применяется только в Ethereum', () => {
  const set=v=>({[`${bound}|Venue|${v}`]:'5'});
  assert.match(why(bound,'eth_dex',set('eth_dex')),new RegExp(wide));
  const ready={...set('eth_dex'),[`${wide}|Venue|eth_dex`]:'0.3',[`${max}|Venue|eth_dex`]:3,[`${pause}|Venue|eth_dex`]:900,
    'channel.enabled|Channel|eth_titan':true};
  assert.equal(why(bound,'eth_dex',ready),'');
  assert.match(why(bound,'eth_dex',{...ready,'channel.enabled|Channel|eth_titan':false}),/включите строителей/);
  assert.match(why(bound,'eth_dex',{...ready,[`${max}|Venue|eth_dex`]:null}),new RegExp(max));
  assert.equal(why(bound,'eth_dex',{}),'');
  for (const v of ['base_dex','bsc_dex']) assert.equal(why(bound,v,set(v)),'',v);
});

test('строители включены без предела невходов — путь не готов', () => {
  const on={'channel.enabled|Channel|eth_titan':true};
  for (const name of [max,pause]) {
    assert.match(why(name,'eth_dex',{...on,[`${name}|Venue|eth_dex`]:3}),/не готова.*открытым каналом обмен не уходит/);
    assert.equal(why(name,'eth_dex',{'channel.enabled|Channel|ethereum_public':true}),'');
    assert.equal(why(name,'base_dex',on),'');
  }
  assert.equal(why(max,'eth_dex',{...on,[`${max}|Venue|eth_dex`]:3,[`${pause}|Venue|eth_dex`]:900}),'');
});
