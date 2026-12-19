# Запись решения 581 (LLAMMA): одно чтение на блоке H через публичный узел Ethereum (только чтение).
import json,sys,gzip,hashlib
from rpc import *
V1=['0xafca625321df8d6a068bdd8f1585d489d2acf11b','0x8eede294459efaff55d580bc95c98306ab03f0c8',
    '0x90d1d11254fa67e499d2791460b2139b76ab2bf5','0xed325262f54b2987e74436f4556a27f748146da1']
OTHER=['0x136e783846ef68c8bd00a3369f787df8d683a696','0xbf6f64b741164c26023f97faaea8e02453c27442']
SLOTS={'fee':2,'admin_fee':3,'rate':4,'rate_time':5,'rate_mul':6,'active_band':7,'min_band':8,'max_band':9,
       'old_p_o':12,'old_dfee':13,'prev_p_o_time':14}
def s256(v): return v-2**256 if v>=2**255 else v
H=int(rpc('eth_blockNumber',[]),16)-4
blk=rpc('eth_getBlockByNumber',[hex(H),False]); tag={'blockHash':blk['hash'],'requireCanonical':True}
out={'source':'https://ethereum-rpc.publicnode.com (только чтение)','block':H,'hash':blk['hash'],
     'timestamp':int(blk['timestamp'],16),'amms':[],'other':[]}
for a in OTHER:
    out['other'].append({'amm':a,'code':rpc('eth_getCode',[a,tag])})
for a in V1:
    r={'amm':a,'code':rpc('eth_getCode',[a,tag])}
    sl=batch([('eth_getStorageAt',[a,hex(v),tag]) for v in SLOTS.values()])
    r['slots']={n:sl[i] for i,n in enumerate(SLOTS)}
    tail=bytes.fromhex(r['code'][2:])[-416:]
    oracle='0x'+tail[384+12:416].hex()
    g=batch([call(oracle,sel('price()'),tag),call(a,sel('price_oracle()'),tag),call(a,sel('dynamic_fee()'),tag),
             call(a,sel('get_base_price()'),tag),call(a,sel('get_rate_mul()'),tag),
             call(a,sel('coins(uint256)')+enc_u(0),tag),call(a,sel('coins(uint256)')+enc_u(1),tag)])
    r['oracle']=oracle; r['price']=g[0]
    r['getters']={'price_oracle':g[1],'dynamic_fee':g[2],'get_base_price':g[3],'get_rate_mul':g[4]}
    coins=['0x'+g[5][-40:],'0x'+g[6][-40:]]
    dec=[int(x,16) for x in batch([call(c,sel('decimals()'),tag) for c in coins])]
    r['coins']=coins; r['decimals']=dec
    ab=s256(int(r['slots']['active_band'],16)); lo=max(s256(int(r['slots']['min_band'],16)),ab-50); hi=min(s256(int(r['slots']['max_band'],16)),ab+50)
    reqs=[]
    for n in range(lo,hi+1):
        reqs+= [call(a,sel('bands_x(int256)')+enc_u(n),tag),call(a,sel('bands_y(int256)')+enc_u(n),tag)]
    reqs.append(call(a,sel('p_oracle_up(int256)')+enc_u(ab),tag))
    b=batch(reqs)
    r['first_band']=lo; r['bands']=[[b[2*i],b[2*i+1]] for i in range(hi-lo+1)]; r['p_oracle_up_active']=b[-1]
    pts=[]
    for side in (0,1):
        d=dec[side]
        qs=[10**max(d-k,0) for k in range(-7,7)]
        res=batch([call(a,sel('get_dxdy(uint256,uint256,uint256)')+enc_u(side)+enc_u(1-side)+enc_u(q),tag) for q in qs])
        pts.append([[str(q),x] for q,x in zip(qs,res)])
    r['get_dxdy']=pts
    out['amms'].append(r)
    print(a, 'active',ab,'bands',lo,hi, file=sys.stderr)
raw=json.dumps(out,sort_keys=True).encode()
name=f'/tmp/qa_ll/llamma_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f: f.write(raw)
print(name, hashlib.sha256(open(name,'rb').read()).hexdigest())
