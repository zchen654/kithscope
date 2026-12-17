import { platform, signal, untracked, Text, View } from "nsh";
import { Command, type CommandItem, type CommandRef } from "nsh/base";
import { ConfirmKeys, WorkspaceIcon, type ResourceTypeView, type ResourceWorkflowView, type WorkspaceView } from "kithscope/workspace";
import { font } from "./Controls";
import { apiVersion, typeTitle } from "../pages/ResourceWorkflow";

/** What Go to opens. */
export type GoToChoice =
  | {kind:"recent";uid:string}
  | {kind:"type";type:ResourceTypeView}
  | {kind:"native";route:"pods"|"deployments"}
  | {kind:"new";type?:ResourceTypeView}
  | {kind:"page";page:"overview"|"types"|"forwards"|"settings"|"connections"}
  | {kind:"connect";id:number}
  | {kind:"terminal";copy:boolean}
  | {kind:"helm";install?:boolean};

/** kubectl's short names, matched as typed. */
const SHORT:Record<string,string[]> = {Pod:["po"],Deployment:["deploy"],StatefulSet:["sts"],DaemonSet:["ds"],ReplicaSet:["rs"],Service:["svc"],ConfigMap:["cm"],Namespace:["ns"],Node:["no"],PersistentVolume:["pv"],PersistentVolumeClaim:["pvc"],Ingress:["ing"],ServiceAccount:["sa"],CronJob:["cj"],HorizontalPodAutoscaler:["hpa"],NetworkPolicy:["netpol"],CustomResourceDefinition:["crd","crds"],Endpoints:["ep"],Event:["ev"],PodDisruptionBudget:["pdb"],StorageClass:["sc"],ResourceQuota:["quota"],LimitRange:["limits"],PriorityClass:["pc"],IngressClass:["ingressclass"],CertificateSigningRequest:["csr"]};
/** Kinds New resource has a template for. */
const TEMPLATES = ["Deployment","Service","ConfigMap","Secret","Job","CronJob","StatefulSet","DaemonSet","Ingress","PersistentVolumeClaim","Namespace","ServiceAccount","Pod"];

function badge(kind:string) {
  const short = SHORT[kind]?.[0];
  return (short ?? (kind.replace(/[a-z]/g,"").slice(0,3) || kind.slice(0,3))).toUpperCase().slice(0,4);
}
function age(seconds:number) {
  const s = Math.max(0, Date.now()/1000 - seconds);
  return s<60?"now":s<3600?`${Math.floor(s/60)}m`:s<86400?`${Math.floor(s/3600)}h`:`${Math.floor(s/86400)}d`;
}

/** One type per kind and group: the preferred version, and only the canonical Event. */
export function servedTypes(model:ResourceWorkflowView) {
  const navigationIds=new Set(model.navigationTypes.map(t=>t.id));
  const all=[...model.navigationTypes,...model.catalogue.filter(t=>!navigationIds.has(t.id))]
    .filter(t=>t.kind!=="Event"||t.id===model.canonicalEventType);
  const key=(t:ResourceTypeView)=>`${t.group}/${t.kind}`;
  const preferred=new Set(all.filter(t=>t.preferred).map(key));
  return all.filter(t=>t.preferred||!preferred.has(key(t)));
}

/** ⌘P: Recent resources, kinds and actions on the current connection. It never searches the cluster. */
export function GoTo(props:{model:WorkspaceView;workflow:ResourceWorkflowView;choose:(choice:GoToChoice)=>void;close:()=>void}) {
  const query = signal("");
  const highlighted = signal<string|null>(null);
  const choose = (id:string|null) => { const c=id?choices.get(id):undefined; if(c){props.close();props.choose(c.choice);} };
  const choices = new Map<string,{choice:GoToChoice;badge:string;meta:string}>();
  const items = () => {
    choices.clear();
    const list:CommandItem[] = [];
    const add = (id:string,label:string,group:string,choice:GoToChoice,tag:string,meta:string,keywords:string[]=[],shortcut?:string) => {
      choices.set(id,{choice,badge:tag,meta});
      list.push({id,label,group,keywords,shortcut});
    };
    for(const r of props.workflow.recent) {
      const keywords=[r.kind,`${r.kind}/${r.name}`];
      if(r.namespace) keywords.push(`${r.namespace}/${r.name}`);
      add(`r:${r.uid}`,r.name,"Recent",{kind:"recent",uid:r.uid},badge(r.kind),`${r.kind}${r.namespace?` · ${r.namespace}`:""} · ${age(r.seen)}`,keywords);
    }
    const types = servedTypes(props.workflow);
    const connected = props.workflow.connection&&props.workflow.connection!=="Disconnected";
    // Pods and Deployments open their native lists.
    const native = (kind:string,title:string,route:"pods"|"deployments") => add(`k:${kind}`,title,"Kinds",{kind:"native",route},badge(kind),kind==="Pod"?"v1":"apps/v1",[kind,...(SHORT[kind]??[]),...(kind==="Deployment"?["deployments.apps","apps/v1"]:[])]);
    if(connected) { native("Pod","Pods","pods"); native("Deployment","Deployments","deployments"); }
    const kindCounts=new Map<string,number>();
    for(const t of types) kindCounts.set(t.kind,(kindCounts.get(t.kind)??0)+1);
    for(const t of types) {
      if(t.kind==="Pod"&&!t.group||t.kind==="Deployment"&&t.group==="apps") continue;
      const duplicate = (kindCounts.get(t.kind)??0)>1;
      const keywords=[t.kind,t.plural,...(SHORT[t.kind]??[])];
      if(t.group) keywords.push(apiVersion(t),`${t.plural}.${t.group}`);
      add(`k:${t.id}`,typeTitle(t)+(duplicate?` · ${t.group||"core"}`:""),"Kinds",{kind:"type",type:t},badge(t.kind),apiVersion(t),keywords);
    }
    if(connected) add("a:new","New resource","Actions",{kind:"new"},"+","",["create","yaml"],"mod+n");
    if(connected) for(const kind of TEMPLATES) {
      const t = types.find(o=>o.kind===kind&&o.creatable);
      if(t) add(`a:new:${t.id}`,`New ${kind}`,"Actions",{kind:"new",type:t},"+",apiVersion(t),["create",t.plural,...(SHORT[kind]??[])]);
    }
    if(connected&&platform.os==="macos") {
      add("a:terminal","Open Terminal","Actions",{kind:"terminal",copy:false},"›_","",["shell","kubectl","console"],"ctrl+`");
      add("a:terminal-env","Copy KUBECONFIG export","Actions",{kind:"terminal",copy:true},"›_","",["shell","kubectl","environment"]);
    }
    add("a:overview","Overview","Actions",{kind:"page",page:"overview"},"·","");
    add("a:helm","Helm releases","Actions",{kind:"helm"},"·","",["chart","release"]);
    if(connected) add("a:helm-install","Install chart","Actions",{kind:"helm",install:true},"+","Helm",["helm","chart","install","release"]);
    add("a:types","All resource types","Actions",{kind:"page",page:"types"},"·","",["discovery","api"]);
    if(props.model.forwards.length||props.model.recentForwards.length) add("a:forwards","Forwards","Actions",{kind:"page",page:"forwards"},"⇄","",["port","forward"]);
    add("a:settings","Settings","Actions",{kind:"page",page:"settings"},"·","",["preferences"],"mod+comma");
    for(const c of props.model.connections) if(!c.live) add(`c:${c.id}`,`Connect to ${c.name}`,"Actions",{kind:"connect",id:c.id},"◎",c.context!==c.name?c.context:"",["switch","context","cluster",c.context]);
    add("a:connections","Manage connections","Actions",{kind:"page",page:"connections"},"◎","",["kubeconfig","context"]);
    return list;
  };
  // The rows are made once per opening and the palette filters them natively:
  // rows that change under an open palette can outrun its paced creation.
  const rows = untracked(items);
  // The backdrop is a sibling behind the panel, so a press on the panel
  // never reaches it and the panel is no control of its own for VoiceOver.
  return <View focusable={false} class="absolute inset-0 items-center pt-[64px] px-4">
    <View focusable={false} accessibilityLabel="Close Go to" class="absolute inset-0" onPress={props.close}/>
    <View focusable={false} class="w-[620px] max-w-full rounded-xl bg-popover border border-line shadow-xl overflow-hidden">
      <Command autoFocus filterable accessibilityLabel="Go to" searchAccessibilityLabel="Go to a kind, a recent resource or an action"
        placeholder="Go to a kind, a recent resource or an action" items={rows} query={query()}
        onQueryChange={({query:q})=>query.set(q)}
        ref={(r:CommandRef)=>setTimeout(()=>r.focus(),0)}
        onHighlightChange={({highlighted:h})=>highlighted.set(h)}
        onSelect={({id})=>choose(id)}
        onCancel={props.close}
        searchBarClass="h-[52px] px-4 gap-[10px] flex-row items-center border-b border-line"
        searchClass="flex-1 min-w-0 h-[52px] text-[16px] leading-[22px] text-foreground text-left"
        searchPrefix={<WorkspaceIcon name="search" class="size-4 shrink-0 text-muted-foreground"/>}
        searchSuffix={<Text class={`${font.meta} text-muted-foreground bg-muted px-2 py-[2px] rounded-md shrink-0 max-w-[200px] truncate`} tooltip={props.model.connection}>{props.model.connection}</Text>}
        listClass="max-h-[420px] p-[6px]"
        groupClass={`px-[10px] pt-[10px] pb-1 ${font.meta} font-semibold text-muted-foreground`}
        itemClass="h-9 px-[10px] rounded-lg flex-row items-center gap-[10px] focus:bg-hover"
        separator={false}
        renderItem={entry=>{const c=choices.get(entry.id);return <View class="flex-1 min-w-0 flex-row items-center gap-[10px]">
          <View class="w-11 h-[22px] shrink-0 rounded-md bg-muted items-center justify-center"><Text class="text-[10px] leading-3 font-bold text-muted-foreground">{c?.badge??""}</Text></View>
          <Text class={`${font.body} font-medium text-foreground truncate flex-1 min-w-0`} tooltip={entry.label}>{entry.label}</Text>
          <If when={c?.meta}><Text class={`${font.caption} text-muted-foreground shrink-0 max-w-[230px] truncate`} tooltip={c?.meta}>{c?.meta}</Text></If>
          <If when={entry.shortcutLabel}><Text class={`${font.meta} text-muted-foreground shrink-0`}>{entry.shortcutLabel}</Text></If>
        </View>;}}
        empty={<View class="h-9 px-[10px] justify-center"><Text class={`${font.caption} text-muted-foreground`}>No kind, recent resource or action matches “{query()}”</Text></View>}
        footer={<View class="h-[34px] px-[14px] flex-row items-center gap-4 border-t border-line"><Text class={`${font.meta} text-muted-foreground`}>↑↓ Choose</Text><Text class={`${font.meta} text-muted-foreground`}>↩ Open</Text><Text class={`${font.meta} text-muted-foreground`}>esc Close</Text></View>}
      />
    </View>
    {/* Native keys outrank a list's own Return and Escape, wherever the focus is. */}
    <ConfirmKeys onKey={({value})=>value==="enter"?choose(highlighted()):props.close()}/>
  </View>;
}
