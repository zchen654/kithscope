import { SchemaBrowser } from "../components/SchemaBrowser";
import { PodShellAction, WorkloadLogsAction } from "kithscope/workspace";
import { DetailSections } from "../components/DetailSections";
import { computed, effect, List, Scroll, signal, Text, View, untracked, type JSX } from "nsh";

import { Button, Collapsible, Progress, Select } from "nsh/base";
import { NodeUsage, WorkflowForwardPorts, WorkspaceSearch, ResourceWorkflowSearch, ResourceWorkflowScope, ResourceWorkflowTable, ResourceWorkflowInspector, ResourceWorkflowDocument, ResourceDataCopy, ResourceDataValue, ResourceWorkflowEditor, ResourceWorkflowDiff, type ResourceWorkflowView, type TypeCountView, type ResourceWorkflowAction, type ResourceWorkflowCommand, type ResourceTypeView, WorkspaceIcon } from "kithscope/workspace";
import { Control, DocumentPager, FormatChoice, MENU_ITEM, PopupLabel, Disclosure, Solid, popupSurface, popupGlass, Empty, IconButton, Inert, InertWhen, ListCount, Motion, Notice, ScopeBar, ScopeHeader, Section, SectionTabs, StatusText, font } from "../components/Controls";

export const emptyWorkflow:ResourceWorkflowView = {connection:"Disconnected",state:"Disconnected",message:"",listTrust:"",catalogue:[],navigationTypes:[],catalogueOffset:0,catalogueSearch:"",catalogueScope:"all",resultsOffset:0,catalogueResults:[],catalogueMatches:0,catalogueTotal:0,catalogueGeneration:0,canonicalEventType:null,selectedType:null,selectedResource:null,namespaces:[],search:"",sort:"",descending:false,rowTotal:0,knownTotal:null,rowOffset:0,loading:false,refreshing:false,selectedRow:null,inspector:false,inspectorWidth:0,pages:[],activePage:null,resource:null,draftTarget:null,section:"overview",facts:[],detail:{sections:[],status:"",tone:"",limited:false,ports:[],links:[],owners:[]},references:[],managed:[],managedTotal:0,sectionState:"",sectionMessage:"",documentFailure:"",events:[],eventCount:null,valuesHidden:true,dataSupported:false,dataKeys:[],selectedDataKey:null,dataKeyVisible:false,schema:{kind:"",version:"",versions:[],nodes:[],limited:false,message:""},instancesType:null,canEdit:false,editing:false,review:false,editState:"draft",editDirty:false,observationRequired:false,busy:false,editMessage:"",reviewSummary:"",documentFormat:"yaml",documentOffset:0,documentTotal:0,documentNextOffset:null,recent:[],creating:false,serverDefaults:"",summary:{state:"",nodeUsage:[],nodeMessage:"",nodeSort:"",nodeDescending:false},warnings:{state:"",message:"",total:0,named:0,items:[]},attention:{total:0,items:[],page:0},reveal:0,logs:0};
export type SendWorkflow = (action:ResourceWorkflowAction, fields?:Partial<ResourceWorkflowCommand>)=>void;
const groups = [
  {label:"Cluster",icon:"server",kinds:["Node","Namespace","Event","PriorityClass","RuntimeClass","APIService","CertificateSigningRequest","MutatingWebhookConfiguration","ValidatingWebhookConfiguration","ValidatingAdmissionPolicy","ValidatingAdmissionPolicyBinding"]},
  {label:"Workloads",icon:"workflow",kinds:["Pod","Deployment","ReplicaSet","StatefulSet","DaemonSet","Job","CronJob"]},
  {label:"Networking",icon:"network",kinds:["Service","Ingress","EndpointSlice","Endpoints","NetworkPolicy","IngressClass"]},
  {label:"Configuration",icon:"sliders-horizontal",kinds:["ConfigMap","Secret","HorizontalPodAutoscaler","PodDisruptionBudget","ResourceQuota","LimitRange"]},
  {label:"Storage",icon:"database",kinds:["PersistentVolumeClaim","PersistentVolume","StorageClass","VolumeAttachment","CSIDriver","CSINode"]},
  {label:"Access control",icon:"shield",kinds:["ServiceAccount","Role","RoleBinding","ClusterRole","ClusterRoleBinding"]},
  {label:"Custom resources",icon:"file-text",kinds:["CustomResourceDefinition"]},
];
export function typeTitle(type:ResourceTypeView) {
  const known:Record<string,string>={IngressClass:"Ingress classes",HorizontalPodAutoscaler:"Horizontal Pod autoscalers",PodDisruptionBudget:"Pod disruption budgets",ResourceQuota:"Resource quotas",LimitRange:"Limit ranges",CSINode:"CSI nodes",CSIDriver:"CSI drivers",Node:"Nodes",Namespace:"Namespaces",Event:"Events",ReplicaSet:"ReplicaSets",StatefulSet:"StatefulSets",DaemonSet:"DaemonSets",Job:"Jobs",CronJob:"CronJobs",Service:"Services",Ingress:"Ingresses",EndpointSlice:"EndpointSlices",Endpoints:"Endpoints",NetworkPolicy:"NetworkPolicies",ConfigMap:"ConfigMaps",Secret:"Secrets",PersistentVolumeClaim:"PersistentVolumeClaims",PersistentVolume:"PersistentVolumes",StorageClass:"StorageClasses",ServiceAccount:"ServiceAccounts",Role:"Roles",RoleBinding:"RoleBindings",ClusterRole:"ClusterRoles",ClusterRoleBinding:"ClusterRoleBindings",CustomResourceDefinition:"CustomResourceDefinitions",PriorityClass:"Priority classes",RuntimeClass:"Runtime classes",APIService:"API services",CertificateSigningRequest:"Certificate signing requests",MutatingWebhookConfiguration:"Mutating webhooks",ValidatingWebhookConfiguration:"Validating webhooks",ValidatingAdmissionPolicy:"Admission policies",ValidatingAdmissionPolicyBinding:"Admission policy bindings"};
  return known[type.kind]??type.kind.replace(/([a-z])([A-Z])/g,"$1 $2")+(type.kind.endsWith("s")?"":"s");
}
/** A notice leads with its first sentence; the rest is its detail. */
const headline = (message:string) => { const i=message.indexOf(". "); return i<0?message:message.slice(0,i); };
const rest = (message:string) => { const i=message.indexOf(". "); return i<0?"":message.slice(i+2); };
/** A type's apiVersion as kubectl writes it: `v1` for the core group. */
export const apiVersion = (type:ResourceTypeView) => type.group?`${type.group}/${type.version}`:type.version;

type SidebarCount={total:number;issues?:number};
/** The sidebar's kinds by purpose. Standard destinations stay visible; only kinds the cluster serves enable them. */
export function ResourceNavigation(props:{countForKind:(id:number)=>TypeCountView|null;model:ResourceWorkflowView;active:boolean;nativeRoute:string;podCount?:SidebarCount|null;deploymentCount?:SidebarCount|null;connected:boolean;fixture:boolean;select:(type:ResourceTypeView)=>void;discover:()=>void;nativeGo:(route:"pods"|"deployments")=>void;send:SendWorkflow}) {
  // A new workspace starts with the cluster resources visible. An existing
  // workload workspace keeps its group and subsequent disclosure choices.
  const expanded=signal<string[]>([]);
  let initialized=false;
  effect(()=>{
    if(!props.connected||initialized)return;
    initialized=true;
    expanded.set(props.fixture?["Workloads"]:["Cluster"]);
  });
  let priorRoute="";
  effect(()=>{
    const route=props.nativeRoute;
    if(route===priorRoute)return;
    priorRoute=route;
    if((route==="pods"||route==="deployments")&&!untracked(expanded).includes("Workloads"))
      expanded.set([...untracked(expanded),"Workloads"]);
  });
  // Each generic list's size, remembered per connection and namespace scope once
  // it has loaded without a search. Only the selected type's list is watched;
  // another's count is its last known or background count.
  const scopeKey=()=>`${props.model.connection}|${props.model.namespaces.join(",")}`;
  const seen=signal<Record<number,{total:number;seenAt:number;key:string}>>({});
  let seenGeneration=untracked(()=>props.model.catalogueGeneration);
  effect(()=>{
    const m=props.model, id=m.selectedType;
    if(seenGeneration!==m.catalogueGeneration) {
      seenGeneration=m.catalogueGeneration;
      seen.set({});
    }
    if(id==null||m.state!=="Ready"||m.loading||m.refreshing||m.search) return;
    const key=scopeKey(), all=untracked(()=>seen()), prior=all[id];
    if(prior&&prior.total===m.rowTotal&&prior.key===key) return;
    seen.set({...all,[id]:{total:m.rowTotal,seenAt:Date.now(),key}});
  });
  let watching:number|null=null;
  effect(()=>{
    const id=props.model.selectedType??null;
    if(watching!=null&&watching!==id) {
      const all=untracked(()=>seen()), left=all[watching];
      if(left) seen.set({...all,[watching]:{...left,seenAt:Date.now()}});
    }
    watching=id;
  });
  const countFor=(id:number|undefined):SidebarCount|null=>{
    if(id==null) return null;
    // The newer of the last loaded list and the background count: opening a
    // kind keeps its count on screen while its list loads.
    const s=seen()[id], c=s&&s.key===scopeKey()?s:null;
    const p=props.countForKind(id);
    const best=c&&(!p||c.seenAt>=p.seenAt)?c:p;
    return best?{total:best.total}:null;
  };
  const reduced=Motion();
  // Reduce motion changes how the next open or close moves; reading it untracked
  // keeps a change from re-running the open groups' reveal (a visible flicker).
  const revealGroups=()=>{expanded();return untracked(()=>!reduced());};
  // Share discovery lookups across labels, counts and actions in this snapshot.
  const standard=computed(()=>{
    const byKind=new Map<string,ResourceTypeView>();
    for(const t of props.model.navigationTypes) {
      if(t.kind==="Event"&&t.id!==props.model.canonicalEventType) continue;
      const known=byKind.get(t.kind);
      if(!known||(!known.preferred&&t.preferred)) byKind.set(t.kind,t);
    }
    return byKind;
  });
  const available=(kind:string)=>standard().get(kind);
  const custom=computed(()=>{
    const ids=new Set(props.model.navigationTypes.map(t=>t.id));
    return props.model.catalogue.filter(t=>!ids.has(t.id));
  });
  const unavailable=(kind:string)=>!props.connected?`Connect a cluster to view ${typeTitle({kind} as ResourceTypeView)}`:props.model.state==="Loading"?"Checking API availability…":"This resource type was not reported by the selected cluster";
  return <View class="gap-1">
    <Each of={groups} key={g=>g.label}>{g=><Collapsible open={expanded().includes(g().label)} reveal={revealGroups()} content={<View class="pl-5 gap-1">
        <If when={g().label==="Workloads"}>
          <Control align="start" compact label="Pods" selected={(!props.active&&props.nativeRoute==="pods")} onPress={()=>props.nativeGo("pods")}>
            <If when={props.podCount}>{c=><ListCount total={c().total} issues={c().issues}/>}</If></Control>
          <Control align="start" compact label="Deployments" selected={(!props.active&&props.nativeRoute==="deployments")} onPress={()=>props.nativeGo("deployments")}>
            <If when={props.deploymentCount}>{c=><ListCount total={c().total}/>}</If></Control>
        </If>
        <Each of={g().kinds.filter(kind=>kind!=="Pod"&&kind!=="Deployment")} key={kind=>kind}>{kind=><Control align="start" compact label={typeTitle({kind:kind()} as ResourceTypeView)} tooltip={available(kind())?`${apiVersion(available(kind())!)} · ${kind()}`:unavailable(kind())} disabled={!available(kind())} selected={props.active&&props.model.selectedType===available(kind())?.id} onPress={()=>{const type=available(kind());if(type)props.select(type);}}>
          <If when={countFor(available(kind())?.id)}>{c=><ListCount total={c().total}/>}</If></Control>}</Each>
        <If when={g().label==="Custom resources"}>
          <Each of={custom()} key={t=>t.id}>{t=><Control align="start" compact label={typeTitle(t())+(custom().some(other=>other.kind===t().kind&&other.id!==t().id)?` · ${apiVersion(t())}`:"")} tooltip={`${apiVersion(t())} · ${t().kind}`} selected={props.active&&props.model.selectedType===t().id} onPress={()=>props.select(t())}>
            <If when={countFor(t().id)}>{c=><ListCount total={c().total}/>}</If></Control>}</Each>
          <If when={!custom().length}><Text class={`${font.caption} text-muted-foreground px-3 py-1`}>{!props.connected?"Connect a cluster to discover custom resources":props.model.state==="Loading"?"Discovering custom resources…":"No custom resources reported"}</Text></If>
        </If>
      </View>}>
      <Disclosure label={g().label} icon={g().icon} expanded={expanded().includes(g().label)} onPress={()=>{initialized=true;expanded.set(expanded().includes(g().label)?expanded().filter(v=>v!==g().label):[...expanded(),g().label]);}}/>
    </Collapsible>}</Each>
    <Control align="start" compact weight="medium" label="All resource types" accessibilityLabel="All resource types" icon="compass" selected={props.active&&props.model.selectedType==null&&props.model.activePage==null&&!props.model.editing} onPress={props.discover} />
    <If when={props.model.catalogueTotal>128}><View class="px-3 gap-1"><Text class={`${font.meta} tabular-nums text-muted-foreground`}>Types {props.model.catalogueOffset+1}–{props.model.catalogueOffset+props.model.catalogue.length} of {props.model.catalogueTotal}</Text><View class="flex gap-1"><Control align="start" compact label="Previous types" disabled={!props.model.catalogueOffset} onPress={()=>props.send("cataloguePage",{offset:Math.max(0,props.model.catalogueOffset-128)})}/><Control align="start" compact label="Next types" disabled={props.model.catalogueOffset+props.model.catalogue.length>=props.model.catalogueTotal} onPress={()=>props.send("cataloguePage",{offset:props.model.catalogueOffset+128})}/></View></View></If>
  </View>;
}

const sectionItems=[{id:"overview",title:"Overview"},{id:"data",title:"Data"},{id:"events",title:"Events"},{id:"document",title:"YAML"},{id:"schema",title:"Schema"},{id:"relationships",title:"Related"}];

/** Kithscope Glass card on expanded pages. */
function PageCard(props:{title?:string;action?:JSX.Element;children:JSX.Element}) {
  return <View class="rounded-xl border border-line shadow-sm bg-raised min-w-0">
    <If when={props.title}><View class="flex items-center gap-2 px-4 pt-3 pb-2"><Text role="header" class={`${font.section} text-foreground flex-1 min-w-0 truncate`}>{props.title}</Text>{props.action}</View></If>
    <View class="px-4 pb-4" classList={{"pt-4":!props.title}}>{props.children}</View>
  </View>;
}
/** The expanded page's key figures: its primary section's first facts, and its ports. */
function SummaryStrip(props:{model:ResourceWorkflowView}) {
  const tiles=()=>{
    const first=props.model.detail.sections.find(s=>!s.advanced&&!s.hierarchy&&s.fields.length);
    const facts=(first?.fields??[]).filter(f=>f.value&&f.value!=="—").slice(0,4).map(f=>({label:f.name,value:f.value.split("\n").join(" · ")}));
    const ports=props.model.detail.ports.length;
    return ports?[...facts.slice(0,3),{label:"Ports",value:String(ports)}]:facts;
  };
  return <If when={props.model.section==="overview"&&tiles().length}><View class="flex flex-wrap gap-[10px] px-5 pt-3 pb-1 shrink-0">
    <Each of={tiles()} key={t=>t.label}>{t=><View class="flex-1 min-w-[160px] rounded-xl border border-line shadow-sm bg-raised px-[14px] py-3 gap-[2px]" accessibilityLabel={`${t().label} ${t().value}`}>
      <Text class={`${font.caption} text-muted-foreground`}>{t().label}</Text>
      <Text class="text-[20px] leading-[26px] font-semibold text-foreground truncate select-text">{t().value}</Text>
    </View>}</Each>
  </View></If>;
}
/** Related resources the rail lists before "All N" opens Related. */
const RAIL_RELATIONS=10;
/** The expanded page: ports and details in cards, related resources and identity in a rail. */
function PageFacts(props:{model:ResourceWorkflowView;send:SendWorkflow}) {
  const width=signal(0);
  const wide=()=>width()>=1000;
  const r=()=>props.model.resource;
  return <View class="flex-1 min-h-0" onLayout={({bounds})=>{if(width()!==bounds.size.width)width.set(bounds.size.width);}}><Scroll class="flex-1 min-h-0"><View class="px-5 py-[18px] max-w-[1360px] gap-4" classList={{"flex-row items-start":wide()}}>
    <View class="flex-1 min-w-0 gap-4">
      <If when={props.model.detail.ports.length>0}><PageCard><WorkflowForwardPorts active/></PageCard></If>
      <If when={r()?.kind==="Node"}><PageCard><NodeUsage/></PageCard></If>
      <PageCard title="Details"><DetailSections identity={`${r()?.origin}:${r()?.uid||r()?.title}`} detail={props.model.detail} loading={props.model.sectionState==="Loading"} onOpen={id=>props.send("openLink",{id})}><ManagedResources model={props.model} send={props.send}/></DetailSections></PageCard>
    </View>
    <View class="gap-4 min-w-0" classList={{"w-[340px] shrink-0":wide()}}>
      <If when={props.model.references.length}><PageCard title="Relationships" action={<If when={props.model.references.length>RAIL_RELATIONS}><Control compact label={`All ${props.model.references.length}`} accessibilityLabel="Show all related resources" onPress={()=>props.send("selectSection",{value:"relationships"})}/></If>}><View class="gap-[6px]"><Each of={props.model.references.slice(0,RAIL_RELATIONS)} key={x=>x.id}>{x=><View class="flex items-center gap-2 px-[10px] py-2 rounded-lg border border-line min-w-0">
        <Text class={`${font.meta} text-muted-foreground w-[76px] shrink-0 truncate`}>{x().kind}</Text>
        <View class="flex-1 min-w-0"><Control compact align="start" label={x().name||x().error||x().role} tooltip={x().error||undefined} accessibilityLabel={`${x().kind} / ${x().namespace?`${x().namespace} / `:""}${x().name}`} disabled={!x().available||!x().name} onPress={()=>props.send("openRelated",{id:x().id})}/></View>
      </View>}</Each></View></PageCard></If>
      <PageCard title="Identity"><View>
        <Each of={[["Kind",r()?.kind??""],["Namespace",r()?.namespace||"Cluster-scoped"],["Context",r()?.origin??""],["UID",r()?.uid||"Not reported"]]} key={f=>f[0]}>{f=><View class="flex gap-3 py-[7px] border-b border-line"><Text class={`${font.caption} text-muted-foreground w-[96px] shrink-0`}>{f()[0]}</Text><Text class={`${font.caption} text-foreground select-text flex-1 min-w-0`}>{f()[1]}</Text></View>}</Each>
      </View></PageCard>
    </View>
  </View></Scroll></View>;
}

/** One bounded model is shared by the inspector and expanded resource page. */
function Facts(props:{model:ResourceWorkflowView;send:SendWorkflow;inspector?:boolean}) {
  if(!props.inspector&&props.model.section==="overview") return <PageFacts model={props.model} send={props.send}/>;
  return <Scroll class="flex-1 min-h-0"><View classList={{"px-4 py-4":!!props.inspector,"px-5 py-[18px] max-w-[1040px]":!props.inspector}}>
    <If when={props.model.section==="overview"&&props.model.detail.ports.length>0}><View class="pb-4"><WorkflowForwardPorts active/></View></If>
    <If when={props.model.section==="overview"&&props.model.resource?.kind==="Node"}><NodeUsage/></If>
    <If when={props.model.section!=="relationships"}><DetailSections identity={`${props.model.resource?.origin}:${props.model.resource?.uid||props.model.resource?.title}`} detail={props.model.detail} loading={props.model.sectionState==="Loading"} onOpen={id=>props.send("openLink",{id})}><ManagedResources model={props.model} send={props.send}/></DetailSections></If>
    <If when={props.model.section==="relationships"&&props.model.facts.length>0}><Section title="Observed relationships"><View class="gap-3"><Each of={props.model.facts} key={f=>f.name}>{fact=><View class="gap-1"><Text class={`${font.caption} text-muted-foreground`}>{fact().name}</Text><Text class={`${font.body} select-text`}>{fact().value}</Text></View>}</Each></View></Section></If>
    <If when={props.model.section==="relationships"||props.model.references.length>0}><Section title="Related resources" last>
      <If when={props.model.references.length} else={<Empty message={props.model.sectionState==="Loading"?"Loading related resources":"No related resources reported"}/>}>
        <View class="gap-2 items-start"><Each of={props.model.references} key={r=>r.id}>{r=><View class="gap-1"><Text class={`${font.caption} text-muted-foreground`}>{r().role}{r().namespace?` · ${r().namespace}`:""}</Text><If when={!!r().name}><Control outlined compact icon="arrow-right" label={`${r().kind} / ${r().name}`} accessibilityLabel={`${r().kind} / ${r().namespace?`${r().namespace} / `:""}${r().name}`} disabled={!r().available} onPress={()=>props.send("openRelated",{id:r().id})}/></If><If when={r().summary}><Text class={`${font.caption} text-muted-foreground select-text`}>{r().summary}</Text></If><If when={r().error}><Text class={`${font.caption} text-muted-foreground`}>{r().error}</Text></If></View>}</Each></View>
      </If>
    </Section></If>
  </View></Scroll>;
}

/** Events as the native inspector draws them (`resource_overview::events_section`): newest first, a
 *  warning above when owned reads were denied or bounded, and each card's type in its tone, time,
 *  the owned object it is about (opening it), reason and message. */
function EventCards(props:{model:ResourceWorkflowView;send:SendWorkflow;inspector?:boolean}) {
  const cards=()=>props.model.events;
  const ready=()=>props.model.sectionState==="Ready";
  return <Scroll class="flex-1 min-h-0"><View classList={{"px-4 py-4":!!props.inspector,"px-5 py-[18px] max-w-[1040px]":!props.inspector}}>
    <Section title="Events for this resource" last><View accessibilityLabel="Resource events" class="w-full min-w-0">
      <If when={ready()&&props.model.sectionMessage}><Text class={`${font.caption} text-warning select-text mb-3`}>{props.model.sectionMessage}</Text></If>
      <If when={cards().length} else={<If when={ready()}><Empty message="No events reported"/></If>}>
        {/* The list opens with a hairline; each card closes with one. */}
        <View class="w-full min-w-0 border-t border-line pt-3"><Each of={cards()} key={e=>e.id}>{e=><View class="pb-4 gap-[6px] border-b border-line" classList={{"mb-4":e().id<cards().length}}>
          <View class="flex-row items-center gap-2"><StatusText label={e().kind} tone={e().warning?"warning":"muted"}/><View class="flex-1"/><Text class={`${font.caption} text-muted-foreground`}>{e().when}</Text></View>
          <If when={e().object}><If when={e().openable} else={<Text class={`${font.caption} text-muted-foreground select-text`}>{e().object}</Text>}>
            <Button accessibilityLabel={`Open ${e().object}`} onPress={()=>props.send("openEvent",{id:e().id})} class="self-start rounded-(--radius) hover:bg-hover focus:outline-2 focus:outline-ring"><Text class={`${font.caption} text-muted-foreground`}>{e().object}</Text></Button>
          </If></If>
          <If when={e().error}><Text class={`${font.caption} text-warning select-text`}>{e().error}</Text></If>
          <If when={e().reason}><Text class={`${font.label} text-foreground select-text`}>{e().reason}</Text></If>
          <If when={e().message}><Text class={`${font.caption} text-muted-foreground select-text`}>{e().message}</Text></If>
        </View>}</Each></View>
      </If>
    </View></Section>
  </View></Scroll>;
}

/** An Argo CD Application's or Flux object's managed resources; each opens on the same connection. */
function ManagedResources(props:{model:ResourceWorkflowView;send:SendWorkflow}) {
  const m=()=>props.model.managed;
  return <If when={props.model.section==="overview"&&m().length>0}><View class="mb-5"><Section title="Managed resources" count={props.model.managedTotal||m().length} last>
    <View accessibilityLabel="Managed resources" class="gap-2 items-start"><Each of={m()} key={r=>r.id}>{r=><View class="gap-1">
      <Control outlined compact icon="arrow-right" label={`${r().kind} / ${r().name}`} accessibilityLabel={`Managed ${r().kind} / ${r().namespace?`${r().namespace} / `:""}${r().name}`} disabled={!r().available} onPress={()=>props.send("openRelated",{id:r().id})}/>
      <If when={r().namespace||r().summary}><Text class={`${font.caption} text-muted-foreground select-text`}>{[r().namespace,r().summary].filter(Boolean).join(" · ")}</Text></If>
      <If when={r().error}><Text class={`${font.caption} text-muted-foreground`}>{r().error}</Text></If>
    </View>}</Each></View>
    <If when={props.model.managedTotal>m().length}><Text class={`${font.caption} text-warning`}>{`First ${m().length} of ${props.model.managedTotal}`}</Text></If>
  </Section></View></If>;
}

/** The resource's health as a status pill hugging its words, the list row's one-line summary beside it. */
function HealthLine(props:{health:string;detail:string;tone:string;inline?:boolean}) {
  return <If when={props.health}><View class="flex-row items-center gap-[10px] min-w-0" classList={{"mt-2":!props.inline}}>
    <StatusText label={props.health} tone={props.tone==="danger"?"danger":props.tone==="warning"?"warning":props.tone==="success"?"success":"muted"}/>
    <If when={props.detail&&props.detail!=="—"}><Text class={`${font.caption} text-muted-foreground shrink min-w-0 truncate`}>{props.detail}</Text></If>
  </View></If>;
}

/** Key names/sizes cross the bridge; revealed content remains in the native editor. */
function DataKeys(props:{model:ResourceWorkflowView;send:SendWorkflow}) {
  const query=signal("");
  const inert=Inert();
  let identity="";
  const keys=()=>props.model.dataKeys.filter(k=>`${k.name} ${k.source}`.toLowerCase().includes(query().toLowerCase()));
  effect(()=>{const next=`${props.model.resource?.origin}:${props.model.resource?.uid}`;if(next!==identity){identity=next;query.set("");}});
  const visible=(id:number)=>props.model.dataKeyVisible&&props.model.selectedDataKey===id;
  return <Scroll class="flex-1 min-h-0"><View class="px-4 py-4 gap-3">
      <If when={props.model.dataKeys.length>8}><WorkspaceSearch disabled={inert()} label="Filter data keys" placeholder="Filter key names" value={query()} onChange={({value})=>query.set(value)}/></If>
      <Each of={keys()} key={key=>key.id}>{key=><View class="py-2 gap-2 border-b border-line min-w-0">
        <View class="flex items-start gap-3 min-w-0"><View class="flex-1 min-w-0 gap-1"><Text class={`${font.bodyStrong} font-mono text-foreground select-text`}>{key().name}</Text><Text class={`${font.meta} text-muted-foreground`}>{key().size}</Text></View>
          <If when={visible(key().id)}><ResourceDataCopy/></If>
          <Control compact label={visible(key().id)?"Hide":"Reveal"} accessibilityLabel={`${visible(key().id)?"Hide":"Reveal"} key ${key().name}`} disabled={props.model.sectionState==="Loading"} onPress={()=>props.send(visible(key().id)?"hideDataKey":"revealDataKey",{id:key().id})}/>
        </View>
        <If when={visible(key().id)} else={<If when={props.model.selectedDataKey===key().id&&props.model.sectionState==="Loading"}><Text class={`${font.caption} text-muted-foreground`}>Loading value…</Text></If>}>
          <If when={props.model.sectionMessage}><Text class={`${font.caption} text-muted-foreground`}>{props.model.sectionMessage}</Text></If>
          <View class="min-h-0" style={{height:Math.min(256,Math.max(40,12+Math.ceil(props.model.documentTotal/64)*18))}}><ResourceDataValue class="flex-1 min-h-0"/></View>
        </If>
        <If when={props.model.selectedDataKey===key().id&&props.model.sectionState==="Failed"}><Text class={`${font.caption} text-destructive`}>{props.model.sectionMessage}</Text></If>
      </View>}</Each>
      <If when={!props.model.dataKeys.length&&props.model.sectionState!=="Loading"}><Empty message="No data keys reported"/></If>
      <If when={props.model.dataKeys.length>=128}><Text class={`${font.caption} text-muted-foreground`}>Showing up to 128 keys</Text></If>
      <If when={props.model.dataKeys.length>0&&!keys().length}><Empty message="No key names match"/></If>
  </View></Scroll>;

}

/** The shown resource's reviewed operations, as in its list row's menu. */
function ResourceActions(props:{actions:string[];send:SendWorkflow}) {
  const solid=Solid();
  return <If when={props.actions.length>0}><Select accessibilityLabel="Resource actions" items={props.actions.map(a=>({value:a,title:a}))} value={null}
    onChange={({value})=>{if(value!==null)props.send("operate",{value});}}
    popupClass={popupSurface(solid())} popupStyle={{minWidth:200,...popupGlass(solid())}}
    listClass="max-h-[360px]" itemClass={MENU_ITEM}
    renderItem={entry=><PopupLabel title={entry.title} current={false} check={false}/>}
    trigger={<Button accessibilityLabel="Resource actions" tooltip="Actions" class="size-7 items-center justify-center rounded-(--radius) text-muted-foreground hover:bg-hover focus:outline-2 focus:outline-ring"><WorkspaceIcon name="ellipsis" class="size-4"/></Button>}/></If>;
}
/** The generic inspector and page share the native inspector's anatomy. */
function Detail(props:{model:ResourceWorkflowView;send:SendWorkflow;inspector?:boolean}) {
  const r=()=>props.model.resource;
  const context=()=>`${r()?.kind} · ${r()?.origin} / ${r()?.namespace||"Cluster-scoped"}`;
  return <View accessibilityLabel={`Resource details ${r()?.kind} ${r()?.title}`} class="flex-1 min-h-0" classList={{"bg-raised":!!props.inspector,"bg-background":!props.inspector}}>
    <If when={props.inspector} else={<View class="shrink-0"><View class="px-5 pt-5 pb-1 gap-1">
      <Text class={`${font.caption} text-muted-foreground select-text`}>{context()}{!r()?.uid?" · read-only, no UID reported":""}</Text>
      <View class="flex items-center gap-3 min-h-8">
        <Text role="header" class={`${font.display} text-foreground shrink min-w-0 select-text`}>{r()?.title}</Text>
        <View class="flex-1 min-w-0"><HealthLine inline health={props.model.detail.status} detail={r()?.healthDetail??""} tone={props.model.detail.tone}/></View>
        <ResourceActions actions={r()?.actions??[]} send={props.send}/>
        <Control outlined compact icon="refresh-cw" label="Refresh" accessibilityLabel="Refresh resource" disabled={props.model.busy} onPress={()=>props.send("refreshPage")}/>
      </View>
    </View><SummaryStrip model={props.model}/></View>}>
      <View class="px-4 pt-[14px] pb-3 shrink-0">
        <View class="flex items-start gap-1"><Text role="header" class={`${font.title} text-foreground flex-1 min-w-0 truncate select-text mt-1`}>{r()?.title}</Text>
          <ResourceActions actions={r()?.actions??[]} send={props.send}/>
          <IconButton regular label="Open resource in tab" disabled={!r()?.uid} icon="maximize-2" onPress={()=>props.send("openSelected")}/>
          <IconButton regular label="Close resource inspector" icon="x" onPress={()=>props.send("closeInspector")}/></View>
        <Text class={`${font.caption} text-muted-foreground truncate mt-1`}>{context()}{!r()?.uid?" · read-only, no UID reported":""}</Text>
        <HealthLine health={props.model.detail.status} detail={r()?.healthDetail??""} tone={props.model.detail.tone}/>
      </View>
    </If>
    <SectionTabs items={sectionItems.filter(s=>s.id!=="data"||props.model.dataSupported).map(s=>s.id==="events"?{...s,count:props.model.eventCount}:s)} value={props.model.section} onSelect={value=>props.send("selectSection",{value})} prefix="Resource section " inset={props.inspector?"inspector":"page"}/>
    <PodShellAction/>
    <WorkloadLogsAction/>
    <If when={props.model.sectionState==="Loading"}><Text class={`px-5 py-3 ${font.caption} text-muted-foreground`}>Loading {sectionItems.find(s=>s.id===props.model.section)?.title}</Text></If>
    {/* Loaded Events carry their partial-read warning above the cards instead. */}
    <If when={props.model.section!=="data"&&(props.model.section!=="events"||props.model.sectionState!=="Ready")}><Notice message={props.model.sectionMessage} warning/></If>
    <If when={props.model.section==="data"}><Notice message={props.model.documentFailure} warning/></If>
    <If when={props.model.section==="overview"||props.model.section==="relationships"||props.model.section==="events"} else={<View class="flex-1 min-h-0">
      <If when={props.model.section!=="data"&&props.model.section!=="schema"}><View class="py-2 flex items-center gap-2 border-b border-line" classList={{"px-4":!!props.inspector,"px-5":!props.inspector}}>
        <FormatChoice format={props.model.documentFormat} accessibilityLabel="Document format" onChoose={value=>props.send("setFormat",{value})}/>
        <If when={props.model.valuesHidden&&props.model.section==="document"}><Control outlined compact label="Reveal values" disabled={props.model.busy} onPress={()=>props.send("revealValues")}/></If>
        <View class="flex-1"/>
        <If when={props.model.section==="document"}><Control outlined compact label="Edit" disabled={!props.model.canEdit||props.model.busy} onPress={()=>props.send("beginEdit")}/></If>
      </View></If>
      <If when={props.model.section==="data"} else={<If when={props.model.section==="schema"} else={<ResourceWorkflowDocument class="flex-1 min-h-0"/>}><SchemaBrowser model={props.model} send={props.send}/></If>}><DataKeys model={props.model} send={props.send}/></If>
      <If when={props.model.section!=="schema"}><DocumentPager inset={props.inspector?"px-4":"px-5"} offset={props.model.documentOffset} total={props.model.documentTotal} next={props.model.documentNextOffset} onPage={offset=>props.send("documentPage",{offset})}/></If>
    </View>}><If when={props.model.section==="events"} else={<Facts model={props.model} send={props.send} inspector={props.inspector}/>}><EventCards model={props.model} send={props.send} inspector={props.inspector}/></If></If>
  </View>;
}

/** Discovery filters run before pagination, independent of the sidebar page. */
function TypeList(props:{model:ResourceWorkflowView;openType:(type:ResourceTypeView)=>void;send:SendWorkflow;countForKind:(id:number)=>TypeCountView|null}){
  const inert=Inert(),width=signal(900);
  const m=()=>props.model;
  const wide=()=>width()>800;
  const scopes=[{id:"all",title:"All"},{id:"cluster",title:"Cluster-wide"},{id:"namespaced",title:"Namespaced"}];
  const count=()=>m().catalogueMatches===m().catalogueTotal?String(m().catalogueTotal):`${m().catalogueMatches} of ${m().catalogueTotal}`;
  const rows=computed(()=>{
    const standard=new Set(m().navigationTypes.map(t=>t.id));
    return m().catalogueResults.map(t=>{
      const g=standard.has(t.id)?groups.find(g=>g.kinds.includes(t.kind))??groups[0]:groups[groups.length-1];
      return {t,g};
    }).sort((a,b)=>groups.indexOf(a.g)-groups.indexOf(b.g)||a.g.kinds.indexOf(a.t.kind)-b.g.kinds.indexOf(b.t.kind));
  });
  const query=(value:string)=>props.send("searchCatalogue",{text:value});
  return <View class="flex-1 min-h-0 min-w-0" onLayout={({bounds})=>{if(bounds.size.width)width.set(bounds.size.width);}}>
    <View class="px-5 pt-4 pb-3 gap-3 shrink-0">
      <View class="flex-row flex-wrap items-center gap-3">
        <View class="flex-1 min-w-[210px] gap-[2px]">
          <View class="flex-row items-center gap-2">
            <Text role="header" class={`${font.display} text-foreground`}>All resource types</Text>
            <If when={m().catalogueTotal}><Text class={`${font.caption} text-muted-foreground bg-raised rounded-[5px] px-[6px] py-[2px] tabular-nums`}>{count()}</Text></If>
          </View>
          <Text class={`${font.caption} text-muted-foreground truncate`}>{m().connection} · API discovery</Text>
        </View>
        <View class="flex-row rounded-[9px] p-[2px] bg-raised">
          <Each of={scopes} key={v=>v.id}>{scope=>
            <Control compact selected={m().catalogueScope===scope().id} label={scope().title} accessibilityLabel={scope().id==="all"?"Both resource scopes":`${scope().title} resource types`}
              onPress={()=>props.send("searchCatalogue",{value:scope().id})}/>
          }</Each>
        </View>
        <IconButton regular icon="refresh-cw" label="Refresh types" disabled={m().loading||m().state==="Disconnected"} onPress={()=>props.send("refreshCatalogue")}/>
      </View>
      <If when={m().catalogueTotal}><View class="flex-row items-center gap-2">
        <WorkspaceSearch listShortcut disabled={inert()} label="Search resource types" placeholder="Find a kind or API group" value={m().catalogueSearch} onChange={({value})=>query(value)} class="flex-1 min-w-0"/>
        <If when={m().catalogueSearch}><Control compact label="Clear search" onPress={()=>query("")}/></If>
      </View></If>
    </View>
    <If when={m().catalogueTotal} else={<View class="px-5 gap-3 items-start">
      <Text class={`${font.section} text-foreground`}>{m().state==="Disconnected"?"Connect a cluster to browse resources":m().state==="Loading"?"Checking available resource types":"Resource catalogue unavailable"}</Text>
      <If when={m().state!=="Disconnected"}><Control label="Refresh resource types" icon="refresh-cw" disabled={m().loading} onPress={()=>props.send("refreshCatalogue")}/></If>
    </View>}>
      <View class="flex-row items-center px-5 gap-3 h-9 bg-raised border-y border-line shrink-0">
        <Text class={`${font.label} flex-1 min-w-0 text-muted-foreground`}>Kind</Text>
        <Text class={`${font.label} flex-1 min-w-0 text-muted-foreground`}>API version</Text>
        <Text class={`${font.label} w-[114px] text-muted-foreground`}>Scope</Text>
        <If when={wide()}>
          <Text class={`${font.label} w-[132px] text-muted-foreground`}>Group</Text>
          <Text class={`${font.label} w-[80px] text-muted-foreground`}>Resources</Text>
        </If>
        <View class="size-3"/>
      </View>
      <If when={m().catalogueMatches} else={<Empty message="No resource types match"/>}>
        <List accessibilityLabel="Resource type list" class="flex-1 min-h-0" each={rows()} keyExtractor={item=>String(item.t.id)} estimatedItemSize={42}>
          {item=>{
            const t=()=>item().t;
            return <Button accessibilityLabel={`List ${typeTitle(t())}`} disabled={inert()} tooltip={`${t().kind} · ${apiVersion(t())}`} onPress={()=>props.openType(t())}
              class="h-[42px] px-5 border-b border-line justify-center hover:bg-hover focus:bg-selection focus-visible:outline-2 focus-visible:outline-ring">
              <View class="w-full min-w-0 flex-row gap-3 items-center">
                <View class="flex-1 min-w-0 flex-row items-center gap-2">
                  <WorkspaceIcon tone="muted" name={item().g.icon} class="size-[14px] shrink-0"/>
                  <Text class={`${font.body} text-foreground flex-1 min-w-0 truncate`}>{typeTitle(t())}</Text>
                </View>
                <Text class={`${font.caption} font-mono text-muted-foreground flex-1 min-w-0 truncate`}>{apiVersion(t())}</Text>
                <View class="flex-row items-center gap-2 w-[114px]">
                  <WorkspaceIcon tone="muted" name={t().namespaced?"box":"globe"} class="size-3"/>
                  <Text class={`${font.caption} text-muted-foreground`}>{t().namespaced?"Namespaced":"Cluster-wide"}</Text>
                </View>
                <If when={wide()}>
                  <Text class={`${font.caption} w-[132px] truncate text-muted-foreground`}>{item().g.label}</Text>
                  <Text class={`${font.caption} w-[80px] tabular-nums text-foreground`}>{props.countForKind(t().id)?.total??"—"}</Text>
                </If>
                <WorkspaceIcon name="chevron-right" tone="muted" class="size-3"/>
              </View>
            </Button>;
          }}
        </List>
      </If>
      <If when={m().catalogueMatches>128}>
        <View class="px-5 py-2 flex-row items-center gap-2 border-t border-line">
          <Text class={`${font.caption} text-muted-foreground tabular-nums flex-1`}>{m().resultsOffset+1}–{m().resultsOffset+rows().length} of {m().catalogueMatches}</Text>
          <Control label="Previous" compact disabled={!m().resultsOffset} onPress={()=>props.send("searchCatalogue",{offset:Math.max(0,m().resultsOffset-128)})}/>
          <Control label="Next" compact disabled={m().resultsOffset+rows().length>=m().catalogueMatches} onPress={()=>props.send("searchCatalogue",{offset:m().resultsOffset+128})}/>
        </View>
      </If>
    </If>
  </View>;
}

export function ResourceWorkflowPage(props:{countForKind:(id:number)=>TypeCountView|null;model:ResourceWorkflowView;send:SendWorkflow;openType:(type:ResourceTypeView)=>void}) {
  // One bounded presentation snapshot survives only to draw the inspector exit.
  // The host immediately disables its actions/AX when the accepted preview closes.
  const preview=signal(props.model);
  const confirmDiscard=signal(false);
  effect(()=>{if(props.model.inspector&&props.model.resource)preview.set(props.model);});
  // A first load keeps the kind's background count; with none known the header
  // shows no badge until the list arrives (never a "Loading" placeholder).
  const count=()=>props.model.loading?(props.model.knownTotal!=null?String(props.model.knownTotal):""):props.model.state==="Failed"?"Count unknown":String(props.model.rowTotal);
  const draft=()=>props.model.draftTarget;
  return <View class="flex-1 min-w-0 min-h-0 bg-background">
    <InertWhen when={props.model.editing||props.model.activePage!=null}><View accessibilityElementsHidden={props.model.editing||props.model.activePage!=null} class={`flex-1 min-h-0 ${props.model.editing||props.model.activePage!=null?"hidden":""}`}>
      <If when={props.model.selectedResource} else={<View class="flex-1 min-h-0">
        <TypeList model={props.model} openType={props.openType} send={props.send} countForKind={props.countForKind}/>
      </View>}>
        <ScopeHeader title={props.model.selectedResource?typeTitle(props.model.selectedResource):""} count={count()}
          tools={<View class="flex-row items-center gap-1"><If when={props.model.selectedResource?.creatable}><IconButton regular icon="plus" label={`New ${props.model.selectedResource?.kind}`} tooltip={`New ${props.model.selectedResource?.kind} (⌘N)`} onPress={()=>props.send("newResource",{id:props.model.selectedType??undefined,namespaces:props.model.namespaces.length===1?props.model.namespaces:undefined})}/></If><Control compact icon="refresh-cw" label="Refresh" accessibilityLabel="Refresh list" disabled={props.model.loading} onPress={()=>props.send("selectType",{id:props.model.selectedType??undefined})}/></View>}>
          <ScopeBar>
            <If when={props.model.selectedResource?.namespaced} else={<View class="h-full px-3 flex items-center shrink-0"><Text class={`${font.caption} text-muted-foreground`}>Cluster-scoped</Text></View>}><ResourceWorkflowScope class="h-full shrink min-w-[132px]"/></If>
            <View class="w-px h-full bg-input"/>
            <ResourceWorkflowSearch class="flex-1 min-w-[120px] h-full"/>
          </ScopeBar>
        </ScopeHeader>
        {/* Cached or retained rows are on screen while a newer list arrives: one quiet line, no "Loading". */}
        <View class="h-0 shrink-0"><If when={props.model.refreshing}><Progress indeterminate accessibilityLabel="Refreshing list" class="absolute left-0 right-0 -top-[2px] h-[2px]" trackClass="h-[2px] w-full" indicatorClass="h-[2px] w-full bg-primary/50"/></If></View>
        <View class="shrink-0" style={{marginRight:props.model.inspector?props.model.inspectorWidth+8:0}}><Notice message={headline(props.model.message)} danger={props.model.listTrust==="No rows could be loaded."} warning={!!props.model.listTrust} detail={rest(props.model.message)} trust={props.model.listTrust} label={props.model.message?"List notice":undefined}/></View>
        <View class="flex-1 min-h-0"><ResourceWorkflowTable class="flex-1 min-h-0"/></View>
        {/* Masks the table's trailing 8pt gutter beside the card, as on the native inspector. */}
        <If when={props.model.inspector}><View class="absolute right-0 top-0 bottom-0 w-2 bg-background"/></If>
        <ResourceWorkflowInspector><If when={!!preview().resource}><Detail inspector model={preview()} send={props.send}/></If></ResourceWorkflowInspector>
      </If>
    </View></InertWhen>
    <If when={!props.model.editing&&props.model.activePage!=null}><View class="absolute inset-0 bg-background"><Detail model={props.model} send={props.send}/></View></If>
    <If when={props.model.editing}><View class="absolute inset-0 bg-background">
      <View class="px-5 pt-4 pb-2 flex flex-wrap gap-2 items-center"><Text role="header" class={`${font.display} text-foreground`}>{props.model.creating?(props.model.review?`Create ${draft()?.kind} ${draft()?.title}`:`New ${draft()?.kind||"resource"}`):props.model.review?"Review change":"Edit resource"}</Text>
        <If when={props.model.editDirty&&!props.model.review}><Text accessibilityLabel="Draft has local changes" class={`${font.meta} text-warning bg-warning-surface px-[6px] py-[2px] rounded`}>Edited</Text></If>
        <View class="flex-1"/>
        <Control label={props.model.editDirty?"Keep draft & close":"Close"} disabled={props.model.busy} onPress={()=>{confirmDiscard.set(false);props.send("closeEdit");}}/>
        <If when={props.model.editDirty}><Control label="Discard draft" variant="destructive" disabled={props.model.busy} onPress={()=>{if(props.model.editDirty&&!confirmDiscard())confirmDiscard.set(true);else{confirmDiscard.set(false);props.send("discardEdit");}}}/></If></View>
      <If when={confirmDiscard()&&props.model.editDirty}><View accessibilityLabel="Discard confirmation" class="mx-5 mt-1 px-3 py-2 rounded-md bg-danger-surface flex items-center gap-2"><Text class={`${font.body} text-foreground flex-1`}>Discard local changes to {draft()?.kind} {draft()?.title}? They cannot be recovered.</Text><Control compact label="Keep editing" onPress={()=>confirmDiscard.set(false)}/><Control compact label="Discard draft" accessibilityLabel="Confirm discard" variant="destructive" disabled={props.model.busy} onPress={()=>{confirmDiscard.set(false);props.send("discardEdit");}}/></View></If>
      <If when={props.model.creating} else={<Text class={`px-5 pt-2 ${font.caption} text-muted-foreground select-text`}>{draft()?.kind} {draft()?.title} · {draft()?.origin} / {draft()?.namespace||"Cluster-scoped"} · UID {draft()?.uid}</Text>}><Text class={`px-5 pt-2 ${font.caption} text-muted-foreground`}>{draft()?.origin}</Text></If>
      <Notice message={props.model.editMessage}/>
      <If when={props.model.review&&props.model.creating}><View accessibilityLabel="Review summary" class="mx-5 mt-3 px-3 py-[10px] rounded-md bg-card gap-1">
        <Text class={`${font.bodyStrong} text-foreground select-text`}>Create {draft()?.kind} {draft()?.title} in {draft()?.namespace||"the cluster"} on {draft()?.origin}.</Text>
        <If when={props.model.serverDefaults}><Text class={`${font.caption} text-muted-foreground pt-1`}>Filled in by the server</Text><Text class={`${font.caption} font-mono text-foreground select-text`}>{props.model.serverDefaults}</Text></If>
      </View></If>
      <If when={props.model.review&&!props.model.creating}><View accessibilityLabel="Review summary" class="mx-5 mt-3 px-3 py-[10px] rounded-md bg-card gap-1">
        <Text class={`${font.bodyStrong} text-foreground select-text`}>Apply replaces {draft()?.kind} {draft()?.title} in {draft()?.namespace||"the cluster"} on {draft()?.origin}. The server rechecks its UID and version.</Text>
        <Text class={`${font.caption} text-muted-foreground select-text`}>{props.model.reviewSummary}</Text>
      </View></If>
      <View class="flex-1 min-h-0 px-5 py-3"><If when={props.model.review} else={<ResourceWorkflowEditor class="flex-1 min-h-0"/>}><ResourceWorkflowDiff class="flex-1 min-h-0"/></If></View>
      <View class="px-5 py-3 flex flex-wrap items-center gap-2 border-t border-line"><If when={props.model.section!=="data"}><FormatChoice format={props.model.documentFormat} accessibilityLabel="Draft format" disabled={props.model.busy||props.model.review||props.model.observationRequired} onChoose={value=>props.send("setFormat",{value})}/></If><If when={!props.model.creating}><Control label="Check original target" disabled={props.model.busy} onPress={()=>props.send("observeEdit")}/></If><If when={!props.model.creating}><Control label="Reload from cluster" disabled={props.model.busy||props.model.observationRequired} onPress={()=>props.send("reloadEdit")}/></If><If when={props.model.creating&&props.model.observationRequired}><Control label="Check whether it was created" disabled={props.model.busy} onPress={()=>props.send("observeEdit")}/></If><View class="flex-1"/><If when={props.model.review}><Control label="Back to draft" disabled={props.model.busy} onPress={()=>props.send("backToDraft")}/></If><If when={!props.model.review}><Control label="Validate & review" variant={props.model.review?undefined:"primary"} disabled={props.model.busy||props.model.review||props.model.observationRequired} onPress={()=>props.send("reviewEdit")}/></If><If when={props.model.review}><Control label={props.model.creating?"Create":"Apply reviewed change"} variant={props.model.review?"primary":undefined} disabled={props.model.busy||!props.model.review||props.model.editState!=="review"} onPress={()=>props.send("applyEdit")}/></If></View>
    </View></If>
  </View>;
}
