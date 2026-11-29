import { computed, signal, Scroll, Text, View } from "nsh";
import { ConnectionsHost, WorkspaceIcon, WorkspaceSearch, type ConnectionsCommand, type ConnectionsView, type ContextView, type KubeFileView } from "kithscope/workspace";
import { CheckOption, Control, FlavourTile, Inert, Sheet, TONE_DOT, connectionTone, font } from "./Controls";

const emptyConnections:ConnectionsView={hasApprovals:false,files:[],defaultAdded:false,message:"",review:null,developer:false};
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

const noContext:ContextView={id:0,name:"",context:"",meta:"",badge:"",tint:"",namespace:"",historyOff:false,history:"",state:"",warning:""};
/** Rows read their context from the page model by id (not from the list's
 *  item), so a connection's state reaches its row however the list is keyed. */
function ContextRow(props:{get:()=>ContextView|undefined;send:SendConnections;editing:boolean;edit:(id:number|null)=>void;hidden?:boolean}) {
  const c=()=>props.get()??noContext;
  const inert=Inert();
  const name=signal(""), namespace=signal(""), off=signal(false);
  const open=()=>{name.set(c().name);namespace.set(c().namespace);off.set(c().historyOff);props.edit(c().id);};
  const live=()=>!!c().state;
  return <View class="border-t border-line first:border-t-0">
    <View class="flex-row items-center gap-3 px-3 py-[9px] min-h-14" classList={{"bg-hover":props.editing}}>
      <If when={live()}><View accessibilityElementsHidden class="absolute left-0 top-[10px] bottom-[10px] w-[3px] rounded-r-[3px] bg-success"/></If>
      <FlavourTile badge={c().badge} tint={c().tint} name={c().name} size="lg"/>
      <View class="flex-1 min-w-0 gap-[2px]">
        <Text class={`${font.bodyStrong} font-semibold text-foreground truncate`} tooltip={c().context}>{c().name}</Text>
        <If when={c().meta}><Text class={`${font.caption} text-muted-foreground truncate`} tooltip={c().meta}>{c().meta}</Text></If>
        <If when={c().warning}><Text class={`${font.caption} text-warning truncate`}>{c().warning}</Text></If>
      </View>
      <If when={live()}><View class="flex-row items-center gap-[6px] h-[22px] px-[9px] rounded-full shrink-0" classList={{"bg-success-surface":c().state==="Live","bg-neutral-surface":c().state!=="Live"}}>
        <View class={`size-[6px] rounded-full ${TONE_DOT[connectionTone(c().state)]}`}/><Text class={`${font.label}`} classList={{"text-success":c().state==="Live","text-foreground":c().state!=="Live"}}>{c().state}</Text></View></If>
      <If when={props.hidden} else={<If when={live()} else={<Control compact outlined label="Connect" accessibilityLabel={`Connect ${c().name}`} onPress={()=>props.send("connect",{id:c().id})}/>}>
        <Control compact outlined label="Disconnect" onPress={()=>props.send("disconnect")}/></If>}>
        <Control compact outlined label="Show" accessibilityLabel={`Show ${c().name}`} onPress={()=>props.send("show",{id:c().id})}/></If>
      <Control compact label="Edit" accessibilityLabel={`Edit ${c().name}`} selected={props.editing} onPress={()=>props.editing?props.edit(null):open()}/>
    </View>
    <If when={props.editing}><View class="pl-[58px] pr-3 pb-[14px] pt-1 gap-3 bg-hover">
      <View class="flex-row gap-3">
        <View class="flex-1 min-w-0 gap-1"><Text class={`${font.caption} text-muted-foreground`}>Name</Text><WorkspaceSearch disabled={inert()} label="Connection name" placeholder={c().context} value={name()} onChange={({value})=>name.set(value)}/></View>
        <View class="flex-1 min-w-0 gap-1"><Text class={`${font.caption} text-muted-foreground`}>Namespace</Text><WorkspaceSearch disabled={inert()} label="Initial namespace" placeholder="All permitted namespaces" value={namespace()} onChange={({value})=>namespace.set(value)}/></View>
      </View>
      <View class="flex-row items-center gap-3">
        <Text class={`${font.caption} text-muted-foreground`}>Usage history</Text>
        <View accessibilityLabel="Usage history mode" class="flex-row p-[2px] gap-[2px] rounded-[7px] bg-neutral-surface">
          <Control compact label="Auto" accessibilityLabel="Usage history Auto" selected={!off()} onPress={()=>off.set(false)}/>
          <Control compact label="Off" accessibilityLabel="Usage history Off" selected={off()} onPress={()=>off.set(true)}/>
        </View>
        <If when={!off()&&c().history}><Text class={`${font.caption} text-muted-foreground truncate flex-1 min-w-0 select-text`}>{c().history}</Text></If>
        <View class="flex-1"/>
        <Control compact label="Hide" accessibilityLabel={`Hide ${c().name}`} onPress={()=>{props.send("hide",{id:c().id});props.edit(null);}}/>
        <Control compact label="Cancel" onPress={()=>props.edit(null)}/>
        <Control compact variant="primary" label="Save" accessibilityLabel="Save connection" onPress={()=>{props.send("save",{id:c().id,name:name(),namespace:namespace(),flag:off()});props.edit(null);}}/>
      </View>
    </View></If>
  </View>;
}

const noFile:KubeFileView={path:"",label:"",error:"",reading:false,contexts:[],hidden:[]};
function FileGroup(props:{get:()=>KubeFileView|undefined;query:string;send:SendConnections;editing:number|null;edit:(id:number|null)=>void}) {
  const f=()=>props.get()??noFile;
  const byId=(id:number)=>f().contexts.find(c=>c.id===id)??f().hidden.find(c=>c.id===id);
  const showHidden=signal(false);
  const match=(c:ContextView)=>{const q=props.query.trim().toLowerCase();return !q||[c.name,c.context,c.meta,c.badge].some(t=>t.toLowerCase().includes(q));};
  const shown=computed(()=>f().contexts.filter(match));
  const hidden=computed(()=>f().hidden.filter(match));
  return <View accessibilityLabel={`Kubeconfig ${f().label}`} class="gap-[6px]">
    <View class="flex-row items-center gap-2 px-1 min-h-7">
      <WorkspaceIcon name="file-text" class="size-3 shrink-0 text-muted-foreground"/>
      <Text class={`${font.caption} font-mono font-semibold text-foreground truncate shrink min-w-0 select-text`} tooltip={f().path}>{f().label}</Text>
      <Text class={`${font.caption} text-muted-foreground shrink-0`}>{f().reading?"Reading…":(n=>`${n} ${n===1?"context":"contexts"}`)(f().contexts.length+f().hidden.length)}</Text>
      <View class="flex-1"/>
      <Control compact label="Reload" accessibilityLabel={`Reload ${f().label}`} onPress={()=>props.send("reload",{path:f().path})}/>
      <Control compact variant="destructive" label="Remove" accessibilityLabel={`Remove ${f().label}`} onPress={()=>props.send("removeFile",{path:f().path})}/>
    </View>
    <If when={f().error}><Text class={`${font.caption} text-destructive px-1 select-text`}>{f().error}</Text></If>
    <If when={shown().length||hidden().length}><View class="rounded-[12px] bg-raised border border-line overflow-hidden">
      <Each of={shown().map(c=>c.id)}>{id=><ContextRow get={()=>byId(id())} send={props.send} editing={props.editing===id()} edit={props.edit}/>}</Each>
      <If when={hidden().length}>
        <Control align="start" compact label={showHidden()?`Hide ${hidden().length} hidden`:`${hidden().length} hidden`} accessibilityLabel={`${hidden().length} hidden in ${f().label}`} onPress={()=>showHidden.set(!showHidden())}/>
        <If when={showHidden()}><Each of={hidden().map(c=>c.id)}>{id=><ContextRow hidden get={()=>byId(id())} send={props.send} editing={props.editing===id()} edit={props.edit}/>}</Each></If>
      </If>
    </View></If>
  </View>;
}

/** Settings › Connections: every context of the remembered kubeconfig files. */
export function ConnectionsPage(props:{model:ConnectionsView;send:SendConnections}) {
  const inert=Inert();
  const query=signal("");
  const path=signal("");
  const editing=signal<number|null>(null);
  const m=()=>props.model;
  const addPath=()=>{if(path().trim()){props.send("addPath",{path:path()});path.set("");}};
  return <Scroll class="flex-1 bg-background" contentClass="px-7 pb-8">
    <View class="max-w-[760px] gap-5">
      <If when={m().files.length} else={<View class="items-start gap-4 p-5 rounded-[12px] bg-raised border border-line">
        <WorkspaceIcon name="server" class="size-5 text-muted-foreground"/>
        <Text role="header" class={`${font.title} text-foreground`}>Add a kubeconfig</Text>
        <View class="flex-row gap-2">
          <Control variant="primary" label="Use ~/.kube/config" onPress={()=>props.send("useDefault")}/>
          <Control outlined label="Choose file" accessibilityLabel="Add kubeconfig" icon="folder" onPress={()=>props.send("addFiles")}/>
        </View>
      </View>}>
        <View class="flex-row items-center gap-2">
          <View class="flex-1 min-w-0"><WorkspaceSearch disabled={inert()} label="Find a context" placeholder="Find a context" value={query()} onChange={({value})=>query.set(value)}/></View>
          <If when={!m().defaultAdded}><Control outlined compact label="Use ~/.kube/config" onPress={()=>props.send("useDefault")}/></If>
          <Control outlined compact icon="plus" label="Add kubeconfig" accessibilityLabel="Add kubeconfig" onPress={()=>props.send("addFiles")}/>
        </View>
        <Each of={m().files.map(f=>f.path)}>{path=><FileGroup get={()=>m().files.find(f=>f.path===path())} query={query()} send={props.send} editing={editing()} edit={id=>editing.set(id)}/>}</Each>
      </If>
      <View class="flex-row items-center gap-2">
        <View class="flex-1 min-w-0"><WorkspaceSearch disabled={inert()} label="Kubeconfig path" placeholder="Or paste a kubeconfig path" value={path()} onChange={({value})=>path.set(value)}/></View>
        <Control outlined compact label="Add" accessibilityLabel="Add kubeconfig path" disabled={!path().trim()} onPress={addPath}/>
      </View>
      <If when={m().message}><Text class={`${font.caption} text-muted-foreground select-text`}>{m().message}</Text></If>
      <If when={m().hasApprovals}><View class="flex-row"><Control compact label="Forget remembered plugin approvals" onPress={()=>props.send("forgetApprovals")}/></View></If>
      <If when={m().developer}><View class="flex-row gap-2">
        <Control outlined compact label="Use fixtures" onPress={()=>props.send("useFixtures")}/>
        <Control outlined compact label="Live updates" onPress={()=>props.send("liveUpdates")}/>
      </View></If>
    </View>
  </Scroll>;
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
