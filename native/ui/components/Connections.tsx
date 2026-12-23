import { computed, signal, List, Scroll, Text, View } from "nsh";
import { ConnectionsHost, WorkspaceIcon, WorkspaceSearch, type ConnectionsCommand, type ConnectionsView, type ContextView, type KubeFileView } from "kithscope/workspace";
import { Button } from "nsh/base";
import { profileLabel, providerFor } from "./CloudConnect";
import { CheckOption, Control, FlavourTile, Inert, Sheet, font } from "./Controls";

const emptyConnections:ConnectionsView={identity:{user:"",version:""},clouds:[],approvals:[],hasApprovals:false,files:[],defaultAdded:false,message:"",review:null,developer:false};
export type SendConnections=(action:string,fields?:Partial<Omit<ConnectionsCommand,"sequence"|"action">>)=>void;

/** The Connections page's state, mounted once in the workspace. */
export function useConnections() {
  const model=signal<ConnectionsView>(emptyConnections);
  const command=signal<ConnectionsCommand|null>(null);
  let sequence=0;
  const send:SendConnections=(action,fields={})=>command.set({sequence:++sequence,action,id:0,path:"",name:"",namespace:"",flag:false,...fields});
  const host=()=> <ConnectionsHost command={command()} onChange={({value})=>model.set(value)}/>;
  return {model,send,host};
}

export const noContext:ContextView={favorite:false,source:"",server:"",user:"",credential:"",certificateName:"",expires:"",plugin:"",method:"file",account:"",region:"",cloudScope:"",clusterId:"",private:false,id:0,name:"",context:"",meta:"",badge:"",tint:"",namespace:"",historyOff:false,history:"",state:"",warning:""};

export function ConnectionEditor(props:{c:ContextView;send:SendConnections;close:()=>void}) {
  // A dialog is tied to the selected entry. Later refreshes cannot retarget it.
  const c=props.c;
  const name=signal(c.name),namespace=signal(c.namespace),off=signal(c.historyOff),remove=signal(false);
  const file=c.method==="file";
  const valid=()=>!namespace().trim()||/^[a-z0-9]([-a-z0-9]{0,61}[a-z0-9])?$/.test(namespace().trim());
  const save=()=>{if(valid()){props.send("save",{id:c.id,name:name(),namespace:namespace(),flag:off()});props.close();}};
  return <Sheet label="Edit connection" width="w-[472px]" onClose={props.close}>
    <View class="flex-row items-center gap-3">
      <FlavourTile name={c.name} badge={c.badge} tint={c.tint} size="lg"/>
      <View class="flex-1 min-w-0">
        <Text role="header" class={`${font.title} text-foreground truncate`}>{remove()?`Remove ${c.name}?`:"Edit connection"}</Text>
        <Text class={`${font.caption} text-muted-foreground truncate`}>{c.context}</Text>
      </View>
    </View>
    <If when={remove()} else={<View class="gap-3">
      <View class="gap-1"><Text class={`${font.label} text-muted-foreground`}>Name</Text>
        <WorkspaceSearch disabled={false} label="Connection name" placeholder={c.context} value={name()} onChange={({value})=>name.set(value.slice(0,120))}/></View>
      <View class="gap-1"><Text class={`${font.label} text-muted-foreground`}>Initial namespace</Text>
        <WorkspaceSearch disabled={false} label="Initial namespace" placeholder="All namespaces" value={namespace()} onChange={({value})=>namespace.set(value)}/>
        <If when={!valid()}><Text class={`${font.caption} text-warning`}>Use a valid Kubernetes namespace.</Text></If>
      </View>
      <View class="flex-row items-center gap-1">
        <Text class={`${font.body} text-foreground flex-1`}>Usage history</Text>
        <Control compact selected={!off()} label="Auto" accessibilityLabel="Usage history Auto" onPress={()=>off.set(false)}/>
        <Control compact selected={off()} label="Off" accessibilityLabel="Usage history Off" onPress={()=>off.set(true)}/>
      </View>
      <If when={c.history&&!off()}><Text class={`${font.caption} text-muted-foreground truncate`}>{c.history}</Text></If>
    </View>}>
      <If when={c.state}><Text class={`${font.body} text-warning`}>This will disconnect the current cluster.</Text></If>
    </If>
    <View class="flex-row items-center gap-2">
      <If when={!remove()}><Control compact label={file?"Hide":"Remove…"} accessibilityLabel={`${file?"Hide":"Remove"} ${c.name}`}
        onPress={()=>{if(file){props.send("hide",{id:c.id});props.close();}else remove.set(true);}}/></If>
      <View class="flex-1"/>
      <Control outlined label="Cancel" onPress={props.close}/>
      <If when={remove()} else={<Control variant="primary" disabled={!valid()} label="Save" accessibilityLabel="Save connection" onPress={save}/>}>
        <Control variant="destructive" label="Remove connection" onPress={()=>{props.send("removeCloud",{id:c.id});props.close();}}/>
      </If>
    </View>
  </Sheet>;
}


type Edit=(id:number)=>void;
const card="bg-raised border border-line rounded-[12px] overflow-hidden shrink-0";
const heading=`${font.section} text-foreground px-[2px]`;
function ContextRow(props:{c:ContextView;send:SendConnections;edit:Edit;hidden?:boolean}){
  const c=()=>props.c;
  return <View class="border-t border-line flex-row items-center px-3 gap-3 h-[62px]">
    <FlavourTile name={c().name} badge={c().badge} tint={c().tint}/>
    <View class="flex-1 min-w-0 gap-[2px]">
      <Text class={`${font.section} text-foreground truncate`} tooltip={c().context}>{c().name}</Text>
      <Text class={`${font.caption} truncate`} classList={{"text-warning":!!c().warning,"text-muted-foreground":!c().warning}} tooltip={c().meta}>{c().warning||c().meta||c().server}</Text>
    </View>
    <If when={props.hidden} else={
      <If when={c().state} else={<Control outlined compact label="Connect" accessibilityLabel={`Connect ${c().name}`} onPress={()=>props.send("connect",{id:c().id})}/>}>
        <Control outlined compact label="Disconnect" onPress={()=>props.send("disconnect")}/>
      </If>}>
      <Control outlined compact label="Show" accessibilityLabel={`Show ${c().name}`} onPress={()=>props.send("show",{id:c().id})}/>
    </If>
    <Control compact label="Edit" accessibilityLabel={`Edit ${c().name}`} onPress={()=>props.edit(c().id)}/>
  </View>;
}

function Contexts(props:{rows:ContextView[];hidden?:boolean;send:SendConnections;edit:Edit}){
  // Only the viewport of a large, expanded file mounts context controls.
  return <If when={props.rows.length>7} else={
    <Each of={props.rows} key={c=>String(c.id)}>{c=><ContextRow c={c()} hidden={props.hidden} send={props.send} edit={props.edit}/>}</Each>}>
    <List each={props.rows} estimatedItemSize={62} keyExtractor={c=>String(c.id)} class="h-[372px] shrink-0">
      {c=><ContextRow c={c()} hidden={props.hidden} send={props.send} edit={props.edit}/>}
    </List>
  </If>;
}

function GroupHeader(props:{title:string;subtitle?:string;count:number;icon?:string;c?:ContextView;label:string;expanded:boolean;toggle:()=>void;reading?:boolean}){
  const inert=Inert();
  return <Button accessibilityLabel={props.label} disabled={inert()} selected={props.expanded} onPress={props.toggle}
    class="h-[58px] justify-center px-[14px] hover:bg-hover focus:bg-hover focus:outline-2 focus:outline-ring">
    <View class="flex-row items-center w-full gap-3">
      <If when={props.c} else={
        <View class="size-7 justify-center items-center rounded-[7px] bg-neutral-surface"><WorkspaceIcon name={props.icon??"file-text"} tone="muted" class="size-[15px]"/></View>
      }>{c=><FlavourTile name={props.title} badge={c().badge} tint={c().tint} size="lg"/>}</If>
      <View class="flex-1 min-w-0 gap-[2px]">
        <Text class={`${font.bodyStrong} text-foreground truncate`} tooltip={props.title}>{props.title}</Text>
        <If when={props.subtitle}><Text tooltip={props.subtitle} class={`${font.caption} text-muted-foreground truncate`}>{props.subtitle}</Text></If>
      </View>
      <Text class={`${font.caption} text-muted-foreground tabular-nums`}>{props.reading?"Reading…":`${props.count} ${props.count===1?"cluster":"clusters"}`}</Text>
      <WorkspaceIcon tone="muted" name={props.expanded?"chevron-down":"chevron-right"} class="size-3"/>
    </View>
  </Button>;
}

const noFile:KubeFileView={path:"",label:"",error:"",reading:false,contexts:[],hidden:[]};
function FileGroup(props:{file:KubeFileView;query:string;send:SendConnections;edit:Edit;reveal:boolean}){
  const f=()=>props.file??noFile;
  const selected=signal<boolean|null>(null),hidden=signal(false);
  const open=()=>!!props.query||(selected()??props.reveal);
  const match=(c:ContextView)=>!props.query||[c.name,c.context,c.meta,c.badge,c.source,c.user].some(v=>v.toLowerCase().includes(props.query));
  const visible=computed(()=>f().contexts.filter(match));
  const others=computed(()=>f().hidden.filter(match));
  return <If when={!props.query||visible().length||others().length}>
    <View class="border-t border-line first:border-t-0">
      <GroupHeader title={f().label} label={`Kubeconfig ${f().label}`} expanded={open()} toggle={()=>selected.set(!open())} reading={f().reading} count={visible().length+others().length}/>
      <If when={f().error}><Text class={`${font.caption} text-warning px-4 pb-2 select-text`}>{f().error}</Text></If>
      <If when={open()}>
        <Contexts rows={visible()} send={props.send} edit={props.edit}/>
        <If when={others().length}>
          <Control align="start" compact label={hidden()?`Hide ${others().length} hidden`:`${others().length} hidden`} accessibilityLabel={`${others().length} hidden in ${f().label}`} onPress={()=>hidden.set(!hidden())}/>
          <If when={hidden()}><Contexts hidden rows={others()} send={props.send} edit={props.edit}/></If>
        </If>
        <View class="flex-row px-2 py-[5px] items-center border-t border-line">
          <Control compact icon="refresh-cw" label="Reload" accessibilityLabel={`Reload ${f().label}`} onPress={()=>props.send("reload",{path:f().path})}/>
          <View class="flex-1"/>
          <Control compact variant="destructive" label="Remove" accessibilityLabel={`Remove ${f().label}`} onPress={()=>props.send("removeFile",{path:f().path})}/>
        </View>
      </If>
    </View>
  </If>;
}

function AccountGroup(props:{rows:ContextView[];send:SendConnections;edit:Edit}){
  const expanded=signal(false);
  const c=()=>props.rows[0]??noContext;
  const title=()=>providerFor(c().tint)?.title??c().source;
  const detail=()=>c().method==="browser"?c().account:c().account?`${profileLabel(c().badge)} · ${c().account}`:c().cloudScope;
  return <View class="border-t border-line first:border-t-0">
    <GroupHeader title={title()} subtitle={detail()} count={props.rows.length} label={`${title()} · ${detail()}`} c={c()} expanded={expanded()} toggle={()=>expanded.set(!expanded())}/>
    <If when={expanded()}><Contexts rows={props.rows} send={props.send} edit={props.edit}/></If>
  </View>;
}

export function ConnectionsPage(props:{model:ConnectionsView;send:SendConnections}){
  const m=()=>props.model;
  const inert=Inert();
  const path=signal(""),query=signal(""),reveal=signal(""),editing=signal<number|null>(null);
  const edit=(id:number)=>editing.set(id);
  const focused=computed(()=>editing()==null?null:[...m().clouds,...m().files.flatMap(f=>[...f.contexts,...f.hidden])].find(c=>c.id===editing()));
  const addPath=()=>{const text=path().trim();if(text){reveal.set(text);props.send("addPath",{path:text});path.set("");}};
  const accounts=computed(()=>{
    const groups=new Map<string,ContextView[]>();
    for(const c of m().clouds){
      const id=JSON.stringify([c.tint,c.method,c.account||c.cloudScope]);
      const group=groups.get(id);
      if(group)group.push(c);
      else groups.set(id,[c]);
    }
    return [...groups].map(([id,rows])=>({id,rows}));
  });
  const approvals=signal(false);
  const searchable=()=>m().files.reduce((n,f)=>n+f.contexts.length+f.hidden.length,0)>6;
  return <View class="flex-1 min-h-0">
    <Scroll class="flex-1 min-h-0" contentClass="px-7 pb-8 gap-6">
      <If when={m().message}><Text class={`${font.caption} text-muted-foreground select-text`}>{m().message}</Text></If>
      <If when={accounts().length}>
        <View class="gap-[10px]">
          <Text role="header" class={heading}>Cloud accounts</Text>
          <View class={card}><Each of={accounts()} key={a=>a.id}>{a=><AccountGroup rows={a().rows} send={props.send} edit={edit}/>}</Each></View>
        </View>
      </If>
      <View class="gap-[10px]">
        <View class="flex-row items-center gap-2">
          <Text role="header" class={heading}>Kubeconfig files</Text>
          <View class="flex-1"/>
          <If when={!m().defaultAdded}><Control compact label="Use ~/.kube/config" onPress={()=>props.send("useDefault")}/></If>
        </View>
        <If when={searchable()||query()}><WorkspaceSearch disabled={inert()} label="Find a context" placeholder="Find a context" value={query()} onChange={({value})=>query.set(value)}/></If>
        <If when={m().files.length}><View class={card}>
          <Each of={m().files} key={f=>f.path}>{f=><FileGroup file={f()} reveal={m().files.length===1||f().path===reveal()} query={query().trim().toLowerCase()} send={props.send} edit={edit}/>}</Each>
        </View></If>
        <View class="flex-row items-center gap-2">
          <View class="flex-1 min-w-0"><WorkspaceSearch disabled={inert()} label="Kubeconfig path" placeholder="Paste a kubeconfig path" value={path()} onChange={({value})=>path.set(value)}/></View>
          <Control outlined compact label="Add" accessibilityLabel="Add kubeconfig path" disabled={!path().trim()} onPress={addPath}/>
        </View>
      </View>
      <View class="gap-[10px]">
        <Text role="header" class={heading}>Credential approvals</Text>
        <View class={card}>
          <View class="flex-row items-center px-4 gap-3 h-[58px]">
            <WorkspaceIcon tone="muted" name="shield" class="size-[17px] shrink-0"/>
            <View class="flex-1 min-w-0 gap-[2px]">
              <Text class={`${font.bodyStrong} text-foreground`}>Trusted commands</Text>
              <Text class={`${font.caption} text-muted-foreground`}>{m().hasApprovals?`${m().approvals.length} remembered`:"Ask before running a command"}</Text>
            </View>
            <If when={m().hasApprovals}><Control outlined compact label={approvals()?"Done":"Review"} accessibilityLabel="Review trusted commands" onPress={()=>approvals.set(!approvals())}/></If>
          </View>
          <If when={approvals()&&m().hasApprovals}>
            <Each of={m().approvals} key={a=>a.fingerprint}>{a=>
              <View class="border-t border-line min-h-[54px] flex-row items-center gap-3 px-4">
                <View class="flex-1 min-w-0">
                  <Text tooltip={a().executable} class={`${font.body} text-foreground truncate`}>{a().executable}</Text>
                  <Text tooltip={a().fingerprint} class={`${font.caption} text-muted-foreground truncate`}>{a().kind} · {a().fingerprint.slice(0,12)}</Text>
                </View>
                <Control compact label="Forget" accessibilityLabel={`Forget ${a().executable} ${a().fingerprint.slice(0,12)}`} onPress={()=>props.send("forgetOne",{name:a().fingerprint})}/>
              </View>
            }</Each>
            <View class="items-end border-t border-line p-2"><Control compact variant="destructive" label="Forget all" accessibilityLabel="Forget remembered plugin approvals" onPress={()=>props.send("forgetApprovals")}/></View>
          </If>
        </View>
      </View>
      <If when={m().developer}><View class="flex-row gap-2">
        <Control outlined compact label="Use fixtures" onPress={()=>props.send("useFixtures")}/>
        <Control outlined compact label="Live updates" onPress={()=>props.send("liveUpdates")}/>
      </View></If>
    </Scroll>
    <If when={focused()}>{c=><ConnectionEditor c={c()} send={props.send} close={()=>editing.set(null)}/>}</If>
  </View>;
}
/** The credential plugin a context runs, for an explicit decision, over any page. */
export function PluginReview(props:{model:ConnectionsView;send:SendConnections}) {
  const r=()=>props.model.review;

  return <If when={r()}>{review=>{const remember=signal(false); return <Sheet label="Credential plugin review" width="w-[520px]" onClose={()=>props.send("cancelReview")}>
    <View class="flex-row items-center gap-3">
      <FlavourTile badge={review().badge} tint={review().tint} name={review().name} size="lg"/>
      <View class="flex-1 min-w-0 gap-[2px]">
        <Text role="header" class={`${font.title} text-foreground`}>Allow credential plugin?</Text>
        <Text class={`${font.caption} text-muted-foreground truncate`}>{review().name===review().context?review().name:`${review().name} · ${review().context}`}</Text>
      </View>
    </View>
    <View class="gap-[6px]">
      <Each of={[["API server",review().server,true],["Command",review().executable,true],["Arguments",review().arguments,true],["Environment",review().environment,false]] as [string,string,boolean][]} key={row=>row[0]}>{row=>
        <View class="flex-row gap-3"><Text class={`${font.caption} text-muted-foreground w-[92px] shrink-0`}>{row()[0]}</Text><Text class={`${row()[2]?"font-mono text-[11.5px] leading-4":font.caption} text-foreground flex-1 min-w-0 select-text`}>{row()[1]}</Text></View>}</Each>
    </View>
    <View class="flex-row items-center gap-2">
      <CheckOption label="Remember for this command" accessibilityLabel="Remember this credential plugin" checked={remember()} onChange={checked=>remember.set(checked)}/>
      <View class="flex-1"/>
      <Control compact outlined label="Cancel" accessibilityLabel="Cancel credential plugin" onPress={()=>props.send("cancelReview")}/>
      <Control compact variant="primary" label={review().interactive?"Allow and sign in":"Allow and connect"} accessibilityLabel={review().interactive?"Allow credential plugin and sign in":"Allow credential plugin and connect"} onPress={()=>props.send("approve",{flag:remember()})}/>
    </View>
  </Sheet>;}}</If>;
}
