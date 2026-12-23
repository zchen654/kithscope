import { computed, effect, signal, untracked, List, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import { WorkspaceIcon, WorkspaceSearch, type CloudView, type ConnectionsView, type ImportView } from "kithscope/workspace";
import { CheckOption, Control, FlavourTile, IconButton, Inert, Sheet, font } from "./Controls";
import type { SendConnections } from "./Connections";

type Provider = {code:string;label:string;title:string;cli:string;tool:string;scope:string;hint:string;browser?:string;file?:string};
export const providers:Provider[]=[
  {code:"EKS",label:"Amazon EKS",title:"Amazon EKS",cli:"AWS CLI",tool:"aws",scope:"Region",hint:"ap-southeast-1"},
  {code:"AKS",label:"Azure AKS",title:"Azure Kubernetes Service",cli:"Azure CLI",tool:"az",scope:"Subscription ID",hint:"Azure subscription GUID",browser:"Microsoft Entra"},
  {code:"GKE",label:"Google GKE",title:"Google Kubernetes Engine",cli:"Google Cloud CLI",tool:"gcloud",scope:"Project ID",hint:"Google Cloud project ID",browser:"Google"},
  {code:"ACK",label:"Alibaba ACK",title:"Alibaba Cloud ACK",cli:"Alibaba Cloud CLI",tool:"aliyun",scope:"Region",hint:"ap-southeast-1",file:"User certificate from the ACK console"},
  {code:"TKE",label:"Tencent TKE",title:"Tencent Cloud TKE",cli:"Tencent Cloud CLI",tool:"tccli",scope:"Region",hint:"ap-singapore",file:"User certificate from the TKE console"},
  {code:"DOKS",label:"DigitalOcean",title:"DigitalOcean Kubernetes",cli:"doctl",tool:"doctl",scope:"",hint:"",browser:"DigitalOcean"},
  {code:"OKE",label:"Oracle OKE",title:"Oracle OKE",cli:"OCI CLI",tool:"oci",scope:"Region",hint:"ap-singapore-1"},
  {code:"LKE",label:"Akamai LKE",title:"Akamai LKE",cli:"",tool:"",scope:"",hint:"",file:"Download from Cloud Manager"},
];
export const providerFor=(tint:string)=>providers.find(p=>p.code.toLowerCase()===tint);
export const profileLabel=(code:string)=>(code==="DOKS"||code==="DO")?"Context":code==="GKE"?"Configuration":"CLI profile";

export function ConnectActions(props:{send:SendConnections;open:()=>void;small?:boolean}) {
  const inert=Inert();
  return <View class="flex-row items-center gap-[10px] shrink-0">
    <Button disabled={inert()} accessibilityLabel="Import kubeconfig" onPress={()=>props.send("addFiles")} tooltip="Import kubeconfig (⌘O)"
      class="h-10 px-4 rounded-[10px] bg-raised border border-border items-center justify-center hover:bg-hover focus:outline-2 focus:outline-ring active:opacity-80">
      <View class="flex-row items-center gap-[10px]"><WorkspaceIcon name="folder" class="size-[17px]"/><Text class={`${font.bodyStrong} text-foreground`}>{props.small?"Import":"Import kubeconfig"}</Text></View>
    </Button>
    <Button disabled={inert()} accessibilityLabel="Connect to cloud" onPress={props.open} class="h-10 px-4 rounded-[10px] bg-primary justify-center items-center hover:opacity-90 active:opacity-80 focus:outline-2 focus:outline-ring focus:outline-offset-2">
      <View class="flex-row items-center gap-[10px]"><WorkspaceIcon inverse name="cloud" class="size-[18px]"/><Text class={`${font.section} text-primary-foreground`}>{props.small?"Cloud":"Connect to cloud"}</Text></View>
    </Button>
  </View>;
}

function Option(props:{name:string;hint?:string;icon?:string;provider?:Provider;onPress:()=>void;label?:string}) {
  return <Button accessibilityLabel={props.label??props.name} onPress={props.onPress} class="h-[54px] px-3 border-t border-line first:border-t-0 justify-center hover:bg-hover focus:bg-selection focus:outline-2 focus:outline-ring">
    <View class="flex-row items-center gap-3 w-full">
      <If when={props.provider} else={<WorkspaceIcon name={props.icon??"server"} class="size-4 shrink-0"/>}>{p=>
        <FlavourTile name={p().title} badge={p().code} tint={p().code.toLowerCase()} size="lg"/>
      }</If>
      <View class="flex-1 min-w-0 gap-[2px]">
        <Text class={`${font.section} text-foreground truncate`}>{props.name}</Text>
        <If when={!props.provider&&props.hint}><Text class={`${font.caption} text-muted-foreground truncate`}>{props.hint}</Text></If>
      </View>
      <If when={props.provider&&props.hint}><Text class={`${font.caption} text-muted-foreground truncate`}>{props.hint}</Text></If>
      <WorkspaceIcon tone="muted" name="chevron-right" class="size-3 shrink-0"/>
    </View>
  </Button>;
}
function Field(props:{label:string;value:string;hint:string;set:(v:string)=>void}){
  return <View class="gap-1"><Text class={`${font.label} text-muted-foreground`}>{props.label}</Text>
    <WorkspaceSearch label={props.label} placeholder={props.hint} disabled={false} value={props.value} onChange={({value})=>props.set(value)}/></View>;
}
function Pair(props:{label:string;value:string}){
  return <If when={props.value}><View class="flex-row items-center gap-3 min-h-[30px]">
    <Text class={`${font.caption} text-muted-foreground w-[125px]`}>{props.label}</Text>
    <Text tooltip={props.value} class={`${font.body} text-foreground text-right flex-1 min-w-0 truncate select-text`}>{props.value}</Text>
  </View></If>;
}
const group="bg-raised border border-line rounded-[11px] overflow-hidden shrink-0";

type CloudProps={model:ConnectionsView;send:SendConnections;close:()=>void;connected:string};
type Page="providers"|"methods"|"cli"|"browser";
const tabs=["All","No CLI","Existing CLI"];
const blank:CloudView={stage:"",revision:0,provider:"",account:"",scope:"",browser:false,private:false,cluster:"",identifier:"",executable:"",commands:[],targets:[],truncated:false,error:""};
export function CloudConnect(props:CloudProps) {
  const page=signal<Page>("providers"),filter=signal("All"),code=signal("");
  const profile=signal(""),scope=signal(""),extra=signal(""),client=signal(""),exact=signal("");
  const internal=signal(false),remember=signal(false),query=signal("");
  const review=()=>props.model.cloud??blank;
  const stage=()=>review().stage;
  const p=()=>providers.find(v=>v.code===(review().provider||code()))??providers[0];
  const method=()=>page()==="browser"?"browser":"cli";
  const browser=()=>method()==="browser";
  const hasExtra=()=>p().code==="OKE"||browser()&&p().code==="AKS";
  const hasProfile=()=>!browser()&&p().code!=="AKS";
  const hasClient=()=>browser()&&p().code!=="DOKS";
  const hasEndpoint=()=>["TKE","ACK","GKE","OKE"].includes(p().code);
  const direct=()=>!browser()&&["EKS","TKE","ACK","OKE","DOKS"].includes(p().code);
  const setupValid=()=>!(hasProfile()&&!profile().trim()||p().scope&&!scope().trim()||hasExtra()&&!extra().trim()||hasClient()&&!client().trim());
  const chooseFile=()=>{props.close();props.send("addFiles");};
  const visibleProviders=()=>providers.filter(v=>filter()==="All"||(filter()==="No CLI"?v.browser||v.file:v.cli));
  const hint=(v:Provider)=>filter()==="Existing CLI"?v.tool:filter()==="No CLI"?(v.browser?"Browser":"Kubeconfig"):v.browser?"Browser or CLI":v.cli?"CLI or kubeconfig":"Kubeconfig";
  function choose(v:Provider){
    code.set(v.code);scope.set("");profile.set("");extra.set("");client.set("");internal.set(false);exact.set("");query.set("");remember.set(false);
    if(filter()==="Existing CLI")page.set("cli");
    else if(filter()==="No CLI"&&v.browser)page.set("browser");
    else if(!v.cli||filter()==="No CLI")chooseFile();
    else page.set("methods");
  }
  const back=()=>{
    if(stage()){props.send("cloudCancel");remember.set(false);query.set("");return;}
    if(page()==="methods"||filter()!=="All")page.set("providers");
    else page.set("methods");
  };
  function inspect(){
    const request={provider:p().code,method:method(),profile:hasProfile()?profile().trim():"",scope:p().scope?scope().trim():"",extra:hasExtra()?extra().trim():"",clientId:hasClient()?client().trim():"",private:hasEndpoint()&&internal()};
    props.send("cloudReview",{path:JSON.stringify(request),name:direct()?exact().trim():""});
  }
  const run=(action:string,name="")=>props.send(action,{id:review().revision,name,flag:remember()});
  const candidates=computed(()=>review().targets.map((t,i)=>({...t,i})).filter(t=>[t.name,t.identifier,t.group,t.region].join(" ").toLowerCase().includes(query().trim().toLowerCase())));
  const reviewTitle=()=>stage()==="credentials"?(review().browser?"Connect to cluster":"Allow credential access?"):stage()==="review"?(review().browser?"Sign in with "+p().browser:"Find clusters"):stage()==="choose"?"Choose a cluster":stage()==="failed"?"Connection failed":"Connect to cloud";
  const title=()=>stage()?reviewTitle():page()==="providers"?"Connect to cloud":p().title;
  const busy=()=>["checking","connecting","discovering","browser"].includes(stage());
  const canGoBack=()=>!busy()&&!!(stage()?code():page()!=="providers");
  return <Sheet label="Connect to cloud" width="w-[520px]" class="max-h-[94%]" onClose={props.close}>
    <View class="flex-row items-center gap-2 shrink-0">
      <If when={canGoBack()}><IconButton label="Back" icon="arrow-left" onPress={back}/></If>
      <If when={!!stage()&&review().provider||!stage()&&page()!=="providers"}><FlavourTile name={p().title} badge={p().code} tint={p().code.toLowerCase()}/></If>
      <Text role="header" class={`${font.title} text-foreground flex-1 min-w-0 truncate`}>{title()}</Text>
      <IconButton label="Close cloud connection" icon="x" onPress={props.close}/>
    </View>
    <If when={!stage()&&page()==="providers"}>
      <View class="flex-row bg-neutral-surface rounded-[9px] p-[3px] gap-1 shrink-0">
        <Each of={tabs}>{t=><Button accessibilityLabel={t()} selected={filter()===t()} onPress={()=>filter.set(t())} class="flex-1 h-7 rounded-[6px] justify-center items-center hover:bg-hover selected:bg-raised focus:outline-2 focus:outline-ring">
          <Text class={font.caption} classList={{"font-semibold text-foreground":filter()===t(),"text-muted-foreground":filter()!==t()}}>{t()}</Text>
        </Button>}</Each>
      </View>
      <Scroll class="shrink min-h-0" style={{height:visibleProviders().length*54+2}}>
        <View class={group}><Each of={visibleProviders()} key={v=>v.code}>{v=>
          <Option provider={v()} name={v().title} hint={hint(v())} onPress={()=>choose(v())}/>}</Each></View>
      </Scroll>
    </If>
    <If when={!stage()&&page()==="methods"}>
      <View class={group}>
        <If when={p().browser}><Option name={"Sign in with "+p().browser} icon="globe" hint={p().code==="DOKS"?"Browser · Token-based clusters":"Browser · Desktop client ID required"} onPress={()=>page.set("browser")}/></If>
        <Option name={"Use "+p().cli} icon="square-terminal" hint={p().tool+" · "+(p().code==="AKS"?"Signed-in account":"Existing "+profileLabel(p().code).toLowerCase())} onPress={()=>page.set("cli")}/>
        <Option name="Choose kubeconfig…" icon="folder" hint={p().file??"Use an existing file"} onPress={chooseFile}/>
      </View>
    </If>
    <If when={!stage()&&(page()==="cli"||page()==="browser")}>
      <Scroll class="shrink min-h-0" style={{height:48+(Number(hasProfile())+Number(!!p().scope)+Number(hasExtra())+Number(hasClient())+Number(direct()))*68+(hasEndpoint()?34:0)}}>
        <View class="gap-3">
          <Text class={`${font.section} text-foreground`}>{browser()?"Sign in with "+p().browser:p().cli}</Text>
          <If when={hasProfile()}><Field label={profileLabel(p().code)} hint={p().code==="GKE"?"gcloud configuration":"Profile name"} value={profile()} set={profile.set}/></If>
          <If when={hasClient()}><Field label="Desktop client ID" hint={p().code==="GKE"?"…apps.googleusercontent.com":"Application (client) ID"} value={client()} set={client.set}/></If>
          <If when={hasExtra()}><Field label={p().code==="OKE"?"Compartment OCID":"Tenant ID"} hint={p().code==="OKE"?"ocid1.compartment…":"Directory (tenant) ID"} value={extra()} set={extra.set}/></If>
          <If when={p().scope}><Field label={p().scope} hint={p().hint} value={scope()} set={scope.set}/></If>
          <If when={direct()}><Field label={p().code==="EKS"?"Cluster name":"Cluster ID"} hint="Optional · Skip discovery" value={exact()} set={exact.set}/></If>
          <If when={hasEndpoint()}><CheckOption label="Use private endpoint" checked={internal()} onChange={internal.set}/></If>
          <If when={browser()&&p().code==="DOKS"}><Text class={`${font.caption} text-muted-foreground`}>Register a public OAuth client for token-based clusters.</Text></If>
        </View>
      </Scroll>
    </If>
    <If when={busy()}><Text accessibilityLiveRegion="polite" class={`${font.body} text-muted-foreground py-5`}>{stage()==="browser"?"Waiting for the browser…":stage()==="checking"?"Checking configuration…":stage()==="discovering"?"Finding clusters…":"Connecting…"}</Text></If>
    <If when={stage()==="failed"}><Text role="alert" class={`${font.body} text-destructive select-text`}>{review().error}</Text></If>
    <If when={stage()==="choose"}>
      <Text class={`${font.caption} text-muted-foreground truncate`}>{[p().title,review().account,review().scope].filter(Boolean).join(" · ")}</Text>
      <WorkspaceSearch label="Find a cluster" placeholder="Find a cluster" disabled={false} value={query()} onChange={({value})=>query.set(value)}/>
      <If when={candidates().length} else={<Text class={`${font.body} text-muted-foreground py-3`}>No matching clusters</Text>}>
        <List each={candidates()} estimatedItemSize={54} keyExtractor={t=>String(t.i)} class={group+" shrink min-h-0"} style={{height:Math.min(325,candidates().length*54+2)}}>
          {t=><Option name={t().name} hint={[t().region,t().group,t().name!==t().identifier?t().identifier:""].filter(Boolean).join(" · ")} onPress={()=>run("cloudSelect",String(t().i))}/>}
        </List>
      </If>
      <If when={review().truncated}><Text class={`${font.caption} text-warning`}>Some clusters were omitted. Narrow the scope or enter a cluster ID.</Text></If>
    </If>
    <If when={stage()==="review"||stage()==="credentials"}>
      <View class="gap-3 shrink min-h-0">
        <View class={group+" px-3 py-2"}>
          <Pair label="Cluster" value={review().cluster}/>
          <Pair label="Cluster ID" value={review().identifier!==review().cluster?review().identifier:""}/>
          <Pair label={review().browser?"Signed in as":profileLabel(p().code)} value={review().account}/>
          <Pair label={p().scope} value={review().scope}/>
          <If when={review().private}><Pair label="Endpoint" value="Private"/></If>
          <If when={review().browser&&!review().account}><Pair label="Sign in" value={p().browser??""}/></If>
        </View>
        <If when={review().commands.length}>
          <Text class={`${font.caption} text-muted-foreground truncate select-text`} tooltip={review().executable}>{review().executable}</Text>
          <Scroll class="bg-neutral-surface rounded-[8px] shrink min-h-0" style={{height:Math.min(176,32+review().commands.reduce((n,v)=>n+Math.ceil(v.length/58)*18+8,0))}}>
            <View class="p-3 gap-2"><Each of={review().commands}>{cmd=><Text class={`${font.caption} font-mono text-foreground select-text`}>{cmd()}</Text>}</Each></View>
          </Scroll>
        </If>
        <If when={stage()==="credentials"&&!review().browser}>
          <If when={p().code==="TKE"}><Text class={`${font.caption} text-warning`}>Tencent Cloud can issue a 20-year client certificate on first use.</Text></If>
          <CheckOption label="Remember these commands for this cluster" checked={remember()} onChange={remember.set}/>
        </If>
        <If when={stage()==="credentials"&&props.connected}><Text class={`${font.caption} text-muted-foreground truncate`}>Switch from {props.connected} to {review().cluster}</Text></If>
      </View>
    </If>
    <View class="flex-row items-center gap-2 shrink-0">
      <If when={stage()==="failed"||!stage()&&browser()&&hasClient()}><Control compact icon="folder" label="Choose kubeconfig…" onPress={chooseFile}/></If>
      <View class="flex-1"/>
      <Control outlined label="Cancel" onPress={props.close}/>
      <If when={!stage()&&(page()==="cli"||page()==="browser")}><Control variant="primary" disabled={!setupValid()} label={browser()?"Continue":"Review command"} onPress={inspect}/></If>
      <If when={stage()==="review"}><Control variant="primary" label={review().browser?"Open browser":"Run once"} onPress={()=>run("cloudDiscover")}/></If>
      <If when={stage()==="credentials"}><Control variant="primary" label={review().browser?"Connect":"Allow and connect"} onPress={()=>run("cloudConnect")}/></If>
      <If when={stage()==="failed"&&code()}><Control variant="primary" label="Change settings" onPress={back}/></If>
    </View>
  </Sheet>;
}

export function ImportPreview(props:{value:ImportView;send:SendConnections}){
  const chosen=signal<number[]>([]),query=signal("");
  const rows=computed(()=>props.value.rows.filter(r=>[r.context,r.file,r.credential].join(" ").toLowerCase().includes(query().trim().toLowerCase())));
  let current=-1;
  effect(()=>{const value=props.value;if(value.reading||current===value.revision)return;current=value.revision;untracked(()=>chosen.set(value.rows.filter(r=>!r.present&&!r.hidden).map(r=>r.id)));});
  const close=()=>props.send("cancelImport");
  const toggle=(id:number,checked:boolean)=>chosen.set(checked?[...chosen(),id]:chosen().filter(v=>v!==id));
  return <Sheet label="Import kubeconfig" width="w-[544px]" class="max-h-[94%]" onClose={close}>
    <View class="flex-row gap-3 items-center">
      <WorkspaceIcon name="folder" class="size-5"/><Text role="header" class={`${font.title} text-foreground flex-1`}>Import kubeconfig</Text>
      <IconButton label="Close import" icon="x" onPress={close}/>
    </View>
    <If when={props.value.reading}><Text class={`${font.body} text-muted-foreground`}>Reading contexts…</Text></If>
    <If when={props.value.errors.length}><Scroll class="max-h-[96px] shrink"><Each of={props.value.errors}>{error=><Text class={`${font.caption} text-destructive select-text`}>{error()}</Text>}</Each></Scroll></If>
    <If when={props.value.rows.length>6}><WorkspaceSearch disabled={false} label="Find a context" placeholder="Find a context" value={query()} onChange={({value})=>query.set(value)}/></If>
    <If when={rows().length}>
      <List each={rows()} estimatedItemSize={62} keyExtractor={r=>String(r.id)} class={group+" shrink min-h-0"} style={{height:Math.min(350,rows().length*62+2)}}>
        {r=><View class="flex-row gap-3 items-center h-[62px] px-3 border-b border-line">
          <CheckOption label="" accessibilityLabel={"Import "+r().context+" from "+r().file} checked={r().present||chosen().includes(r().id)} disabled={r().present} onChange={v=>toggle(r().id,v)}/>
          <FlavourTile name={r().context} badge={r().badge} tint={r().tint}/>
          <View class="flex-1 min-w-0 gap-[2px]"><Text class={`${font.section} text-foreground truncate`} tooltip={r().context}>{r().context}</Text>
            <Text class={`${font.caption} text-muted-foreground truncate`} tooltip={r().file}>{r().credential} · {r().file}</Text>
          </View>
          <If when={r().present||r().hidden}><Text class={`${font.meta} text-muted-foreground`}>{r().present?"Added":"Hidden"}</Text></If>
        </View>}
      </List>
    </If>
    <View class="flex-row gap-2 items-center shrink-0">
      <If when={props.value.rows.length>1}><Control compact label={chosen().length?"Clear selection":"Select all"} onPress={()=>chosen.set(chosen().length?[]:props.value.rows.filter(r=>!r.present).map(r=>r.id))}/></If>
      <View class="flex-1"/><Control outlined label="Cancel" onPress={close}/>
      <Control variant="primary" label={"Import"+(chosen().length?" "+chosen().length:"")} disabled={!chosen().length} onPress={()=>props.send("import",{id:props.value.revision,name:JSON.stringify(chosen())})}/>
    </View>
  </Sheet>;
}
