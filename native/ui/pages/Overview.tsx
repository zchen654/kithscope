import { effect, Scroll, signal, Text, View, type JSX } from "nsh";
import { Button } from "nsh/base";
import { ClusterFact } from "./ClusterLibrary";
import { providerFor } from "../components/CloudConnect";
import type { ContextView, Identity, ResourceWorkflowView, WorkspaceAction, WorkspaceView } from "kithscope/workspace";
import { OverviewScope, WorkspaceIcon } from "kithscope/workspace";
import { Control, Motion, Notice, StatusText, font, statusTone } from "../components/Controls";

/** Kithscope Glass card: raised fill, hairline and a soft shadow. Cards group real data. */
function Card(props:{children:JSX.Element;class?:string;danger?:boolean;label?:string}) {
  return <View accessibilityLabel={props.label} class={`rounded-xl border border-line shadow-sm p-4 gap-3 ${props.class??""}`} classList={{"bg-raised":!props.danger,"bg-danger-surface":!!props.danger}}>{props.children}</View>;
}

/** Health stays on screen during refresh. A card opens the list it summarizes. */
function Metric(props:{label:string;icon:string;value:string;of?:string;detail:string;tone?:"success"|"danger";pending?:boolean;open?:()=>void;action?:string}) {
  const reduced=Motion();
  const fade={transitionProperty:"opacity" as const,transitionDuration:reduced()?0:180,transitionTimingFunction:"ease-out" as const};
  const title=()=>`${props.label} ${props.pending?"loading":props.value}`;
  const contents=()=> <View accessibilityLabel={title()} class="gap-[7px] w-full min-w-0">
    <View class="flex-row items-center gap-2">
      <WorkspaceIcon name={props.icon} tone={props.tone==="danger"?"warning":"muted"} class="size-[15px] shrink-0"/>
      <Text class={`${font.section} text-foreground truncate flex-1 min-w-0`}>{props.label}</Text>
      <If when={props.open}><WorkspaceIcon name="chevron-right" tone="muted" class="size-3 shrink-0"/></If>
    </View>
    <View class="flex-row items-baseline gap-1" style={{...fade,opacity:props.pending?0.35:1}}>
      <Text class="text-[28px] leading-[34px] font-semibold tabular-nums tracking-tight shrink min-w-0 truncate" classList={{"text-warning":!props.pending&&props.tone==="danger","text-foreground":props.pending||props.tone!=="danger"}}>{props.pending?"—":props.value}</Text>
      <If when={!props.pending&&props.of}><Text class="text-[14px] leading-5 tabular-nums text-muted-foreground shrink min-w-0 truncate">{`/ ${props.of}`}</Text></If>
    </View>
    <Text class={`${font.caption} text-muted-foreground truncate`} tooltip={props.detail} style={{...fade,opacity:props.pending?0:1}}>{props.pending?" ":props.detail}</Text>
  </View>;
  return <If when={props.open} else={<Card class="flex-1 min-w-0">{contents()}</Card>}>
    <Button accessibilityLabel={props.action??props.label} onPress={()=>props.open?.()}
      class="flex-1 min-w-0 p-4 rounded-xl border border-line bg-raised hover:bg-hover focus-visible:outline-2 focus-visible:outline-ring active:opacity-80">
      {contents()}
    </Button>
  </If>;
}

type Bar={label:string;detail?:string;value:number;valueLabel:string;tone?:string};
const toneFill=(tone?:string)=>({"bg-success":tone==="success","bg-warning":tone==="warning","bg-destructive":tone==="danger","bg-muted-foreground":!tone||tone==="muted","bg-primary":tone==="code"});
/** Comparable current observations, with values readable independently of colour. */
function Bars(props:{title:string;description:string;bars:Bar[];total?:number|null}) {
  const maximum=()=>props.total??Math.max(0,...props.bars.map(b=>b.value));
  return <View class="grow shrink basis-auto min-w-0 gap-2">
    <View class="gap-1"><Text role="header" class={`${font.section} text-foreground`}>{props.title}</Text><Text class={`${font.caption} text-muted-foreground`}>{props.description}</Text></View>
    <Each of={props.bars} key={b=>`${b.detail??""}/${b.label}`}>{bar=><View class="gap-[3px]">
      <View class="flex items-center gap-2 min-w-0"><Text class={`${font.caption} text-foreground flex-1 min-w-0 truncate select-text`}>{bar().label}</Text><Text class={`${font.label} tabular-nums text-foreground shrink-0`}>{bar().valueLabel}</Text></View>
      <If when={bar().detail}><Text class={`${font.meta} text-muted-foreground truncate select-text`}>{bar().detail}</Text></If>
      <View class="h-[6px] rounded-full bg-foreground/10 overflow-hidden"><View class="h-full rounded-full" style={{width:maximum()>0?`${Math.min(100,bar().value/maximum()*100)}%`:"0%"}} classList={toneFill(bar().tone)}/></View>
    </View>}</Each>
    <If when={!props.bars.length}><Text class={`${font.caption} text-muted-foreground`}>No observations in this scope.</Text></If>
  </View>;
}

type ClusterSummary=ResourceWorkflowView["summary"];
type Warnings=ResourceWorkflowView["warnings"];
type Attention=ResourceWorkflowView["attention"];
type Named=Attention["items"][number];
/** Nodes or Deployments answered with an error. */
const unreadable=(c?:ClusterSummary)=>!!c&&(c.state==="Failed"||c.state==="Stale");
/** Pods in each of the largest namespaces in the scope. */
function NamespacesCard(props:{summary:WorkspaceView["overview"]}) {
  return <Card class="min-w-0" label="Pods by namespace">
    <Bars title="Namespaces" description="Pods in each" bars={props.summary.namespaces.map(s=>({label:s.label,value:s.count,valueLabel:String(s.count),tone:s.label==="Other namespaces"?"muted":"code"}))}/>
  </Card>;
}
/** The last hour's Warning events on this cluster, grouped by reason and object,
 * apart from those about objects Needs attention names. */
function RecentWarnings(props:{warnings:Warnings;openEvents?:()=>void}) {
  const w=()=>props.warnings;
  return <Card class="min-w-0" label="Recent warnings">
    <View class="flex items-center gap-2"><Text role="header" class={`${font.section} text-foreground flex-1`}>Recent warnings</Text>
      <If when={w().total>0}><Text class={`${font.caption} tabular-nums text-muted-foreground`}>{`${w().total} in the last hour`}</Text></If>
      <If when={props.openEvents}><Control compact label="Events" onPress={()=>props.openEvents?.()}/></If></View>
    <If when={w().state==="Failed"||w().state==="Stale"}><Text class={`${font.caption} text-warning`} tooltip={w().message||undefined}>{w().state==="Stale"?"Stale":/forbidden|access denied/i.test(w().message)?"Events are not readable here":"Events could not be read"}</Text></If>
    <If when={w().items.length} else={<If when={w().state==="Ready"}><If when={w().named>0} else={<View class="flex items-center gap-3 py-2"><WorkspaceIcon name="check" class="size-4 text-success"/><Text class={`${font.body} text-foreground`}>No warnings in the last hour.</Text></View>}>
      <Text class={`${font.caption} text-muted-foreground py-2`}>All under Needs attention</Text></If></If>}>
      <View class="gap-0">
        <Each of={w().items} key={i=>`${i.reason}/${i.kind}/${i.namespace}/${i.name}/${i.uid}`}>{i=><View class="py-[6px] gap-[2px] border-t border-line first:border-t-0">
          <View class="flex-row items-center gap-2 min-w-0"><StatusText label={i().reason} tone="warning"/><Text class={`${font.caption} text-foreground flex-1 min-w-0 truncate`}>{`${i().kind} ${i().name}`}</Text>
            <Text class={`${font.caption} tabular-nums text-muted-foreground shrink-0`}>{`${i().count>1?`×${i().count} · `:""}${i().ago}`}</Text></View>
          <Text class={`${font.caption} text-muted-foreground truncate select-text`} tooltip={i().message}>{i().namespace?`${i().namespace} · ${i().message}`:i().message}</Text>
        </View>}</Each>
      </View>
    </If>
  </Card>;
}
/** An object besides a Pod that needs attention: its status beside it, why below. */
function NamedRow(props:{item:Named;inspect?:(uid:string)=>void}) {
  const i=()=>props.item;
  return <View class="gap-0">
    <Control align="start" accessibilityLabel={`Inspect ${i().kind} ${i().namespace?`${i().namespace} / `:""}${i().name}`} label={`${i().kind} ${i().name}`} labelClass="min-w-[96px]" disabled={!props.inspect} onPress={()=>props.inspect?.(i().uid)}>
      <Text class={`${font.caption} text-muted-foreground shrink min-w-0 w-[120px] truncate`}>{i().namespace}</Text>
      <StatusText label={i().status} tone={statusTone(i().status)}/>
      <WorkspaceIcon name="chevron-right" class="size-3 shrink-0"/>
    </Control>
    <If when={i().detail}><Text class={`${font.caption} text-muted-foreground truncate select-text px-3 pb-1`} tooltip={i().detail}>{i().detail}</Text></If>
  </View>;
}

type SortNodes = (key:string, descending:boolean)=>void;
function NodeUsageCard(props:{summary:ClusterSummary;view?:()=>void;sort:SortNodes}){
  const heading=(key:string,title:string)=>{
    const active=()=>props.summary.nodeSort===key;
    const firstDescending=key!=="name";
    const detail=()=>!active()?"":props.summary.nodeDescending?" · Descending":" · Ascending";
    const apply=()=>{
      if (!active()) props.sort(key,firstDescending);
      else if (props.summary.nodeDescending===firstDescending) props.sort(key,!firstDescending);
      else props.sort("",false);
    };
    return <Button accessibilityLabel={`Sort nodes by ${title}${detail()}`} tooltip={`Sort by ${title}${detail()}`}
      onPress={apply} class="h-7 rounded-md hover:bg-hover focus-visible:outline-2 focus-visible:outline-ring"
      classList={{"w-[40%]":key==="name","flex-1":key!=="name"}}>
      <View class="flex-row gap-1 items-center h-full min-w-0">
        <Text class={font.meta} classList={{"text-muted-foreground":!active(),"text-foreground font-semibold":active()}}>{title}</Text>
        <If when={active()} else={<WorkspaceIcon name="chevrons-up-down" tone="muted" class="size-[10px]"/>}>
          <Text class={`${font.caption} text-foreground`}>{props.summary.nodeDescending?"↓":"↑"}</Text>
        </If>
      </View>
    </Button>;
  };
  const meter=(amount?:number|null,memory=false)=><View class="flex-row items-center gap-2 flex-1 min-w-0">
    <View class="h-[6px] flex-1 bg-foreground/10 rounded-full overflow-hidden">
      <If when={amount!=null}><View class="h-full rounded-full" classList={{"bg-primary":!memory,"bg-[#5093ca] dark:bg-[#8cbbe2]":memory}}
        style={{width:`${Math.min(100,amount??0)}%`}}/></If>
    </View>
    <Text class={`${font.caption} text-foreground tabular-nums text-right w-10`}>{amount==null?"—":amount>0&&amount<1?"<1%":Math.round(amount)+"%"}</Text>
  </View>;
  const stale=()=>props.summary.nodeUsage.some(n=>n.stale);
  return <Card label="Node usage">
    <View class="flex-row items-center gap-2">
      <Text role="header" class={`${font.section} text-foreground`}>Node usage</Text>
      <Text class={`${font.caption} text-muted-foreground flex-1 min-w-0 truncate`}>{(props.summary.nodes??0)>props.summary.nodeUsage.length?`${props.summary.nodeUsage.length} of ${props.summary.nodes} nodes`:"All nodes"}</Text>
      <If when={props.view}><Control compact label="View all" accessibilityLabel="View all nodes" onPress={()=>props.view?.()}><WorkspaceIcon name="chevron-right" tone="muted" class="size-3"/></Control></If>
    </View>
    <View class="border-t border-line pt-1">
      <View class="flex-row items-center gap-4 pb-1">
        {heading("name","Node")}
        {heading("cpu","CPU")}
        {heading("memory","Memory")}
      </View>
      <Each of={props.summary.nodeUsage} key={n=>n.uid}>{n=>
        <View class="flex-row gap-4 items-center h-9">
          <Text tooltip={n().name} class={`${font.caption} text-foreground w-[40%] truncate select-text`}>{n().name}</Text>
          {meter(n().cpu)}
          {meter(n().memory,true)}
        </View>
      }</Each>
      <If when={props.summary.nodeMessage||stale()}>
        <Text class={`${font.caption} text-warning pt-1`}>{[stale()?"Stale":"",props.summary.nodeMessage].filter(Boolean).join(" · ")}</Text>
      </If>
    </View>
  </Card>;
}

function ClusterDetails(props:{context?:ContextView;identity:Identity;types:()=>void}){
  const c=()=>props.context;
  return <Card label="Cluster details">
    <View class="flex-row items-center gap-2">
      <Text role="header" class={`${font.section} text-foreground flex-1 min-w-0 truncate`}>Cluster details</Text>
      <Control compact label="Cluster-wide resources" onPress={props.types}><WorkspaceIcon name="chevron-right" tone="muted" class="size-3"/></Control>
    </View>
    <View class="pt-[6px] border-t border-line">
      <ClusterFact icon="cloud" label="Provider" value={providerFor(c()?.tint??"")?.title||c()?.badge||""}/>
      <ClusterFact icon="pin" label="Region" value={c()?.region||""}/>
      <ClusterFact icon="hexagon" label="Kubernetes" value={props.identity.version}/>
      <ClusterFact icon="server" label="API server" value={c()?.server.replace(/^https:\/\//,"")||""}/>
      <ClusterFact icon="user" label="Kubernetes user" value={props.identity.user||"Unavailable"} verified={!!props.identity.user}/>
    </View>
  </Card>;
}

export function Overview(props: { model: WorkspaceView; identity:Identity; context?:ContextView; openTypes:()=>void; openNodes?:()=>void; sortNodes:SortNodes; cluster?: ClusterSummary; warnings?: Warnings; attention?: Attention; pageIssues?: (step:number)=>void; inspect?: (uid:string)=>void; openEvents?: ()=>void; navigate: (action: WorkspaceAction, tabId?:number, container?:string, previous?:boolean, related?:string) => void }) {
  // A refresh never blanks the page: the last answer for this connection and
  // scope stays until the next one arrives.
  const key = () => `${props.model.overview.scopeKey}`;
  const kept = signal<{key:string;view:WorkspaceView["overview"]}|null>(null);
  effect(() => { const o=props.model.overview, k=key(); if(o.total!=null&&!o.loading&&o.kind==="Pods") kept.set({key:k,view:o}); });
  const summary = () => { const o=props.model.overview, k=kept(); return (o.total==null||o.kind!=="Pods")&&k&&k.key===key()?k.view:o; };
  // The metrics request updates independently of the list and its retained counts.
  const metrics = () => props.model.overview.metrics;
  const usage = () => props.model.overview.usage;
  const value = (v:number|null|undefined) => v===null||v===undefined ? "Unknown" : String(v);
  const connected = () => !!props.model.connectionState || summary().fixture;
  const cpu=(v:number|null|undefined)=>v==null?"Unavailable":v<1?`${Math.round(v*1000)}m`:`${+v.toFixed(2)} cores`;
  const memory=(v:number|null|undefined)=>v==null?"Unavailable":v>=1073741824?`${(v/1073741824).toFixed(1)} GiB`:`${(v/1048576).toFixed(1)} MiB`;
  const total=()=>summary().total??0;
  const completed=()=>summary().states.filter(s=>s.label==="Succeeded"||s.label==="Completed").reduce((n,s)=>n+s.count,0);
  const cluster=()=>props.cluster;
  // Needs attention names the cluster's Nodes, Pods, Deployments and
  // HorizontalPodAutoscalers, in that order, and counts them all.
  const attention=()=>props.attention??{total:0,items:[],page:0};
  const nodes=()=>attention().items.filter(i=>i.kind==="Node");
  const workloads=()=>attention().items.filter(i=>i.kind!=="Node");
  const issues=()=>summary().activeIssues==null?null:summary().activeIssues!+attention().total;
  const narrow=signal(false);
  const metadata=()=>[props.model.connection,props.context?.account||summary().scope].filter(Boolean).join(" · ");
  return <Scroll class="flex-1 bg-background" contentClass="px-7 py-6" onLayout={({bounds})=>{if(bounds.size.width)narrow.set(bounds.size.width<856);}}>
    {/* A faint accent wash at the top of the page: the gradient is light, not paint. */}
    <View class="absolute inset-x-0 top-0 h-[240px] bg-linear-to-b from-primary/10 to-transparent pointer-events-none"/>
    <View class="max-w-[1350px] gap-[18px]">
      <View class="flex-row items-center gap-3">
        <View class="flex-1 min-w-0 gap-1">
          <Text role="header" class="text-[24px] leading-8 font-semibold tracking-tight text-foreground">{connected()?"Overview":"Choose a cluster"}</Text>
          <If when={connected()}><Text tooltip={metadata()} class={`${font.body} text-muted-foreground truncate`}>{metadata()}</Text></If>
        </View>
        <If when={connected()}><View class="flex items-center gap-2">
          <If when={!summary().fixture}><View class="rounded-[8px] bg-raised h-8 border border-line w-[184px]"><OverviewScope class="flex-1 min-w-0"/></View></If>
          <Control variant="primary" label="Browse Pods" icon="box" onPress={()=>props.navigate("pods")}/>
        </View></If>
      </View>
      <If when={connected()} else={<View class="items-start"><Control variant="primary" icon="layers" label="All clusters" onPress={()=>props.navigate("connections")}/></View>}>
        {/* The page keeps its layout from the first frame: cards wait with a
            quiet dash; only an unreadable Pods list adds a notice above them. */}
        <If when={summary().total==null&&!summary().loading}><View class="-mx-3"><Notice warning message="Pods unavailable" detail={props.model.status||undefined}
          actions={props.model.signIn.map((label,index)=>({label,accessibilityLabel:label==="Open Terminal"?"Open Terminal for sign-in":undefined,onPress:()=>props.navigate("signIn",index,undefined,undefined,label)}))}/></View></If>
        <View class="gap-5">
          {/* Four answers at one height: what runs it, what runs, what should run, what does not. */}
          <View accessibilityLabel="Cluster health" class="flex gap-3 items-stretch">
            <Metric label="Nodes" action="Browse Nodes" open={props.openNodes} icon="server" pending={cluster()?.nodes==null&&!unreadable(cluster())} value={cluster()?.nodes==null?"—":value(cluster()?.nodesReady)} of={cluster()?.nodes==null?undefined:`${cluster()?.nodes} ready`}
              detail={cluster()?.nodes==null?"Not readable":(cluster()?.nodesCordoned??0)>0?`${cluster()?.nodesCordoned} cordoned`:"All schedulable"} tone={(cluster()?.nodesReady??0)<(cluster()?.nodes??0)?"danger":undefined}/>
            <Metric label="Pods" action="View Pods" open={()=>props.navigate("pods")} icon="box" pending={summary().total==null} value={value(summary().ready)} of={summary().ready==null?undefined:`${total()-completed()} ready`}
              detail={completed()>0?`${completed()} completed · ${total()} in scope`:`${total()} in scope`}/>
            <Metric label="Deployments" action="Browse Deployments" open={()=>props.navigate("deployments")} icon="layers" pending={cluster()?.deployments==null&&!unreadable(cluster())} value={cluster()?.deployments==null?"—":value(cluster()?.deploymentsAvailable)} of={cluster()?.deployments==null?undefined:`${cluster()?.deployments} available`}
              detail={cluster()?.deployments==null?"Not readable":(cluster()?.deployments??0)-(cluster()?.deploymentsAvailable??0)>0?`${(cluster()?.deployments??0)-(cluster()?.deploymentsAvailable??0)} not available`:"All available"}/>
            <Metric label="Needs attention" action="View failing Pods" open={summary().activeIssues?()=>props.navigate("investigate"):undefined} icon="triangle-alert" pending={summary().total==null} value={value(issues())} tone={(issues()??0)>0?"danger":undefined}
              detail={(summary().recovered??0)>0?`${summary().recovered} recovered recently`:(issues()??0)>0?"Named below":"Nothing failing"}/>
          </View>
          <View class="gap-4 min-w-0" classList={{"flex-row":!narrow()}}>
            <View class="min-w-0 gap-4" classList={{"flex-1":!narrow()}}>
              <If when={cluster()?.nodeUsage.length}><NodeUsageCard summary={cluster()!} view={props.openNodes} sort={props.sortNodes}/></If>
              <If when={summary().fixture||!!summary().issues.length||attention().total>0||!props.warnings?.state}>
              <Card class="min-w-0" label="Named issues">
              <View class="flex items-center gap-2"><Text role="header" class={`${font.section} text-foreground flex-1`}>Needs attention</Text><If when={summary().issues.length>0}><Control compact label="Investigate Pods" onPress={()=>props.navigate("investigate")}/></If></View>
              <If when={summary().issues.length||attention().items.length} else={<If when={summary().total!=null}><View class="flex items-center gap-3 py-2"><WorkspaceIcon name="check" class="size-4 text-success"/><Text class={`${font.body} text-foreground`}>{summary().activeIssues==null?"Readiness has not been reported for this scope.":"No active issues in this scope."}</Text></View></If>}>
                <View class="-mx-2">
                <Each of={nodes()} key={item=>item.uid}>{item=><NamedRow item={item()} inspect={props.inspect}/>}</Each>
                <Each of={summary().issues} key={issue=>issue.uid}>{issue=><Control align="start" accessibilityLabel={`Inspect ${issue().namespace} / ${issue().name}`} label={issue().name} labelClass="min-w-[96px]" onPress={()=>props.navigate("inspectIssue",undefined,undefined,undefined,issue().uid)}>
                  <Text class={`${font.caption} text-muted-foreground shrink min-w-0 w-[120px] truncate`}>{issue().namespace}</Text>
                  <StatusText label={issue().recovered?`${issue().status} · recovered`:issue().status} tone={issue().recovered?"muted":statusTone(issue().status)}/>
                  <WorkspaceIcon name="chevron-right" class="size-3 shrink-0"/>
                </Control>}</Each>
                <Each of={workloads()} key={item=>item.uid}>{item=><NamedRow item={item()} inspect={props.inspect}/>}</Each>
                <If when={attention().total>8}><View class="flex-row items-center gap-2"><Control compact label="Previous issues" disabled={!attention().page} onPress={()=>props.pageIssues?.(-1)}/><Text class={font.caption}>{attention().page*8+1}–{attention().page*8+attention().items.length} of {attention().total}</Text><Control compact label="Next issues" disabled={(attention().page+1)*8>=attention().total} onPress={()=>props.pageIssues?.(1)}/></View></If>
                </View>
              </If>
              </Card>
              </If>
              <If when={props.warnings&&props.warnings.state}><RecentWarnings warnings={props.warnings!} openEvents={props.openEvents}/></If>
            </View>
            <View class="min-w-0 gap-4" classList={{"w-[39%]":!narrow()}}>
              <If when={!summary().fixture}><ClusterDetails context={props.context} identity={props.identity} types={props.openTypes}/></If>
              <NamespacesCard summary={summary()}/>
            </View>
          </View>
        </View>
        <If when={metrics()&&!metrics().includes("not requested")}><Card label="Pod resource usage">
          <View class="gap-1"><Text role="header" class={`${font.section} text-foreground`}>Pod resource usage</Text><Text class={`${font.caption} text-muted-foreground`}>{usage().samples?`${usage().samples} reported Pod samples`:metrics()}</Text></View>
          <If when={usage().samples>0}><View accessibilityLabel="Pod usage charts" class="flex gap-7 pt-1">
            <Bars title={`CPU · ${cpu(usage().cpuCores)}`} description="Top reported Pods" bars={usage().cpu.map(s=>({label:s.name,detail:s.namespace,value:s.value,valueLabel:cpu(s.value),tone:"code"}))}/>
            <Bars title={`Memory · ${memory(usage().memoryBytes)}`} description="Top reported Pods" bars={usage().memory.map(s=>({label:s.name,detail:s.namespace,value:s.value,valueLabel:memory(s.value),tone:"code"}))}/>
          </View></If>
        </Card></If>
      </If>
    </View>
  </Scroll>;
}
