import { computed, effect, signal, List, Scroll, Text, View, type ListRef } from "nsh";
import { Button } from "nsh/base";
import { AppMark, KubeconfigDrop, WorkspaceIcon, WorkspaceSearch, type ConnectionsView, type ContextView } from "kithscope/workspace";
import { Choice, Control, FlavourTile, IconButton, Inert, font, isConnected } from "../components/Controls";
import { ConnectActions, profileLabel, providers, providerFor } from "../components/CloudConnect";
import { ConnectionEditor, type SendConnections, noContext } from "../components/Connections";

const order=["Recent","Name","Provider"];
const provider=(c:ContextView)=>providerFor(c.tint)?.title||c.badge||"Kubernetes";
const summary=(c:ContextView)=>c.meta||[c.account,c.region].filter(Boolean).join(" · ")||c.server||c.source;
const recentFirst=(a:ContextView,b:ContextView)=>Number(!!b.state)-Number(!!a.state)||(b.lastUsed??0)-(a.lastUsed??0);
function elapsed(at?:number|null){
  if(!at)return "Never";
  const minutes=Math.floor((Date.now()/1000-at)/60);
  if(minutes<1)return "Just now";
  if(minutes<60)return `${minutes} min ago`;
  const hours=Math.floor(minutes/60);
  if(hours<24)return `${hours} hr ago`;
  const days=Math.floor(hours/24);
  return days===1?"Yesterday":days<14?`${days} days ago`:days<56?`${Math.floor(days/7)} weeks ago`:new Date(at*1000).toISOString().slice(0,10);
}

export function useClusterLibrary(model:()=>ConnectionsView){
  const filter=signal("all"),query=signal(""),sort=signal("Recent"),requested=signal<number|null>(null);
  const detail=signal(false),edit=signal<number|null>(null);
  const all=computed(()=>[...model().clouds,...model().files.flatMap(f=>f.contexts)].sort(recentFirst));
  const available=computed(()=>{
    const counts=new Map<string,number>();
    for(const c of all())if(c.tint)counts.set(c.tint,(counts.get(c.tint)??0)+1);
    return providers.filter(p=>counts.has(p.code.toLowerCase())).map(p=>({badge:p.code,id:p.code.toLowerCase(),title:p.label,count:counts.get(p.code.toLowerCase())!}));
  });
  const favorites=computed(()=>all().filter(c=>c.favorite));
  const recent=computed(()=>all().filter(c=>c.lastUsed!=null).slice(0,5));
  const filters=()=>[
    {id:"all",title:"All clusters",icon:"layers",count:all().length},
    {id:"fav",title:"Favorites",icon:"star",count:favorites().length},
    {id:"recent",title:"Recent",icon:"history",count:recent().length},
  ];
  const title=()=>filter()==="all"?"Clusters":[...filters(),...available()].find(f=>f.id===filter())?.title??"Clusters";
  const selectFilter=(id:string)=>{filter.set(id);query.set("");requested.set(null);detail.set(false);};
  const grouped=()=>filter()==="all"&&!query().trim();
  const rows=computed(()=>{
    const group=filter()==="all"?all():filter()==="fav"?favorites():filter()==="recent"?recent():all().filter(c=>c.tint===filter());
    const words=query().toLowerCase().trim().split(/\s+/).filter(Boolean);
    const matches=group.filter(c=>{
      if(!words.length)return true;
      const tokens=[c.name,c.context,c.meta,c.account,c.namespace,c.region,c.cloudScope,c.clusterId,c.badge,provider(c),c.source,c.server,c.user,c.plugin,c.certificateName,c.credential,c.method,c.state?model().identity.user:""].join(" ").toLowerCase();
      return words.every(w=>tokens.includes(w));
    });
    if(sort()==="Name")matches.sort((a,b)=>a.name.localeCompare(b.name));
    if(sort()==="Provider")matches.sort((a,b)=>provider(a).localeCompare(provider(b)));
    if(grouped())matches.sort((a,b)=>Number(b.favorite)-Number(a.favorite));
    return matches;
  });
  const selected=computed(()=>rows().find(c=>c.id===requested())??rows()[0]);
  const current=computed(()=>all().find(c=>!!c.state));
  const editing=computed(()=>all().find(c=>c.id===edit()));
  effect(()=>{if(!["all","fav","recent"].includes(filter())&&!available().some(p=>p.id===filter()))selectFilter("all");});
  return {all,available,filters,filter,selectFilter,query,sort,requested,detail,edit,editing,title,grouped,rows,selected,current};
}
type Library=ReturnType<typeof useClusterLibrary>;
export function Brand(props:{title:string}){
  return <View class="h-[62px] px-5 flex-row items-center gap-[10px] shrink-0" desktop={{windowDrag:true}}>
    <AppMark class="size-9 shrink-0"/><Text class={`${font.title} text-foreground`}>{props.title}</Text>
  </View>;
}

export function LibrarySidebar(props:{lib:Library;settings:()=>void;help:()=>void;back?:()=>void}){
  const l=props.lib;
  const count=(n:number)=><Text class={`${font.caption} text-muted-foreground tabular-nums`}>{n}</Text>;
  const inert=Inert();
  return <View class="flex-1 min-h-0 pb-[10px]">
    <Brand title="Kithscope"/>
    <Scroll class="flex-1 min-h-0" contentClass="px-[14px] pt-3 pb-4 gap-1">
      <Each of={l.filters()} key={f=>f.id}>{f=>
        <Control align="start" weight="medium" icon={f().icon} label={f().title} selected={l.filter()===f().id} onPress={()=>l.selectFilter(f().id)}>{count(f().count)}</Control>
      }</Each>
      <If when={l.available().length}>
        <Text class={`${font.meta} font-semibold text-muted-foreground px-3 pt-6 pb-1`}>Providers</Text>
        <Each of={l.available()} key={f=>f.id}>{p=>
          <Button accessibilityLabel={p().title} selected={l.filter()===p().id} disabled={inert()} onPress={()=>l.selectFilter(p().id)}
            class="h-8 px-[7px] justify-center rounded-[8px] hover:bg-hover focus:bg-hover focus:outline-2 focus:outline-ring selected:bg-selection">
            <View class="flex-row items-center gap-2 pr-1">
              <FlavourTile badge={p().badge} tint={p().id} name={p().title} size="sm"/>
              <Text class={`${font.body} flex-1 min-w-0 truncate text-foreground`} classList={{"font-semibold text-sidebar-accent-foreground":l.filter()===p().id}}>{p().title}</Text>
              {count(p().count)}
            </View>
          </Button>
        }</Each>
      </If>
    </Scroll>
    <View class="mx-[14px] border-t border-line pt-2 gap-1">
      <If when={props.back}><Control align="start" icon="layout-dashboard" label="Return to workspace" onPress={()=>props.back?.()}/></If>
      <Control align="start" label="Settings" icon="settings" onPress={props.settings}><Text class={`${font.meta} text-muted-foreground`}>⌘,</Text></Control>
      <Control align="start" label="Help" icon="circle-help" onPress={props.help}><Text class={`${font.meta} text-muted-foreground`}>⌘/</Text></Control>
    </View>
  </View>;
}

function Star(props:{c:ContextView;send:SendConnections;inspector?:boolean}){
  const inert=Inert();
  const action=()=>props.c.favorite?`Remove ${props.c.name} from favorites`:`Favorite ${props.c.name}`;
  return <Button disabled={inert()} selected={props.c.favorite} accessibilityLabel={action()+(props.inspector?" in details":"")} tooltip={action()}
    onPress={()=>props.send("favorite",{id:props.c.id,flag:!props.c.favorite})} class="size-7 shrink-0 rounded-[7px] items-center justify-center focus:outline-2 focus:outline-ring hover:bg-hover focus:bg-hover">
    <WorkspaceIcon name={props.c.favorite?"star-fill":"star"} tone={props.c.favorite?"warning":"muted"} class="size-[15px]"/>
  </Button>;
}
export function ClusterFact(props:{label:string;value:string;icon:string;warning?:boolean;verified?:boolean;short?:string}){
  return <If when={props.value}><View class="min-h-[29px] flex-row items-center gap-[7px]">
    <WorkspaceIcon name={props.icon} tone="muted" class="size-[13px] shrink-0"/>
    <Text class={`${font.caption} text-muted-foreground shrink-0`}>{props.label}</Text>
    <View class="flex-1 min-w-0 flex-row justify-end items-center gap-1">
      <If when={props.verified}><WorkspaceIcon name="check" tone="success" class="size-3 shrink-0"/></If>
      <Text tooltip={props.value} class={`${font.body} min-w-0 shrink truncate select-text text-right`} classList={{"text-warning":!!props.warning,"text-foreground":!props.warning}}>{props.short||props.value}</Text>
    </View>
  </View></If>;
}

function Inspector(props:{c:ContextView;model:ConnectionsView;send:SendConnections;edit:()=>void;connect:()=>void;switching:boolean}){
  const c=()=>props.c;
  const file=()=>c().method==="file";
  const live=()=>isConnected(c().state);
  return <Scroll class="flex-1 min-w-0 min-h-0" contentClass="pb-5">
    <View class="rounded-[15px] bg-raised border border-line px-[18px] py-5 gap-[13px]">
      <View class="flex-row items-center gap-2 pb-1">
        <FlavourTile name={c().name} badge={c().badge} tint={c().tint} size="lg"/>
        <View class="flex-1 min-w-0 gap-[2px] pl-[2px]">
          <Text class={`${font.title} text-foreground truncate`} tooltip={c().name}>{c().name}</Text>
          <Text class={`${font.caption} text-muted-foreground truncate`}>{provider(c())}</Text>
        </View>
        <View class="flex-row items-center"><Star inspector c={c()} send={props.send}/><IconButton regular icon="pencil" label={`Edit ${c().name}`} onPress={props.edit}/></View>
      </View>
      <If when={c().server||c().region||c().context!==c().name||c().cloudScope}>
        <View class="border-t border-line pt-[10px]">
          <ClusterFact icon="briefcase" label={c().badge==="GKE"?"Project":"Subscription"} value={["AKS","GKE"].includes(c().badge)?c().cloudScope:""}/>
          <ClusterFact icon="pin" label="Region" value={c().region}/>
          <ClusterFact icon="server" label={c().private?"Private API":"API server"} value={c().server.replace(/^https:\/\//,"")}/>
          <ClusterFact icon="network" label="Context" value={file()&&c().context!==c().name?c().context:""}/>
          <ClusterFact icon="cluster" label="Cluster ID" value={c().clusterId!==c().name?c().clusterId:""}/>
        </View>
      </If>
      <View class="border-t border-line pt-[10px]">
        <ClusterFact icon="shield" label="Authentication" value={file()?(c().credential||"Kubeconfig"):c().method==="browser"?"Browser sign-in":(providerFor(c().tint)?.cli||"CLI")}/>
        <ClusterFact icon="user" label="Kubeconfig user" value={file()?c().user:""}/>
        <ClusterFact icon="file-text" label="Certificate CN" value={c().certificateName}/>
        <ClusterFact icon="square-terminal" label="Credential plugin" value={c().plugin}/>
        <ClusterFact icon="calendar" label="Expires" warning={!!c().warning} value={c().expires}/>
        <ClusterFact icon="folder" label="Kubeconfig" value={file()?c().source:""} short={c().source.length>28?c().source.split(/[/\\]/).slice(-2).join("/"):undefined}/>
        <ClusterFact icon={c().method==="cli"?"square-terminal":"user"} label={c().method==="cli"?profileLabel(c().badge):live()?"Signed in as":"Last signed in as"} value={file()?"":c().account}/>
        <ClusterFact icon="user" label="Kubernetes user" verified={!!props.model.identity.user} value={live()?(props.model.identity.user||"Unavailable"):""}/>
        <If when={c().warning}><Text class={`${font.caption} text-warning pt-1`}>{c().warning}</Text></If>
      </View>
      <View class="border-t border-line pt-[10px]">
        <ClusterFact icon="history" label="Last connected" value={elapsed(c().lastUsed)}/>
        <View class="flex-row items-center gap-[7px]">
          <WorkspaceIcon name="box" tone="muted" class="size-[13px]"/>
          <Text class={`${font.caption} text-muted-foreground`}>Namespace</Text>
          <View class="flex-1 min-w-0"/>
          <View class="max-w-[62%] shrink"><Control compact outlined label={c().namespace||"All namespaces"} accessibilityLabel="Edit initial namespace" onPress={props.edit}><WorkspaceIcon name="pencil" tone="muted" class="size-3"/></Control></View>
        </View>
      </View>
      <If when={c().state} else={
        <Control variant="primary" label={props.switching?"Switch cluster":"Connect"} accessibilityLabel={`Connect ${c().name}`} onPress={props.connect}>
          <Text class={`${font.label} text-primary-foreground`}>↵</Text>
        </Control>}>
        <Control outlined label={c().state==="Connecting"?"Cancel connection":"Disconnect"} icon="logout" onPress={()=>props.send("disconnect")}/>
      </If>
    </View>
  </Scroll>;
}

function ClusterRow(props:{c:ContextView;chosen:boolean;select:()=>void;send:SendConnections;compact:boolean;heading:string}){
  const c=()=>props.c;
  const hovered=signal(false);
  const state=()=>c().state==="Live"?"Connected":c().state||c().warning||(c().lastUsed?elapsed(c().lastUsed):"Never used");
  return <View>
    <If when={props.heading}><View class="flex-row h-[39px] pt-1 px-1 items-center gap-[6px]">
      <If when={props.heading==="Favorites"}><WorkspaceIcon name="star" tone="muted" class="size-3"/></If>
      <Text class={`${font.label} text-muted-foreground`}>{props.heading}</Text>
    </View></If>
    <View class="h-[60px] flex-row items-center pr-3 rounded-[10px] border"
      onMouseEnter={()=>hovered.set(true)} onMouseLeave={()=>hovered.set(false)}
      classList={{"bg-selection border-primary/30":props.chosen,"border-transparent":!props.chosen,"bg-hover":hovered()&&!props.chosen}}>
      <Button accessibilityLabel={`Select ${c().name}`} tooltip={c().context} selected={props.chosen} onPress={props.select}
        class="h-full flex-1 min-w-0 pl-3 pr-2 justify-center rounded-[9px] focus-visible:outline-2 focus-visible:outline-ring">
        <View class="flex-row items-center gap-3 w-full">
          <FlavourTile badge={c().badge} tint={c().tint} name={c().name} size="lg"/>
          <View class="flex-1 min-w-0 gap-[2px]">
            <Text class={`${font.section} text-foreground truncate`}>{c().name}</Text>
            <Text class={`${font.caption} text-muted-foreground truncate`} tooltip={summary(c())}>{summary(c())}</Text>
          </View>
          <If when={!props.compact||c().state||c().warning}>
            <Text tooltip={state()} class={`${font.caption} text-right max-w-[36%] truncate`}
              classList={{"text-success":c().state==="Live","text-warning":!!c().warning&&c().state!=="Live"||c().state==="Limited access","text-muted-foreground":!c().warning&&c().state!=="Live"&&c().state!=="Limited access"}}>{state()}</Text>
          </If>
        </View>
      </Button>
      <View classList={{"opacity-50":!c().favorite&&!props.chosen&&!hovered()}}><Star c={c()} send={props.send}/></View>
      <If when={!props.chosen}><View class="absolute bottom-0 left-[58px] right-3 h-px bg-line pointer-events-none"/></If>
    </View>
  </View>;
}

type Props={lib:Library;model:ConnectionsView;send:SendConnections;open:()=>void;manage:()=>void;back?:()=>void;covered:boolean};
export function ClusterLibrary(props:Props){
  const l=props.lib;
  const width=signal(1024),hover=signal(false);
  const narrow=()=>width()<745;
  const small=()=>width()<590;
  const current=()=>l.selected()??noContext;
  const total=()=>l.rows().length;
  const detailOnly=()=>narrow()&&l.detail()&&!!total();
  const needsSetup=()=>!l.all().length&&!props.model.files.some(f=>f.reading);
  const message=()=>props.model.message||props.model.files.find(f=>f.error)?.error||"";
  const heading=(i:number)=>{
    if(l.grouped()&&l.rows()[i]?.favorite)return i===0?"Favorites":"";
    if(i&&l.grouped()&&l.rows()[i-1]?.favorite)return "Other clusters";
    return i?"":l.query().trim()?"Search results":l.sort()==="Recent"?"Last used":l.sort()==="Name"?"Cluster name":"Provider";
  };
  let list:ListRef|undefined;
  const connect=()=>{
    if(!l.selected()||props.covered||l.editing())return;
    if(current().state)props.back?.();
    else props.send("connect",{id:current().id});
  };
  function onKey(key:string){
    if(props.covered||l.editing()||!total())return;
    if(key==="enter"){connect();return;}
    const i=l.rows().findIndex(v=>v.id===current().id);
    const next=Math.max(0,Math.min(total()-1,i+(key==="up"?-1:1)));
    l.requested.set(l.rows()[next].id);
    list?.scrollToIndex({index:next,viewPosition:.5});
  }
  const inspector=()=> <Inspector c={current()} model={props.model} send={props.send} edit={()=>l.edit.set(current().id)} connect={connect} switching={!!l.current()}/>;
  return <KubeconfigDrop covered={props.covered} class="flex-1 min-h-0 min-w-0" onHover={({value})=>hover.set(value)}>
    <View class="flex-1 min-w-0 min-h-0 pt-[22px] pb-3" classList={{"px-4":small(),"px-6":!small()&&width()<1000,"px-8":width()>=1000}}
      onLayout={({bounds})=>{if(bounds.size.width>0&&width()!==bounds.size.width)width.set(bounds.size.width);}}>
      <View class="flex-row items-center gap-3 pb-5 shrink-0" desktop={{windowDrag:true}}>
        <If when={detailOnly()}><IconButton icon="arrow-left" label="Back to clusters" regular onPress={()=>l.detail.set(false)}/></If>
        <Text role="header" class="text-[24px] leading-[32px] font-semibold text-foreground truncate flex-1 min-w-0">{l.title()}</Text>
        <If when={!needsSetup()}><ConnectActions send={props.send} open={props.open} small={small()}/></If>
      </View>
      <If when={message()}><View class="bg-warning-surface flex-row items-center gap-2 rounded-[9px] px-3 py-1 mb-3">
        <WorkspaceIcon name="triangle-alert" tone="warning" class="size-[15px] shrink-0"/>
        <Text class={`${font.caption} text-foreground flex-1 min-w-0 truncate select-text`} tooltip={message()}>{message()}</Text>
        <Control compact label="Connections" onPress={props.manage}/>
        <If when={props.model.message}><IconButton label="Dismiss connection message" icon="x" onPress={()=>props.send("dismissMessage")}/></If>
      </View></If>
      <If when={needsSetup()} else={
        <View class="flex-row flex-1 min-w-0 min-h-0" classList={{"gap-[30px]":width()>=980,"gap-4":width()<980&&!narrow()}}>
          <If when={!detailOnly()}>
            <View class="flex-1 min-h-0 min-w-0">
              <View class="flex-row items-center gap-[10px] pb-[10px] shrink-0">
                <View class="flex-1 min-w-0">
                  <WorkspaceSearch clusterSearch findShortcut label="Search clusters" placeholder={small()?"Search clusters":"Search clusters, accounts, or regions       ⌘K"} value={l.query()} disabled={props.covered||!!l.editing()}
                    onKey={({value})=>onKey(value)} onChange={({value})=>{l.query.set(value);l.requested.set(null);}}/>
                </View>
                <View class="w-[108px]"><Choice outlined label={l.sort()} accessibilityLabel="Sort clusters" value={l.sort()} items={order.map(t=>({value:t,title:t}))} onChoose={v=>l.sort.set(v)}/></View>
              </View>
              <If when={total()} else={<View class="flex-1 items-center justify-center gap-3">
                <WorkspaceIcon name="search" tone="muted" class="size-5"/>
                <Text class={`${font.section} text-foreground`}>{l.query()?"No matching clusters":l.filter()==="fav"?"No favorites yet":l.filter()==="recent"?"No recent clusters":"Reading kubeconfigs…"}</Text>
                <If when={l.query()||l.all().length}><Control outlined label={l.query()?"Clear search":"View all clusters"} onPress={()=>l.selectFilter(l.query()?l.filter():"all")}/></If>
              </View>}>
                <List ref={node=>{list=node;}} each={l.rows()} class="flex-1 min-h-0" keyExtractor={item=>String(item.id)} estimatedItemSize={60}>
                  {(item,index)=><ClusterRow c={item()} send={props.send} compact={width()<960} chosen={current().id===item().id} heading={heading(index())}
                    select={()=>{l.requested.set(item().id);l.detail.set(true);}}/>}
                </List>
              </If>
              <View class="flex-row h-[34px] pt-[6px] border-t border-line items-center gap-4">
                <Text class={`${font.meta} text-muted-foreground flex-1`}>{total()} {total()===1?"cluster":"clusters"}</Text>
                <If when={total()}><Text class={`${font.meta} text-muted-foreground`}>↑ ↓  Select</Text><Text class={`${font.meta} text-muted-foreground`}>↵  {current().state?"Return":"Connect"}</Text></If>
              </View>
            </View>
          </If>
          <If when={total()&&(!narrow()||detailOnly())}><View class="min-h-0" classList={{"flex-1 min-w-0":narrow(),"w-[330px]":!narrow()&&width()<980,"w-[370px]":width()>=980}}>
            {inspector()}
          </View></If>
        </View>}>
        <View class="flex-1 min-h-0 items-center justify-center gap-5 pb-[60px]">
          <WorkspaceIcon name="cluster-art" accent class="w-[324px] h-[135px]"/>
          <Text role="header" class="text-[22px] leading-[29px] font-semibold text-foreground">Add your first cluster</Text>
          <ConnectActions send={props.send} open={props.open} small={width()<438}/>
          <Text class={`${font.body} text-muted-foreground`}>Or drop a kubeconfig here</Text>
          <If when={props.model.files.length}><Control compact label="Manage connections" onPress={props.manage}/></If>
        </View>
      </If>
      <If when={hover()}><View class="absolute inset-3 rounded-[14px] items-center justify-center pointer-events-none bg-background/95 border-2 border-primary gap-3">
        <WorkspaceIcon name="folder" accent class="size-8"/><Text class={`${font.title} text-foreground`}>Drop kubeconfig to preview</Text>
      </View></If>
    </View>
    <If when={l.editing()}>{item=><ConnectionEditor c={item()} send={props.send} close={()=>l.edit.set(null)}/>}</If>
  </KubeconfigDrop>;
}
