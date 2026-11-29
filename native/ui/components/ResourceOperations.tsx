import { signal, Scroll, Text, View } from "nsh";
import { Button, Slider } from "nsh/base";
import { ResourceOperationHost, WorkspaceIcon, WorkspaceSearch, type DrainRow, type OperationView, type OperationCommand } from "kithscope/workspace";
import { CheckOption, Control, Sheet, font } from "./Controls";
type Send=(action:string,value?:string)=>void;
const emptyDrain={skipDaemonsets:true,evictUnmanaged:false,deleteEmptyDir:false,cordon:"",evictCount:0,evictions:[],moreEvictions:0,skipCount:0,skips:[],moreSkips:0,blockers:[],moreBlockers:0,progress:"",outcome:"",needsReview:[],moreNeedsReview:0};
/** Context actions share one original-target review before any write. */
export function ResourceOperations() {
 const model=signal<OperationView>({validJobName:false,editable:false,revisionPage:0,revisionPages:0,open:false,busy:false,stage:"",action:"",name:"",kind:"",namespace:"",origin:"",uid:"",input:"",currentReplicas:null,canIncrease:false,canDecrease:false,canReviewScale:false,message:"",summary:"",drain:emptyDrain,choices:[],options:[]});
 const details=signal(false);
 const command=signal<OperationCommand>({sequence:0,action:""});
 const send:Send=(action,value)=>command.set({sequence:command().sequence+1,action,value});
 const drain=()=>model().action==="Drain";
 const running=()=>model().stage==="applying"||model().stage==="draining";
 const done=()=>["accepted","unknown","failed","finished"].includes(model().stage);
 return <View><ResourceOperationHost command={command()} onChange={({value})=>{if(!value.open||value.uid!==model().uid)details.set(false);model.set(value);}}/>
  <If when={model().open}><Sheet label={`${model().action} ${model().kind}`} width="w-[480px]" closeOnEscape={!running()} onClose={()=>send("cancel")}>
   <Text role="header" class={`${font.title} text-foreground`}>{model().action} {model().name}</Text>
   <Text class={`${font.caption} text-muted-foreground select-text`}>{drain()?`${model().kind} · ${model().origin}`:`${model().kind} · ${model().origin} / ${model().namespace}`}</Text>
   <View class="flex-row items-center gap-2"><Control compact label={details()?"Hide details":"Details"} accessibilityLabel="Operation target details" onPress={()=>details.set(!details())}/><If when={details()}><Text class={`${font.caption} text-muted-foreground select-text`}>UID {model().uid}</Text></If></View>
   <If when={drain()} else={<View class="gap-4">
    <If when={model().stage==="input"}>
     <If when={model().action==="Scale"}><ReplicaEditor model={model()} send={send}/></If>
     <If when={model().action==="Run now"}><View class="gap-2"><Text class={`${font.body} text-foreground`}>Job name</Text><WorkspaceSearch disabled={model().busy} label="Job name" placeholder="Job name" value={model().input} onChange={({value})=>send("input",value)}/><If when={!model().busy&&!model().validJobName}><Text class={font.caption}>Use a lowercase DNS name of up to 63 characters.</Text></If></View></If>
     <If when={model().action==="Roll back"&&model().choices.length>0}>
      <Scroll class="max-h-[240px]" accessibilityLabel="Revisions"><View class="gap-1">
       <Each of={model().choices} key={c=>c.value}>{c=>
        <Button accessibilityLabel={`Roll back to ${c().label}`} disabled={model().busy} onPress={()=>send("input",c().value)}
         class="px-3 py-2 rounded-md flex-row items-center gap-3 focus:outline-2 focus:outline-ring" classList={{"bg-primary/12":model().input===c().value,"hover:bg-muted":model().input!==c().value}}>
         <Text class={`${font.bodyStrong} text-foreground shrink-0`}>{c().label}</Text>
         <Text class={`${font.caption} font-mono text-muted-foreground truncate flex-1 min-w-0`}>{c().detail}</Text>
        </Button>}</Each>
      </View></Scroll>
      <If when={model().revisionPages>1}><View class="flex-row justify-between"><Control label="Newer revisions" disabled={!model().revisionPage} onPress={()=>send("previousRevisions")}/><Text>{model().revisionPage+1} / {model().revisionPages}</Text><Control label="Older revisions" disabled={model().revisionPage+1>=model().revisionPages} onPress={()=>send("nextRevisions")}/></View></If>
     </If>
     <If when={model().action==="Delete"}><Text class={`${font.body} text-foreground`}>This can interrupt service; a controller may recreate it.</Text></If>
     <If when={model().options.length>0}><View class="gap-1" accessibilityLabel={`${model().action} options`}>
      <Each of={model().options} key={o=>o.value}>{o=><CheckOption label={o().label} checked={o().detail==="true"} disabled={model().busy} onChange={()=>send("option",o().value)}/>}</Each>
     </View></If>
    </If>
    <If when={model().summary}><Scroll class="max-h-[230px]"><Text class={`${font.body} text-foreground select-text`}>{model().summary}</Text></Scroll></If>
    <If when={model().message}><Text class={`${font.caption} text-muted-foreground select-text`}>{model().message}</Text></If>

   </View>}>
    <DrainBody model={model()} send={send}/>
   </If>
   <View class="flex justify-end gap-2">
    <If when={done()}><Control label="Done" onPress={()=>send("cancel")}/></If>
    <If when={!done()&&model().stage!=="draining"}><Control label="Cancel" disabled={model().stage==="applying"} onPress={()=>send("cancel")}/></If>
    <If when={model().editable&&model().stage==="review"}><Control label="Back" disabled={model().busy} onPress={()=>send("back")}/></If>
    <If when={model().stage==="draining"}><Control label="Stop" onPress={()=>send("stop")}/></If>
    <If when={model().stage==="input"&&(model().editable||!model().busy)}><Control label={`Review ${model().action.toLowerCase()}`} disabled={model().busy||(model().action==="Scale"&&!model().canReviewScale)||(model().action==="Run now"&&!model().validJobName)||(model().action==="Roll back"&&!model().choices.length)} variant="primary" onPress={()=>send("review")}/></If>
    <If when={model().stage==="review"}><Control label={model().action==="Scale"?(model().admittedReplicas==null?"Submit scale request":`Scale to ${model().admittedReplicas}`):model().action} disabled={model().busy||model().drain.blockers.length>0} variant={model().action==="Delete"||drain()?"destructive":"primary"} onPress={()=>send("apply")}/></If>
   </View>
  </Sheet></If>
 </View>;
}

function ReplicaEditor(props:{model:OperationView;send:Send}) {
 const current=()=>props.model.currentReplicas;
 const count=()=>Number(props.model.input);
 const validCount=(n:number)=>Number.isInteger(n)&&n>=0&&n<=2147483647?n:0;
 const enteredMax=signal(validCount(count()));
 const quickMax=()=>Math.min(2147483647,Math.max(10,(current()??0)*2,enteredMax(),validCount(count())));
 const typeCount=(value:string)=>{
  enteredMax.set(validCount(Number(value)));
  props.send("input",value);
 };
 // Keep the full track under the pointer even after a large typed or stepped count.
 const slide=(value:number)=>{
  enteredMax.set(quickMax());
  props.send("input",String(value));
 };
 return <View class="gap-2">
  <View class="flex-row items-center gap-2">
   <View class="flex-1 gap-1">
    <Text class={`${font.bodyStrong} text-foreground`}>Desired replicas</Text>
    <If when={current()!=null}><Text class={`${font.caption} tabular-nums text-muted-foreground`}>Current desired: {String(current())}</Text></If>
   </View>
   <Control outlined label="−" accessibilityLabel="Decrease replicas" disabled={props.model.busy||!props.model.canDecrease} onPress={()=>props.send("decreaseReplicas")}/>
   <View class="w-[104px]"><WorkspaceSearch disabled={props.model.busy} label="Desired replicas" placeholder="Count" value={props.model.input} onChange={({value})=>typeCount(value)}/></View>
   <Control outlined label="+" accessibilityLabel="Increase replicas" disabled={props.model.busy||!props.model.canIncrease} onPress={()=>props.send("increaseReplicas")}/>
  </View>
  <Slider accessibilityLabel="Replica count slider" value={validCount(count())}
   min={0} max={quickMax()} step={1} disabled={props.model.busy}
   trackClass="h-6 justify-center" indicatorClass="h-1 rounded-full bg-muted" rangeClass="rounded-full bg-primary"
   thumbClass="size-4 rounded-full bg-background border border-primary focus-visible:outline-2 focus-visible:outline-ring"
   onChange={({value})=>{if(typeof value==="number")slide(value);}}/>
  <View class="flex-row justify-between"><Text class={`${font.meta} text-muted-foreground`}>0</Text><Text class={`${font.meta} text-muted-foreground`}>{String(quickMax())}</Text></View>
 </View>;
}

/** Drain: options, then the reviewed plan, then per-Pod progress in place. */
function DrainBody(props:{model:OperationView;send:Send}) {
 const d=()=>props.model.drain;
 const stage=()=>props.model.stage;
 const pods=(n:number)=>`${n} ${n===1?"Pod":"Pods"}`;
 return <View class="gap-3">
  <If when={stage()==="input"} else={<Scroll class="max-h-[360px]"><View class="gap-3">
   <If when={d().outcome}><Text class={`${font.bodyStrong} text-foreground`}>{d().outcome}</Text></If>
   <Text class={`${font.body} text-foreground`}>{d().cordon}</Text>
   <If when={d().progress}><Text class={`${font.body} tabular-nums text-foreground`}>{d().progress}</Text></If>
   <If when={stage()==="review"}><Text class={`${font.body} text-foreground`}>Evicts {pods(d().evictCount)}</Text></If>
   <Rows label="Evictions" rows={d().evictions} more={d().moreEvictions}/>
   <If when={stage()==="review"&&d().skipCount>0}><View class="gap-1">
    <Text class={`${font.body} text-foreground`}>Skips {String(d().skipCount)}</Text>
    <Rows label="Skipped Pods" rows={d().skips} more={d().moreSkips}/>
   </View></If>
   <If when={d().blockers.length>0}><View accessibilityLabel="Drain blockers" class="px-3 py-2 rounded-md bg-warning-surface flex-row items-start gap-[10px]">
    <View class="h-[18px] justify-center"><WorkspaceIcon name="triangle-alert" class="size-4 shrink-0"/></View>
    <View class="flex-1 min-w-0 gap-[2px]">
     <Each of={d().blockers} key={b=>b}>{b=><Text class={`${font.caption} text-foreground select-text`}>{b()}</Text>}</Each>
     <If when={d().moreBlockers>0}><Text class={`${font.caption} text-muted-foreground`}>+{String(d().moreBlockers)} more</Text></If>
    </View>
   </View></If>
   <If when={d().needsReview.length>0}><View accessibilityLabel="Pods needing a new review" class="gap-1">
    <Text class={`${font.bodyStrong} text-warning`}>Needs a new review</Text>
    <Each of={d().needsReview} key={n=>n}>{n=><Text class={`${font.caption} font-mono text-foreground truncate select-text`}>{n()}</Text>}</Each>
    <If when={d().moreNeedsReview>0}><Text class={`${font.caption} text-muted-foreground`}>+{String(d().moreNeedsReview)} more</Text></If>
   </View></If>
  </View></Scroll>}>
   <View class="gap-1" accessibilityLabel="Drain options">
    <CheckOption label="Skip DaemonSet Pods" checked={d().skipDaemonsets} disabled={props.model.busy} onChange={()=>props.send("option","daemonsets")}/>
    <CheckOption label="Evict Pods without a controller" checked={d().evictUnmanaged} disabled={props.model.busy} onChange={()=>props.send("option","unmanaged")}/>
    <CheckOption label="Delete emptyDir data" checked={d().deleteEmptyDir} disabled={props.model.busy} onChange={()=>props.send("option","emptydir")}/>
   </View>
  </If>
  <If when={props.model.busy}><Text class={`${font.caption} text-muted-foreground`}>Reviewing…</Text></If>
  <If when={props.model.message}><Text role="alert" class={`${font.caption} text-destructive select-text`}>{props.model.message}</Text></If>
 </View>;
}

function Rows(props:{label:string;rows:DrainRow[];more:number}) {
 const warn=(detail:string)=>detail==="Blocked by a disruption budget"||detail==="Unknown"||detail==="Not evicted";
 return <If when={props.rows.length>0}><View class="gap-[2px]" accessibilityLabel={props.label}>
  <Each of={props.rows} key={r=>r.key}>{r=>
   <View class="flex-row items-center gap-3 min-w-0">
    <Text class={`${font.caption} font-mono text-foreground truncate flex-1 min-w-0 select-text`}>{r().name}</Text>
    <If when={r().detail}><Text class={`${font.caption} shrink-0`} classList={{"text-warning":warn(r().detail),"text-muted-foreground":!warn(r().detail)}}>{r().detail}</Text></If>
   </View>}</Each>
  <If when={props.more>0}><Text class={`${font.caption} text-muted-foreground`}>+{String(props.more)} more</Text></If>
 </View></If>;
}
