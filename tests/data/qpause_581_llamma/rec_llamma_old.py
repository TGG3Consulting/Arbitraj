# Запись решения 581 (LLAMMA): одно чтение на блоке H через публичный узел Ethereum (только чтение).
import json,sys,gzip,hashlib
from rpc import *
# Классы старой математики (решение 581, LLAMMA): 0.3.9 (раскладка v1, оракул в хвосте 384), 0.3.7 (оракул — слот 12).
V1=[('0xbf6f64b741164c26023f97faaea8e02453c27442',416,'v2'),('0x63791be4985992580f84dae105bcc0e15c282d1f',416,'v2'),('0x0b7e89ea00d57454f28198c4bf7575c269e72971',416,'v2'),('0xfa96ad0a9e64261db86950e2da362f5572c5c6fd',416,False),('0xf9bd9da2427a50908c4c6d1599d8e62837c2bcb0',416,False),
    ('0x136e783846ef68c8bd00a3369f787df8d683a696',384,True),('0x37417b2238aa52d0dd2d6252d989e728e8f706e4',384,True),
    ('0xe0438eb3703bf871e31ce639bd351109c88666ea',384,True),('0x1681195c176239ac5e72d9aebacf5b2492e0c4ee',384,True)]
OTHER=[]
S_V1={'fee':2,'admin_fee':3,'rate':4,'rate_time':5,'rate_mul':6,'active_band':7,'min_band':8,'max_band':9,
       'old_p_o':12,'old_dfee':13,'prev_p_o_time':14}
S_V2={'fee':1,'rate':2,'rate_time':3,'rate_mul':4,'active_band':5,'min_band':6,'max_band':7,'price_oracle_contract':8,'old_p_o':9,'old_dfee':10,'prev_p_o_time':11}
S_37=dict(S_V1,price_oracle_contract=12,old_p_o=13,old_dfee=14,prev_p_o_time=15)
def s256(v): return v-2**256 if v>=2**255 else v
H=int(rpc('eth_blockNumber',[]),16)-4
blk=rpc('eth_getBlockByNumber',[hex(H),False]); tag={'blockHash':blk['hash'],'requireCanonical':True}
out={'source':'https://ethereum-rpc.publicnode.com (только чтение)','block':H,'hash':blk['hash'],
     'timestamp':int(blk['timestamp'],16),'amms':[],'other':[]}
for a in OTHER:
    out['other'].append({'amm':a,'code':rpc('eth_getCode',[a,tag])})
for a,tl,o37 in V1:
    SLOTS=S_V2 if o37=='v2' else (S_37 if o37 else S_V1)
    r={'amm':a,'code':rpc('eth_getCode',[a,tag]),'tail':tl}
    sl=batch([('eth_getStorageAt',[a,hex(v),tag]) for v in SLOTS.values()])
    r['slots']={n:sl[i] for i,n in enumerate(SLOTS)}
    tail=bytes.fromhex(r['code'][2:])[-tl:]
    oracle='0x'+(sl[list(SLOTS).index('price_oracle_contract')][-40:] if o37 else tail[384+12:416].hex())
    r['getter_oracle']=rpc('eth_call',[{'to':a,'data':'0x'+sel('price_oracle_contract()')},tag])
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
name=f'/tmp/qa_ll/llamma_old_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f: f.write(raw)
print(name, hashlib.sha256(open(name,'rb').read()).hexdigest())
