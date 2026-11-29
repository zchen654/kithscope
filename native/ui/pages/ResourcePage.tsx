import { DetailSections } from "../components/DetailSections";
import { Scroll, signal, Text, View, type JSX } from "nsh";
import { Button } from "nsh/base";
import { ResourcePageAge, ResourcePageHost, ResourceDocument, ContainerImage, ContainerProbes, PageForwardPorts, WorkspaceIcon, type ResourceView, type WorkspaceAction } from "kithscope/workspace";
import { Control, Empty, Fact, Inert, InertWhen, SectionTabs, StatusText, font, statusTone, type Tone } from "../components/Controls";

type Condition = ResourceView["conditions"][number];
type Container = ResourceView["containers"][number];
type Summary = ResourceView["summary"][number];
type MapNode = ResourceView["map"][number];
type Navigate = (action:WorkspaceAction,id?:number,container?:string,previous?:boolean,related?:string)=>void;

/** A condition is failing when its status is the unhealthy one for its type. */
function conditionTone(c:Condition):Tone|null {
  return c.tone==="danger"?"danger":c.tone==="warning"?"warning":null;
}

/** A container's state in words and one tone: its waiting or terminated reason when not ready. */
function containerStatus(c:Container):{label:string;tone:Tone} {
  if(c.ready===null||c.ready===undefined) return {label:c.state.startsWith("Pod template")?"Template":"Not reported",tone:"muted"};
  if(c.ready) return {label:"Ready",tone:"success"};
  const [state,reason]=c.state.split(" · ");
  if(state==="Terminated"&&(reason==="Completed"||(c.init||c.ephemeral)&&/exit 0/.test(c.state))) return {label:"Completed",tone:"success"};
  if((state==="Waiting"||state==="Terminated")&&reason) return {label:reason,tone:statusTone(reason)};
  return {label:"Not ready",tone:"warning"};
}
const running=(c:Container)=>c.state==="Running"||c.state.startsWith("Running since ");
const dotFill=(tone:string)=>({"bg-success":tone==="success","bg-warning":tone==="warning","bg-destructive":tone==="danger","bg-muted-foreground/30":!tone});

/** A Kubernetes quantity (`100m`, `128Mi`) or its display form (`128 MiB`) in base units. */
function amount(text:string):number|null {
  const t=text.replace(/\s+/g,"").replace(/iB$/,"i");
  const m=/^([0-9]*\.?[0-9]+)([a-zA-Z]*)$/.exec(t);
  if(!m) return null;
  const scale:Record<string,number>={"":1,m:1e-3,k:1e3,K:1e3,M:1e6,G:1e9,T:1e12,Ki:1024,Mi:1024**2,Gi:1024**3,Ti:1024**4};
  return m[2] in scale ? Number(m[1])*scale[m[2]] : null;
}
type Allocation = Container["allocations"][number];
/** Requests and limits as bars: the fill is live usage when reported, else the
 * request; the tick marks the request; the scale is the limit when set. */
function Allocations(props:{allocations:Allocation[]}) {
  const set=(v:string)=>!!v&&v!=="—"&&v!=="Not set";
  const label=(name:string)=>name==="cpu"?"CPU":name==="memory"?"Memory":name==="ephemeral-storage"?"Storage":name;
  return <If when={props.allocations.length} else={<Text class={`${font.caption} text-muted-foreground`}>Requests and limits not set</Text>}>
    <View class="gap-2"><Each of={props.allocations} key={a=>a.name}>{a=>{
      const usage=()=>a().usage?amount(a().usage):null, request=()=>amount(a().request), limit=()=>amount(a().limit);
      const scale=()=>limit()||Math.max(request()??0,usage()??0)*1.25||0;
      const pct=(v:number|null)=>scale()>0&&v!=null?Math.min(100,v/scale()*100):0;
      const text=()=>[a().usage, set(a().request)?`req ${a().request}`:"", set(a().limit)?`lim ${a().limit}`:""].filter(Boolean).join(" · ");
      return <View class="flex items-center gap-3 min-w-0" accessibilityLabel={`${label(a().name)} ${text()}`}>
        <Text class={`${font.caption} text-muted-foreground w-[64px] shrink-0`}>{label(a().name)}</Text>
        <View class="flex-1 min-w-[80px] h-2 rounded-full bg-foreground/10 relative">
          <View class="absolute left-0 top-0 h-full rounded-full" style={{width:`${pct(usage()??request())}%`}} classList={{"bg-primary":usage()!=null&&!a().tone,"bg-primary/45":usage()==null,"bg-warning":a().tone==="warning","bg-destructive":a().tone==="danger"}}/>
          <If when={usage()!=null&&request()!=null}><View class="absolute top-[-3px] h-[14px] w-[2px] rounded-full bg-foreground/60" style={{left:`${pct(request())}%`}}/></If>
        </View>
        <Text class={`${font.caption} tabular-nums text-muted-foreground shrink-0 text-right select-text`}>{text()}</Text>
      </View>;}}</Each></View>
  </If>;
}

/** Kithscope Glass card: raised fill, hairline and a soft shadow, with an optional header. */
function Card(props:{title?:string;meta?:string|null;action?:JSX.Element;children:JSX.Element;flush?:boolean}) {
  return <View class="rounded-xl border border-line shadow-sm bg-raised min-w-0">
    <If when={props.title}><View class="flex items-center gap-2 px-4 pt-3 pb-2 min-h-10">
      <Text role="header" class={`${font.section} text-foreground`}>{props.title}</Text>
      <If when={props.meta}><Text class={`${font.caption} text-muted-foreground shrink truncate min-w-0`}>{props.meta}</Text></If>
      <View class="flex-1"/>{props.action}
    </View></If>
    <View classList={{"px-4 pb-4":!props.flush,"pt-4":!props.title&&!props.flush}}>{props.children}</View>
  </View>;
}

/** One key figure: a quiet label, a tabular value, a detail line or a row of segment dots. */
function SummaryTile(props:{item:Summary;onOpen:(link:number)=>void}) {
  return <View class="flex-1 min-w-[160px] rounded-xl border border-line shadow-sm bg-raised px-[14px] py-3 gap-[2px]" accessibilityLabel={`${props.item.label} ${props.item.value} ${props.item.unit}`.trim()}>
    <Text class={`${font.caption} text-muted-foreground`}>{props.item.label}</Text>
    <View class="flex items-baseline gap-1 min-w-0">
      <If when={props.item.link} else={<Text class="text-[20px] leading-[26px] font-semibold tabular-nums shrink truncate min-w-0 select-text" classList={{"text-foreground":props.item.tone!=="warning"&&props.item.tone!=="danger","text-warning":props.item.tone==="warning","text-destructive":props.item.tone==="danger"}}>{props.item.value}</Text>}>
        <Button accessibilityLabel={`${props.item.label} ${props.item.value}`} onPress={()=>props.onOpen(props.item.link)} class="flex items-center shrink min-w-0 max-w-full rounded-(--radius) hover:bg-hover focus:outline-2 focus:outline-ring"><Text class="text-[20px] leading-[26px] font-semibold text-primary shrink min-w-0 truncate">{props.item.value}</Text></Button>
      </If>
      <If when={props.item.unit}><Text class={`${font.caption} tabular-nums text-muted-foreground shrink-0`}>{props.item.unit}</Text></If>
    </View>
    <If when={props.item.dots.length} else={<Text class={`${font.caption} text-muted-foreground truncate select-text`}>{props.item.detail||" "}</Text>}>
      <View class="flex gap-1 pt-[6px] flex-wrap"><Each of={props.item.dots} key={(_,i)=>i}>{tone=><View class="w-[18px] h-[6px] rounded-full" classList={dotFill(tone())}/>}</Each></View>
    </If>
  </View>;
}

/** A Deployment's replicas as one segmented bar with a numeric legend. */
function Rollout(props:{rollout:ResourceView["rollout"]}) {
  const r=()=>props.rollout;
  const segments=()=>Array.from({length:Math.min(r().desired,24)},(_,i)=>i<r().ready?"success":i<r().ready+r().unavailable?"danger":"warning");
  return <View class="gap-3">
    <View class="flex gap-[2px] h-3 rounded-full overflow-hidden bg-muted-foreground/12">
      <Each of={segments()} key={(_,i)=>i}>{tone=><View class="flex-1 h-full" classList={dotFill(tone())}/>}</Each>
    </View>
    <View class="flex flex-wrap gap-4">
      {([["Ready",r().ready,"success"],["Up to date",r().updated,""],["Unavailable",r().unavailable,"danger"],["Desired",r().desired,""]] as [string,number,string][]).map(([label,value,tone])=>
        <View class="flex items-center gap-[6px]"><View class="size-2 rounded-sm" classList={dotFill(tone)}/><Text class={`${font.caption} text-muted-foreground`}>{label}</Text><Text class={`${font.label} tabular-nums text-foreground`}>{String(value)}</Text></View>)}
    </View>
  </View>;
}

/** The owner chain down to this object, then what it runs on or runs. */
function RelationshipMap(props:{nodes:MapNode[];navigate:Navigate;id:number}) {
  const open=(node:MapNode)=>node.related?props.navigate("openRelated",props.id,undefined,undefined,node.related):node.link?props.navigate("openLink",props.id,undefined,undefined,String(node.link)):undefined;
  const box=(node:()=>MapNode)=><View class="flex items-center gap-2 px-[10px] py-2 rounded-lg border min-w-0" classList={{"border-primary bg-primary/8":node().current,"border-line bg-raised":!node().current}}>
    <Text class={`${font.meta} text-muted-foreground w-[76px] shrink-0 truncate`}>{node().kind}</Text>
    <If when={!node().current&&(node().related||node().link)} else={<Text class={`${font.label} text-foreground truncate min-w-0 flex-1 select-text`}>{node().name}</Text>}>
      <View class="flex-1 min-w-0"><Control align="start" label={node().name} accessibilityLabel={node().related?`Open related ${node().kind} / ${node().name}`:`${node().kind} ${node().name} in relationships`} compact onPress={()=>open(node())}/></View>
    </If>
    <If when={node().tone}><View class="size-[7px] rounded-full shrink-0" classList={dotFill(node().tone)}/></If>
  </View>;
  const chain=()=>props.nodes.filter(n=>!n.branch);
  const branch=()=>props.nodes.filter(n=>n.branch);
  return <View>
    <Each of={chain()} key={(n,i)=>`${i}/${n.kind}/${n.name}`}>{(node,i)=><View>
      <If when={i()>0}><View class="h-[14px] ml-[22px] border-l border-line"/></If>
      {box(node)}
    </View>}</Each>
    <If when={branch().length}><View class="mt-3 pt-3 border-t border-line gap-[6px]">
      <Each of={branch()} key={n=>`${n.kind}/${n.name}`}>{node=>box(node)}</Each>
    </View></If>
  </View>;
}

/** A keyed work page mirrors facts; Rust retains its original client and UID. */
export function ResourcePage(props: { id:number; navigate:Navigate }) {
  const model = signal<ResourceView>({eventCount:null,name:"",namespace:"",uid:"",origin:"",kind:"",loading:true,status:"",live:false,error:"",unavailable:false,issue:"",issueMessage:"",detail:{sections:[],status:"",tone:"",limited:false,ports:[],links:[],owners:[]},conditions:[],containers:[],related:[],relatedMessage:"",summary:[],rollout:{shown:false,desired:0,ready:0,updated:0,unavailable:0},events:[],labels:[],map:[],created:""});
  const liveAge = signal("");
  const section = signal("overview");
  const inert = Inert();
  const tone = () => statusTone(model().status);
  const conditions = () => [...model().conditions].sort((a,b)=>Number(conditionTone(b)!==null)-Number(conditionTone(a)!==null));
  const busy = () => model().loading || !!model().error;
  const regular = () => model().containers.filter(c=>!c.init&&!c.ephemeral);
  const shellTarget = () => regular().find(running);
  // Kithscope Glass: from 1000pt of content width the page has a 340pt rail.
  const width = signal(0);
  const wide = () => width()>=1000;
  const relatedPods = () => model().related.filter(t=>t.kind==="Pod");
  const open = (link:number) => props.navigate("openLink",props.id,undefined,undefined,String(link));

  const containersCard = () => <If when={model().containers.length}><Card title="Containers" meta={model().kind==="Deployment"?"Pod template":String(model().containers.length)} flush>
    <Each of={model().containers} key={container=>container.name}>{(container,i)=>{const status=()=>containerStatus(container());return <View class="gap-2 px-4 py-3" classList={{"border-t border-line":i()>0}}>
      <View class="flex items-center gap-2 min-w-0">
        <WorkspaceIcon name="box" class="size-[14px] shrink-0"/>
        <Text class={`${font.bodyStrong} text-foreground shrink min-w-0 truncate select-text`}>{container().name}</Text>
        <If when={container().init||container().ephemeral}><Text class={`${font.meta} text-muted-foreground px-[5px] rounded border border-line shrink-0`}>{container().init?"init":"ephemeral"}</Text></If>
        <If when={model().kind==="Pod"}><View tooltip={container().state} class="shrink-0"><StatusText label={status().label} tone={status().tone}/></View></If>
        <If when={container().restarts!=null}><Text class={`${font.caption} text-muted-foreground shrink-0`}>{container().restarts} restarts</Text></If>
        <View class="flex-1"/>
        <If when={model().kind==="Pod" && model().live}>
          <Control label="Logs" accessibilityLabel={`Current logs for container ${container().name}`} compact icon="logs" disabled={busy()} onPress={()=>props.navigate("resourceLogs",props.id,container().name,false)}/>
          <If when={container().previous}><Control label="Previous logs" accessibilityLabel={`Previous logs for container ${container().name}`} compact icon="history" disabled={busy()} onPress={()=>props.navigate("resourceLogs",props.id,container().name,true)}/></If>
          <Control label="Shell" accessibilityLabel={`Shell for container ${container().name}`} compact icon="square-terminal" disabled={busy()||!running(container())} onPress={()=>props.navigate("resourceShell",props.id,container().name)}/>
          <If when={container().stdin}><Control label="Attach" accessibilityLabel={`Attach to container ${container().name}`} compact icon="square-terminal" disabled={busy()||!running(container())} onPress={()=>props.navigate("resourceAttach",props.id,container().name)}/></If>
        </If>
      </View>
      <If when={container().previous}><Text class={`${font.caption} text-muted-foreground`}>{container().previous}</Text></If>
      <ContainerImage image={container().image}/>
      <Allocations allocations={container().allocations}/>
      <If when={container().ports}><If when={model().live&&!container().init} else={<Fact label="Ports" value={container().ports}/>}><PageForwardPorts container={container().name}/></If></If>
      <ContainerProbes probes={container().probes}/>
    </View>;}}</Each>
  </Card></If>;

  const conditionsCard = () => <Card title="Conditions" meta={model().conditions.length?null:undefined}>
    <If when={model().conditions.length} else={<Empty message="No conditions reported"/>}>
      <View class="flex flex-wrap gap-2"><Each of={conditions()} key={condition=>condition.name}>{condition=>{const t=()=>conditionTone(condition());const ok=()=>t()===null;return <View class="flex-1 min-w-[240px] flex items-start gap-2 px-[10px] py-[9px] rounded-lg bg-muted-foreground/8" tooltip={condition().message||undefined}>
        <View class="size-4 rounded-full shrink-0 items-center justify-center mt-[1px]" classList={{"bg-success":ok(),"bg-warning":t()==="warning","bg-destructive":t()==="danger"}}><WorkspaceIcon name={ok()?"check":"x"} class="size-[10px] text-background"/></View>
        <View class="flex-1 min-w-0 gap-[1px]">
          <Text class={`${font.label} text-foreground`}>{condition().name}</Text>
          <Text class={`${font.meta} text-muted-foreground select-text`}>{condition().reason||condition().status}</Text>
          <If when={!ok()&&condition().message}><Text class={`${font.meta} text-muted-foreground select-text`}>{condition().message}</Text></If>
        </View>
      </View>;}}</Each></View>
    </If>
  </Card>;

  const podsCard = () => <If when={model().kind==="Deployment"}><Card title="Pods" meta={relatedPods().length?String(relatedPods().length):null} flush>
    <If when={model().relatedMessage}><View class="px-4 pb-3"><Empty message={model().relatedMessage}/></View></If>
    <If when={!relatedPods().length&&!model().relatedMessage}><View class="px-4 pb-3"><Empty message="No Pods reported"/></View></If>
    <Each of={relatedPods()} key={pod=>pod.uid}>{pod=><View class="flex items-center gap-3 px-4 py-2 border-t border-line min-w-0">
      <View class="size-[7px] rounded-full shrink-0" classList={dotFill(statusTone(pod().summary.split(" · ")[0]??"")==="success"?"success":statusTone(pod().summary.split(" · ")[0]??"")==="danger"?"danger":"warning")}/>
      <View class="min-w-0 flex-1"><Control align="start" label={pod().name} accessibilityLabel={`Open related Pod / ${pod().name}`} compact onPress={()=>props.navigate("openRelated",props.id,undefined,undefined,pod().uid)}/></View>
      <Text class={`${font.caption} text-muted-foreground shrink-0 select-text`}>{pod().summary}</Text>
    </View>}</Each>
  </Card></If>;

  const relationshipsCard = () => <Card title="Relationships"><RelationshipMap nodes={model().map} navigate={props.navigate} id={props.id}/></Card>;
  const eventsCard = () => <Card title="Recent events" action={<If when={model().eventCount}><Control label={`All ${model().eventCount}`} accessibilityLabel="Show all events" compact onPress={()=>section.set("events")}/></If>}>
    <If when={model().events.length} else={<Empty message="No events reported"/>}>
      <View><Each of={model().events} key={(e,i)=>`${i}/${e.reason}`}>{(event,i)=><View class="flex gap-3 py-2" classList={{"border-t border-line":i()>0}}>
        <Text class={`${font.meta} text-muted-foreground w-8 shrink-0 text-right tabular-nums`}>{event().age}</Text>
        <View class="flex-1 min-w-0 gap-[1px]">
          <Text class={`${font.label}`} classList={{"text-warning":event().warning,"text-foreground":!event().warning}}>{event().reason}</Text>
          <Text class={`${font.caption} text-muted-foreground select-text`}>{event().message}</Text>
        </View>
      </View>}</Each></View>
    </If>
  </Card>;
  const labelsCard = () => <If when={model().labels.length}><Card title="Labels" meta={String(model().labels.length)}>
    <View class="flex flex-wrap gap-[6px]"><Each of={model().labels} key={l=>l}>{label=><Text class={`${font.meta} font-mono text-foreground px-2 py-[3px] rounded-md bg-muted-foreground/10 max-w-full truncate select-text`}>{label()}</Text>}</Each></View>
  </Card></If>;
  const identityCard = () => <Card title="Identity"><View>
    <Fact label="UID" value={model().uid} mono/>
    <If when={model().created}><Fact label="Created" value={`${model().created} UTC`}/></If>
    <Fact label="Context" value={model().origin}/>
  </View></Card>;
  const detailsCard = () => <Card title="Details">
    <DetailSections identity={`${props.id}:${model().uid}`} detail={{...model().detail,sections:model().detail.sections.filter(s=>!["Conditions","Containers","Probes"].includes(s.title))}} loading={model().loading} onValues={show=>props.navigate(show?"showValues":"hideValues",props.id)} onOpen={link=>open(link)}/>
  </Card>;
  const rail = () => <View class="gap-4 min-w-0" classList={{"w-[340px] shrink-0":wide()}}>{relationshipsCard()}{eventsCard()}{labelsCard()}{identityCard()}</View>;

  return <ResourcePageHost pageId={props.id} onChange={({value})=>model.set(value)} class="flex-1 min-w-0">
    <ResourcePageAge shown={!inert()} onChange={({value})=>liveAge.set(value)}/>
    <View class="px-5 pt-5 pb-1 gap-1 shrink-0">
      <Text class={`${font.caption} text-muted-foreground select-text`}>{model().kind} · {model().origin} / {model().namespace}</Text>
      <View class="flex items-center gap-3 min-h-8 flex-wrap">
        <Text role="header" class={`${font.display} text-foreground shrink min-w-0 max-w-full select-text`}>{model().name}</Text>
        <If when={model().status}><StatusText label={model().status} tone={tone()}/></If>
        <View class="flex-1"/>
        <If when={model().kind==="Pod" && model().live && regular().length}>
          <Control label="Logs" accessibilityLabel="Logs for this Pod" outlined compact icon="logs" disabled={busy()} onPress={()=>props.navigate("resourceLogs",props.id,regular()[0]?.name,false)} />
          <Control label="Shell" accessibilityLabel="Shell for this Pod" outlined compact icon="square-terminal" disabled={busy()||!shellTarget()} onPress={()=>props.navigate("resourceShell",props.id,shellTarget()?.name)} />
        </If>
        <If when={model().kind==="Deployment" && model().live}><Control label="Logs" accessibilityLabel="Logs for this Deployment" outlined compact icon="logs" disabled={busy()} onPress={()=>props.navigate("resourceLogs",props.id)} /></If>
        <Control label="Edit" accessibilityLabel="Edit this resource" outlined compact disabled={!model().live || busy()} onPress={()=>props.navigate("editResource",props.id)} />
        <Control label="Refresh" accessibilityLabel="Refresh resource" outlined compact icon="refresh-cw" disabled={!model().live || model().loading} onPress={()=>props.navigate("refreshResource",props.id)} />
      </View>
    </View>
    <If when={model().summary.length&&!model().error}><View class="flex flex-wrap gap-[10px] px-5 pt-3 pb-1 shrink-0">
      <Each of={model().summary} key={item=>item.label}>{item=><SummaryTile item={item().label==="Age"&&liveAge()?{...item(),value:liveAge()}:item()} onOpen={open}/>}</Each>
    </View></If>
    <SectionTabs items={[{id:"overview",title:"Overview"},{id:"events",title:"Events",count:model().eventCount},{id:"yaml",title:"YAML"}]} value={section()} onSelect={value=>section.set(value)} prefix="Resource " />
    <If when={model().loading}><Text class={`px-5 py-6 ${font.body} text-muted-foreground`}>Loading the original resource</Text></If>
    <If when={model().error}><View class="px-5 py-6 gap-2">
      <If when={model().unavailable}><Text class={`${font.section} text-foreground`}>Original resource unavailable</Text></If>
      <Text class={`${font.body} text-muted-foreground select-text`}>{model().error}</Text>
    </View></If>
    <View class="flex-1 min-h-0" onLayout={({bounds})=>{if(width()!==bounds.size.width)width.set(bounds.size.width);}}><InertWhen when={section()!=="overview" || !!model().error || model().loading}><View accessibilityElementsHidden={section()!=="overview" || !!model().error || model().loading} class={`flex-1 min-h-0 ${section()!=="overview" || !!model().error || model().loading ? "hidden" : ""}`}>
      <Scroll class="flex-1 min-h-0"><View class="px-5 py-[18px] max-w-[1360px] gap-4">
        <If when={model().issue}><View class="px-[14px] py-3 rounded-xl gap-1" classList={{"bg-danger-surface":tone()==="danger","bg-warning-surface":tone()!=="danger"}}>
          <View class="flex items-center gap-2"><WorkspaceIcon name="triangle-alert" class="size-4 shrink-0"/><Text class={`${font.bodyStrong}`} classList={{"text-destructive":tone()==="danger","text-warning":tone()!=="danger"}}>{model().issue}</Text></View>
          <Text class={`${font.caption} text-foreground select-text pl-6`}>{model().issueMessage}</Text>
        </View></If>
        <View class="gap-4" classList={{"flex-row items-start":wide()}}>
          <View class="flex-1 min-w-0 gap-4">
            <If when={model().rollout.shown}><Card title="Rollout" meta={model().conditions.find(c=>c.name==="Progressing")?.reason||null}><Rollout rollout={model().rollout}/></Card></If>
            {podsCard()}
            {containersCard()}
            {conditionsCard()}
            {detailsCard()}
          </View>
          {rail()}
        </View>
      </View></Scroll>
    </View></InertWhen>
    <If when={section()!=="overview" && !model().error && !model().loading}><View class="absolute inset-0 px-5 py-[18px] bg-background"><ResourceDocument yaml={section()==="yaml"} findShortcut={!inert()} class="flex-1 min-h-0">
      <If when={section()==="yaml"}><Control label="Edit" accessibilityLabel="Edit resource YAML" outlined compact disabled={!model().live || model().loading || !!model().error} onPress={()=>props.navigate("editResource",props.id)} /></If>
    </ResourceDocument></View></If>
    </View>
  </ResourcePageHost>;
}
