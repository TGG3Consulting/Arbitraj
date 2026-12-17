//! Offline evaluation of recorded paths. No trading or network clients.
//! Reads one snapshot per line. Uses the production optimiser, cost evaluation,
//! fee schedule from the supplied plan and the exchange book as it stood at entry.
use std::io::{self, BufRead};
use std::sync::Arc;
use std::collections::BTreeMap;
use std::str::FromStr;
use alloy_primitives::U256;
use arb::core::{convert::Rates, costs::{self, Calc,Source}, dirctx::DirCtx,
    plan_costs::PlanCosts, registry::Presence, reserve,
    size::{Curve, Fail, Params,Point}, size_curve::cumulative, size_extra::Extra,
    size_scan::regions, size_search::search, types::*,
    uncapped_replay_plan::{Plan,fee_of,dex_quote}};
use arb::gateway::{events::SpotPairState, frozen::{FrozenBook,deepest}};
use arb::venues::bsc_dex::{math::{swap_cl::{ClState, Version, swap_to},tick_math::sqrt_ratio_at_tick,v2},pools::ticks::{TickData,TickMap}};
use async_trait::async_trait;
use rust_decimal::Decimal as D;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Snapshot {
    index: usize, plan:Plan, direction:Direction, bids: Vec<(D,D)>, hops:Vec<Value>,
    step:D, budget:D, guess:D, move_k:D, usd:D, pct:D, h:D, slip:D,
    min_qty:Option<D>, min_notional:Option<D>, closure:Option<D>, probes:u32,
    parallel:u32, grid:u32, bisect:u32, refine:u32, tolerance:D, evaluations:u32,
    #[serde(default)] additional: Vec<D>,
    #[serde(default)] buy_breaks: Vec<D>,
}
fn num(x:&Value)->String { if let Some(s)=x.as_str(){s.to_owned()}else{x.to_string()} }
fn integer(x:&Value)->i32 {num(x).parse().unwrap()}
fn uint(x:&Value)->U256 {U256::from_str(&num(x)).unwrap()}
enum Pool {
    V2(U256,U256,u32),
    Cl{price:U256,tick:i32,liquidity:u128,fee:u32,ticks:TickMap,limit:U256,zero:bool,version:Version},
}
fn parse(h:&Value)->Pool {
    let s=&h["state"];
    let zero=h["zero_for_one"].as_bool().unwrap();
    let fee=integer(&h["fee_pips"])as u32;
    assert!(fee<1_000_000);
    if h["kind"]=="V2" {
        let (a,b)=(uint(&s["reserve0"]),uint(&s["reserve1"]));
        return if zero {Pool::V2(a,b,fee)}else{Pool::V2(b,a,fee)}
    }
    let tick=integer(&s["tick"]);
    let spacing=integer(&h["tick_spacing"]);
    let low=integer(&h["tick_min"]);
    let high=integer(&h["tick_max"]);
    assert!(low<=tick && tick<=high && spacing>0);
    let mut table=BTreeMap::new();
    for r in h["ticks"].as_array().unwrap(){
        let n=integer(&r["tick"]);
        let gross=num(&r["liquidity_gross"]).parse::<u128>().unwrap();
        let net=num(&r["liquidity_net"]).parse::<i128>().unwrap();
        assert!(gross>0 && net.unsigned_abs()<=gross && n%spacing==0);
        table.insert(n,TickData{gross,net});
    }
    let ticks=TickMap{spacing,ticks:Arc::new(table),words:(TickMap::word_of(low,spacing),TickMap::word_of(high,spacing))};
    let limit=sqrt_ratio_at_tick(if zero{low}else{high}).unwrap();
    Pool::Cl{price:uint(&s["sqrt_price_x96"]),tick,liquidity:num(&s["liquidity"]).parse().unwrap(),
        fee,ticks,limit,zero,version:if h["kind"]=="Cl"{Version::V4}else{Version::V3}}
}
impl Pool {
    fn buy(&self,out:U256)->Option<U256>{
        match self {
            Pool::V2(a,b,f)=>v2::amount_in(out,*a,*b,(U256::from(1_000_000-*f),U256::from(1_000_000u32))),
            Pool::Cl{price,tick,liquidity,fee,ticks,limit,zero,version}=>{
                let s=ClState{sqrt_price:*price,tick:*tick,liquidity:*liquidity,fee:*fee,ticks,version:*version};
                let (r,_)=swap_to(&s,*zero,false,out,*limit).ok()?;
                (r.complete && r.amount_out==out).then_some(r.amount_in)
            }
        }
    }
}
struct Archive<'a> {
    snap:&'a Snapshot, path:Vec<Pool>, scale:u32, order:FrozenBook, costs:PlanCosts
}
impl Archive<'_>{
    fn input(&self,qty:D)->Option<D>{
        let normalized=qty.normalize();
        if normalized.scale()>self.scale || qty<=D::ZERO{return None;}
        let mut value=U256::from(normalized.mantissa() as u128)
            .checked_mul(U256::from(10u32).pow(U256::from(self.scale-normalized.scale())))?;
        for pool in self.path.iter().rev(){value=pool.buy(value)?;}
        D::try_from_i128_with_scale(value.to_string().parse().ok()?,18).ok()
    }
}
impl Source for Archive<'_> {
    async fn quote(&self,_:&Direction,sell:bool,qty:D)->Result<Quote,Fail>{
        if sell {return Ok(self.order.price(qty));}
        let input=self.input(qty).ok_or_else(||Fail::TooLarge("outside recorded pool range".into()))?;
        let mut q=dex_quote(&self.snap.plan.buy_quote,qty);
        q.avg_price=input/qty;
        q.fillable_qty=qty;
        q.qty=qty;
        Ok(q)
    }
    fn worst(&self,_:&Direction,sell:bool,qty:D,avg:D)->Result<D,Fail>{
        if sell {deepest(&self.order.book,Side::Sell,qty).ok_or_else(||Fail::TooLarge("book exhausted".into()))}
        else {Ok(avg*self.snap.slip)}
    }
    async fn withdraw(&self,cx:&DirCtx,amount:D)->Result<Vec<Cost>,Fail>{Ok(self.costs.withdraw(cx,amount))}
    async fn ret(&self,_:&DirCtx,_:D)->Result<Vec<Cost>,Fail>{Ok(self.costs.ret())}
    async fn rates(&self,cx:&DirCtx,coin:&str,price:D,must:&[Cost])->Result<Rates,Fail>{
        self.costs.rates(cx,coin,price,must)
    }
}
struct FrozenCurve<'a>{cx:&'a DirCtx,src:&'a Archive<'a>}
#[async_trait]
impl Curve for FrozenCurve<'_>{
    type Data=Calc;
    async fn at(&mut self,qty:D)->Result<Point<Calc>,Fail>{
        let c=costs::evaluate_capped(self.cx,qty,self.src,Some(self.src.snap.budget)).await?;
        Ok(Point{qty,invested:c.spend_max,arrive:c.arrive,profit:c.profit_usd,data:c})
    }
    fn pct(c:&Calc)->Option<D>{Some(c.profit_pct)}
    fn pct_base(c:&Calc)->Option<D>{Some(c.invested)}
}
fn presence(v:&VenueId,t:&str)->Presence {
    Presence{venue:v.clone(),ticker:t.into(),network:None,can_receive:true,can_send:true,
        can_buy:true,can_sell:true,excluded:vec![],info:None,via:None}
}
fn calc_data(c:&Calc)->Value{
    json!({"qty":c.qty,"invested":c.invested,"spend_max":c.spend_max,"sell_qty":c.sell_qty,
        "proceeds":c.proceeds,"net":c.profit_usd,"pct":c.profit_pct,"cost":c.costs_usdt})
}
async fn evaluate(s:Snapshot)->Result<Value,String>{
    let d=&s.direction;
    let t=&d.asset.ticker;
    let path=s.hops.iter().map(parse).collect();
    let last=s.hops.last().ok_or("no recorded pool")?;
    let scale=integer(&last[if last["zero_for_one"]==true{"decimals1"}else{"decimals0"}]) as u32;
    let q=&s.plan;
    let bids:Vec<_>=s.bids.iter().map(|&(price,qty)|PriceLevel{price,qty}).collect();
    let at=q.sell_quote.at;
    let order=FrozenBook{venue:d.sell_on.clone(),asset:d.asset.clone(),side:Side::Sell,
        fee:fee_of(&q.sell_quote,t,"USDT")?,taken_at:at,
        book:OrderBook{venue:d.sell_on.clone(),asset:d.asset.clone(),bids,asks:vec![],exchange_time:None,received_at:at}};
    let src=Archive{snap:&s,path,scale,order,costs:PlanCosts::new(t,&q.costs,q.arrive,q.transfer_sent_a)};
    let pair=SpotPairState{ticker:t.to_owned(),status:1,online:true,api_buy:true,api_sell:true,
        step_size:s.step,min_notional:s.min_notional,max_notional:None,min_qty:s.min_qty,max_qty:None,order_block:None,price_band:None};
    let book=&src.order.book.bids;
    let mut ext=Extra::default();
    ext.no_formula=true;ext.min_usd=Some(s.usd);ext.min_pct=Some(s.pct);
    ext.sell_regions=regions(book,Some(&pair));
    let params=Params{step:s.step,budget:s.budget,guess:s.guess,buy_breaks:s.buy_breaks.clone(),
        sell_breaks:cumulative(book),bisect_steps:s.bisect,grid_points:s.grid,refine_steps:s.refine,
        tolerance_pct:s.tolerance,max_evals:s.evaluations,par_points:s.parallel,bisect_probes:s.probes,
        early_floor:None,reuse:true,par_blocked:false,ext};
    let mut cx=DirCtx{dir:d.clone(),units_b_per_a:q.units_b_per_a,
        a:presence(&d.buy_on,t),b:presence(&d.sell_on,t),net_a:String::new(),net_b:String::new(),
        quote:vec!["USDT".into(),"USDT".into()],
        usdt:Asset{ticker:"USDT".into(),chain:d.asset.chain.clone(),contract:None},cex:vec![d.sell_on.clone()],
        sigma:q.sigma,transit_s:q.transit_s,k:s.move_k,h:s.h,closure_share:s.closure,
        keep:reserve::keep_of(s.move_k,q.sigma,q.transit_s),sigma_check:None,return_per_trade:q.returns(),
        pair_a:None,pair_b:Some(pair),usdt_b:None,transfer_tax:None,sell_max:None,band_a:None,band_b:None};
    let mut checks=vec![];
    for qty in &s.additional{
        let val=match costs::evaluate_with(&cx,*qty,&src).await{
            Ok(c)=>calc_data(&c),Err(e)=>json!({"qty":qty,"error":e.text()})};
        checks.push(val);
    }
    let mut data=vec![];
    for k in (0..=50).map(|n|D::new(n,1)).chain(std::iter::once(s.move_k)){
        cx.k=k;cx.keep=reserve::keep_of(k,q.sigma,q.transit_s);
        let mut curve=FrozenCurve{cx:&cx,src:&src};
        let result=match search(&mut curve,&params).await{
            Ok(f)=>{
                let c=&f.best.data;
                json!({"k":k,"selected":calc_data(c),"pass":!f.early && c.profit_usd>=s.usd && c.profit_pct>=s.pct,
                    "evals":f.choice.evals,"min":f.choice.min_qty,"max":f.choice.max_qty,
                    "at_max":f.choice.at_budget_profit,"limited":f.choice.capped,"late":f.late})
            },
            Err(e)=>json!({"k":k,"error":e.text()})
        };
        data.push(result);
    }
    let reference=data.pop();
    Ok(json!({"index":s.index,"checks":checks,"baseline":reference,"grid":data}))
}
fn main(){
    let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for line in io::stdin().lock().lines().map_while(Result::ok){
        let res=std::panic::catch_unwind(||{
            let input=serde_json::from_str::<Snapshot>(&line).map_err(|e|e.to_string())?;
            runtime.block_on(evaluate(input))
        });
        println!("{}",match res{Ok(Ok(v))=>v,Ok(Err(e))=>json!({"error":e}),Err(_)=>json!({"error":"snapshot rejected"})});
    }
}
