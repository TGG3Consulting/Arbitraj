# Запись решения 581 (Б1): какие вызовы делает загрузчик каждого вида на блоке (pools/{ambient,fluid_lite,yield_basis,
# llamma}*.rs): привязка рынка, лесенка покупки, лесенка продажи по выходам покупки, чтения формулы. b — блок (node.py),
# was — блок фонового чтения (на нём взят список слов, полос; None — это сам фон).
import sys
sys.path.insert(0,'../qpause_581_ambient')
from node import *
import croc_census as cr
M3='0xca11bde05977b3631167028862be2a173976ca11'
WORDS=4  # dex.tick_words теста
def ambient(b,was,c):
    dex,query,impact,hot,ko=[c['roles'][n] for n in ('dex','query','impact','hot','knockout')]
    rs=lambda n:(dex,sel('readSlot(uint256)')+enc_u(n))
    b.views([(query,sel('dex_()')),(impact,sel('dex_()')),rs(2),rs(3501),rs(0)]); b.codes([dex,query,impact,hot,ko])
    for a in (dex,query,impact,hot,ko): b.slots(a,[EIP1967])
    if was=='stop': return
    m=enc_u(int(c['base'],16))+enc_u(int(c['quote'],16))+enc_u(c['index'])
    b.views([(query,sel('queryPoolParams(address,address,uint256)')+m),(query,sel('queryPrice(address,address,uint256)')+m)])
    def side(buy,qs):
        f=sel('calcImpact(address,address,uint256,bool,bool,uint128,uint16,uint128)')+m+enc_u(int(buy))*2
        lim=cr.MAX_SQRT-1 if buy else cr.MIN_SQRT; out=[]
        for q,x in zip(qs,b.views([(impact,f+enc_u(q)+enc_u(0)+enc_u(lim)) for q in qs])):
            if x is None: continue
            fb,fq=s256(u(x)),s256(u(x,1)); d,cd=(fb,fq) if buy else (fq,fb)
            if d>0 and cd<0 and d<=q: out.append(-cd)
        return out
    # расчётная монета — quote (не base): покупка бота — вход quote
    side(True,sorted(set(side(False,ladder(c['usd'],c['dec'])))))
    h=bytes.fromhex(c['id'][2:]); s=cr.slot_of(h,65551); spec=int.from_bytes(k(h+(65545).to_bytes(32,'big')),'big')
    def plan(words):
        t=cr.tick_at(words[s]&cr.U128); mid=t>>8; mz=range(mid-WORDS,mid+WORDS+1)
        terms={m:cr.slot_of(cr.k(h+cr.be(m,2)),cr.TERM) for m in mz}
        out=list(terms.values())+[cr.slot_of(cr.k(h+cr.be(l,1)),cr.MEZZ) for l in {m>>8 for m in mz}]
        lv=[(m<<8)+i for m in mz if terms[m] in words for i in range(256) if words[terms[m]]>>i&1]
        return out+[cr.slot_of(cr.k(h+cr.be(x,3)),cr.LVL) for x in lv]
    def read(keys,words):
        for key,x in zip(keys,b.views([rs(key) for key in keys])): words[key]=u(x)
    w={}; read([spec,s,s+1],w); read(plan(w),w); read(plan(w),w)
    if was is not None: read(plan(was['words']),dict(w))
    return {'words':w}
def fluid(b,was,c):
    core,res=c['core'],c['resolver']
    b.codes([core,res]); b.slots(core,[EIP1967])
    rd=lambda n:(core,sel('readFromStorage(bytes32)')+enc_u(n))
    start=int.from_bytes(k((1).to_bytes(32,'big')),'big'); i=c['index']
    b.views([rd(1)]+[rd(start+3*i+j) for j in range(3)])
    key=enc_u(int(c['token0'],16))+enc_u(int(c['token1'],16))+c['salt'][2:]
    def side(fwd,qs):
        out=[]
        for x in b.views([(res,sel('estimateSwapSingle((address,address,bytes32),bool,int256)')+key+enc_u(int(fwd))+enc_u(q)) for q in qs]):
            if x and u(x): out.append(u(x))
        return out
    d0,d1=c['decs']; buys=side(c['idx']==0,sorted(set(ladder(c['usd'],d0)+[10**(d0-5)])))
    side(c['idx']!=0,sorted(set(buys+[10**(d1-5)])))
    did=k(bytes.fromhex(key))[:8]
    x=b.views([rd(int.from_bytes(k(did+bytes(24)+m.to_bytes(32,'big')),'big')) for m in (2,3,4)])
    if u(x[0])>>63&(2**19-1): raise SystemExit('пара с nonce цены центра')
def yb(b,was,c):
    fac,i,role=c['factory'],c['index'],c['role']
    b.codes([fac]); m=b.views([(fac,sel('markets(uint256)')+enc_u(i)),(fac,sel('STABLECOIN()'))])
    _,cp,amm,_,oracle,vp=[adr(m[0],j) for j in range(6)]; venue=cp if role==0 else vp; stable=adr(m[1])
    b.codes([venue]); coin=lambda j:(venue,sel('coins(uint256)')+enc_u(j)); b.views([coin(0),coin(1)])
    if role==2: b.views([(vp,sel('AMM()')),(vp,sel('POOL()')),(vp,sel('FACTORY()'))])
    def side(j,qs): return [u(x) for x in b.views([(venue,sel('get_dy(uint256,uint256,uint256)')+enc_u(j)+enc_u(1-j)+enc_u(q)) for q in qs]) if x and u(x)]
    side(1,sorted(set(side(0,ladder(c['usd'],18)))))
    bal=[(cp,sel('balances(uint256)')+enc_u(j)) for j in (0,1)]
    if role==2:
        g=lambda a,*n:[(a,sel(x)) for x in n]; own=enc_u(int(amm,16))
        b.views(g(amm,'get_state()','fee()','is_killed()','LEVERAGE()','PRICE_ORACLE_CONTRACT()','LT_CONTRACT()')+g(oracle,'price()')
                +g(cp,'decimals()','totalSupply()')+[(stable,sel('balanceOf(address)')+own),(cp,sel('balanceOf(address)')+own)]+bal)
        return
    names=['MATH()','VIEW()','precisions()','price_scale()','A()','gamma()','D()','future_A_gamma_time()','last_timestamp()','packed_fee_params()','POLICY()']
    x=b.views([(cp,sel(n)) for n in names]+bal)
    if x[10] and int(x[10],16):
        p=adr(x[10]); b.codes([p]); b.views([(p,sel(n)) for n in ('is_killed()','config()','state()','cached_A()','get_report()')]+[(M3,sel('getCurrentBlockTimestamp()'))])
def llamma(b,was,c):
    fac,i,amm=c['factory'],c['index'],c['amm']; n=enc_u(i)
    b.codes([fac]); ask={'v2':['markets(uint256)'],'lending':['amms(uint256)','controllers(uint256)','borrowed_tokens(uint256)','collateral_tokens(uint256)'],
                         'mint':['amms(uint256)','controllers(uint256)','stablecoin()','collaterals(uint256)']}[c['registry']]
    b.views([(fac,sel(x)+(n if 'uint' in x else '')) for x in ask]); b.codes([amm])
    ctl=adr(b.view(amm,sel('admin()'))); b.views([(ctl,sel('amm()'))]+[(amm,sel('coins(uint256)')+enc_u(j)) for j in (0,1)])
    def side(j,qs):
        out=[]
        for q,x in zip(qs,b.views([(amm,sel('get_dxdy(uint256,uint256,uint256)')+enc_u(j)+enc_u(1-j)+enc_u(q)) for q in qs])):
            if x and 0<u(x)<=q and u(x,1): out.append(u(x,1))
        return out
    side(1,sorted(set(side(0,ladder(c['usd'],c['dec'])))))
    s=b.slots(amm,sorted(set(c['slots'])))
    g=b.views([(amm,sel(x+'()')) for x in ('price_oracle','get_base_price','fee','active_band','min_band','max_band','price_oracle_contract','dynamic_fee')])
    b.view(adr(g[6]),sel('price()')); a,lo,hi=[s256(u(g[j])) for j in (3,4,5)]
    ns=set(range(max(lo,a-50),min(hi,a+50)+1)); all_=ns|(was['bands'] if was else set())
    b.views([(amm,sel(f'bands_{z}(int256)')+enc_u(j)) for j in sorted(all_) for z in 'xy'])
    return {'bands':ns,'active':a}
