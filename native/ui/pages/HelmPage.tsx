import { signal, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import { HelmReviewDiff, HelmDocument, HelmRegistryPassword, HelmValues, WorkspaceIcon, WorkspaceSearch, type HelmAction, type HelmCommand, type HelmInstallView, type HelmView } from "kithscope/workspace";
import { Choice, Control, Empty, Fact, IconButton, Notice, ScopeHeader, Section, Sheet, SectionTabs, StatusText, font, type Tone } from "../components/Controls";

export type SendHelm = (action:HelmAction, fields?:Partial<HelmCommand>)=>void;

export const emptyHelm:HelmView = {state:"inactive",message:"",candidate:"",candidateDigest:"",executable:"",scope:"",releases:[],failed:0,refreshing:false,selected:null,section:"overview",sectionState:"",sectionMessage:"",facts:[],notes:"",notesPage:0,notesPages:0,history:[],allValues:false,valuesRevealed:false,change:null,canInstall:false,connection:"",install:null};

/** Helm's release status in words and tone. */
function helmStatus(status:string):{label:string;tone:Tone} {
  const label = status ? status[0].toUpperCase()+status.slice(1).replace(/-/g," ") : "Unknown";
  const tone:Tone = status==="deployed"?"success":status==="failed"?"danger":status.startsWith("pending")||status==="uninstalling"?"warning":"muted";
  return {label,tone};
}

function Header(props:{model:HelmView;send:SendHelm;connected:boolean}) {
  return <ScopeHeader title="Helm releases" count={props.model.state==="ready"||props.model.releases.length?String(props.model.releases.length):undefined}
    tools={<View class="flex-row items-center gap-2">
      <Text class={`${font.caption} text-muted-foreground`}>{props.model.scope||"All namespaces"}</Text>
      <Control outlined compact label="Install chart" disabled={!props.connected||!props.model.canInstall||!!props.model.install} onPress={()=>props.send("openInstall")}/>
      <Control compact icon="refresh-cw" label="Refresh" accessibilityLabel="Refresh releases" disabled={props.model.refreshing||!["ready","failed"].includes(props.model.state)} onPress={()=>props.send("refresh")}/>
    </View>}/>;
}

/** First use: the exact binary and digest Kithscope will run. */
function Approve(props:{model:HelmView;send:SendHelm}) {
  return <View class="px-5 py-6 items-start">
    <View accessibilityLabel="Helm approval" class="w-[560px] max-w-full rounded-xl bg-card border border-line px-4 py-4 gap-3">
      <Text class={`${font.section} text-foreground`}>Use this Helm?</Text>
      <View><Fact label="Executable" value={props.model.candidate} mono/><Fact label="SHA-256" value={props.model.candidateDigest} mono/></View>
      <View class="flex-row gap-2"><Control variant="primary" label="Use Helm" onPress={()=>props.send("approve")}/></View>
    </View>
  </View>;
}

function Table(props:{model:HelmView;send:SendHelm}) {
  const all = () => !props.model.scope;
  const cell = "px-3 shrink-0";
  return <View class="flex-1 min-h-0">
    <View class="h-8 shrink-0 flex-row items-center pl-2 pr-5 bg-card border-b border-line">
      <Text class={`${cell} w-[220px] ${font.meta} text-muted-foreground`}>Name</Text>
      <If when={all()}><Text class={`${cell} w-[150px] ${font.meta} text-muted-foreground`}>Namespace</Text></If>
      <Text class={`${cell} flex-1 min-w-[120px] ${font.meta} text-muted-foreground`}>Chart</Text>
      <Text class={`${cell} w-[96px] ${font.meta} text-muted-foreground`}>App version</Text>
      <Text class={`${cell} w-[64px] ${font.meta} text-muted-foreground text-right`}>Revision</Text>
      <Text class={`${cell} w-[150px] ${font.meta} text-muted-foreground`}>Status</Text>
      <Text class={`${cell} w-[128px] ${font.meta} text-muted-foreground`}>Updated</Text>
    </View>
    <Scroll class="flex-1 min-h-0"><View class="pb-3">
      <Each of={props.model.releases} key={r=>`${r.namespace}/${r.name}`}>{r=>{
        const selected = () => props.model.selected?.namespace===r().namespace&&props.model.selected?.name===r().name;
        const status = () => helmStatus(r().status);
        return <Button accessibilityLabel={`Release ${r().namespace}/${r().name}`} selected={selected()} onPress={()=>props.send("select",{namespace:r().namespace,name:r().name})}
          class="h-9 flex-row items-center pl-2 pr-5 border-b border-line hover:bg-hover focus:bg-hover selected:bg-selection">
          <Text class={`${cell} w-[220px] ${font.body} font-medium text-foreground truncate`}>{r().name}</Text>
          <If when={all()}><Text class={`${cell} w-[150px] ${font.body} text-muted-foreground truncate`}>{r().namespace}</Text></If>
          <Text class={`${cell} flex-1 min-w-[120px] ${font.body} text-foreground truncate`}>{r().chart}</Text>
          <Text class={`${cell} w-[96px] ${font.body} text-muted-foreground truncate`}>{r().appVersion}</Text>
          <Text class={`${cell} w-[64px] ${font.body} tabular-nums text-foreground text-right`}>{String(r().revision)}</Text>
          <View class={`${cell} w-[150px]`}><StatusText label={status().label} tone={status().tone}/></View>
          <Text class={`${cell} w-[128px] ${font.caption} tabular-nums text-muted-foreground`}>{r().updated}</Text>
        </Button>;
      }}</Each>
      <If when={props.model.state==="ready"&&!props.model.releases.length}><View class="px-5 py-4"><Empty message={props.model.scope?`No releases in ${props.model.scope}`:"No releases"}/></View></If>
    </View></Scroll>
  </View>;
}

/** A reviewed rollback or uninstall: what changes, then one submit. */
function ChangeCard(props:{model:HelmView;send:SendHelm}) {
  const change = () => props.model.change!;
  const name = () => props.model.selected?.name ?? "";
  const rollback = () => change().action==="rollback";
  return <View role="alert" class="mx-4 mt-3 rounded-xl bg-popover border border-line shadow-lg px-4 pt-[14px] pb-3 gap-3">
    <Text class={`${font.section} text-foreground`}>{rollback()?`Roll back ${name()} to revision ${change().revision}`:`Uninstall ${name()}`}</Text>
    <If when={change().state==="preparing"}><Text class={`${font.caption} text-muted-foreground`}>Checking with Helm…</Text></If>
    <If when={change().state==="review"||change().state==="applying"}><Text class={`${font.caption} text-foreground select-text`}>{change().summary}</Text></If>
    <If when={change().state==="review"}><HelmReviewDiff lifecycle={true}/></If>
    <If when={change().message}><Text class={`${font.caption} text-destructive select-text`}>{change().message}</Text></If>
    <If when={!rollback()&&change().state!=="applying"}>
      <Choice outlined label={change().keepHistory?"Keep history":"Delete history"} accessibilityLabel="Release history" value={change().keepHistory?"keep":"delete"}
        items={[{value:"delete",title:"Delete history"},{value:"keep",title:"Keep history"}]}
        onChoose={value=>props.send("prepareUninstall",{enabled:value==="keep"})}/>
    </If>
    <View class="flex-row justify-end gap-2">
      <Control outlined compact label="Cancel" disabled={change().state==="applying"} onPress={()=>props.send("cancelChange")}/>
      <If when={change().state!=="failed"}><Control outlined compact variant={rollback()?"primary":"destructive"} label={rollback()?"Roll back":`Uninstall ${name()}`}
        disabled={change().state!=="review"} onPress={()=>props.send("apply")}/></If>
    </View>
  </View>;
}

function Notes(props:{model:{notes:string;notesPage:number;notesPages:number};send:SendHelm}) {
  return <Section title="Notes"><Text class={`${font.caption} font-mono text-foreground select-text`}>{props.model.notes}</Text>
    <If when={props.model.notesPages>1}><View class="flex-row items-center gap-2"><Control compact label="Previous notes" disabled={props.model.notesPage===0} onPress={()=>props.send("notesPage",{enabled:false})}/><Text class={font.caption}>Page {props.model.notesPage+1} of {props.model.notesPages}</Text><Control compact label="Next notes" disabled={props.model.notesPage+1>=props.model.notesPages} onPress={()=>props.send("notesPage",{enabled:true})}/></View></If>
  </Section>;
}
function Inspector(props:{model:HelmView;send:SendHelm}) {
  const r = () => props.model.selected!;
  const loading = () => props.model.sectionState==="loading";
  return <View accessibilityLabel="Release inspector" class="w-[480px] shrink-0 border-l border-line bg-background flex flex-col min-h-0">
    <View class="h-12 shrink-0 px-4 flex-row items-center gap-2 border-b border-line">
      <View class="flex-1 min-w-0"><Text role="header" class={`${font.title} text-foreground truncate`}>{r().name}</Text>
        <Text class={`${font.meta} text-muted-foreground truncate`}>{r().namespace} · {r().chart}</Text></View>
      <IconButton label="Close release" icon="x" onPress={()=>props.send("closeRelease")}/>
    </View>
    <SectionTabs prefix="Release section " inset="inspector" value={props.model.section} onSelect={id=>props.send("section",{value:id})}
      items={[{id:"overview",title:"Overview"},{id:"values",title:"Values"},{id:"history",title:"History"},{id:"manifest",title:"Manifest"}]}/>
    <If when={props.model.change}><ChangeCard model={props.model} send={props.send}/></If>
    <If when={props.model.sectionState==="failed"}><Notice danger message={props.model.sectionMessage}/></If>
    <If when={props.model.section==="overview"}><Scroll class="flex-1 min-h-0"><View class="px-4 py-4">
      <Section title="Release"><View>
        <Each of={props.model.facts} key={f=>f.name}>{f=><Fact label={f().name} value={f().value} tone={f().name==="Status"&&f().value==="failed"?"danger":undefined}/>}</Each>
        <If when={loading()&&!props.model.facts.length}><Text class={`${font.caption} text-muted-foreground`}>Loading…</Text></If>
      </View></Section>
      <If when={props.model.notes}><Notes model={props.model} send={props.send}/></If>
      <View class="flex-row gap-2">
        <Control outlined compact label="Upgrade" disabled={!!props.model.change||!!props.model.install} onPress={()=>props.send("openUpgrade")}/>
        <Control outlined compact label="Roll back" disabled={props.model.history.length<2||!!props.model.change} onPress={()=>props.send("section",{value:"history"})}/>
        <Control outlined compact variant="destructive" label="Uninstall" disabled={!!props.model.change} onPress={()=>props.send("prepareUninstall",{enabled:false})}/>
      </View>
    </View></Scroll></If>
    <If when={props.model.section==="history"}><Scroll class="flex-1 min-h-0"><View class="px-4 py-3">
      <Each of={props.model.history} key={h=>h.revision}>{h=>{
        const status = () => helmStatus(h().status);
        return <View accessibilityLabel={`Revision ${h().revision}`} class="py-[10px] border-b border-line gap-1">
          <View class="flex-row items-center gap-2">
            <Text class={`${font.bodyStrong} tabular-nums text-foreground w-10`}>{String(h().revision)}</Text>
            <StatusText label={status().label} tone={status().tone}/>
            <Text class={`${font.caption} tabular-nums text-muted-foreground flex-1`}>{h().updated}</Text>
            <If when={h().revision!==r().revision}><Control outlined compact label="Roll back" accessibilityLabel={`Roll back to revision ${h().revision}`} disabled={!!props.model.change}
              onPress={()=>props.send("prepareRollback",{revision:h().revision})}/></If>
          </View>
          <Text class={`${font.caption} text-foreground pl-12`}>{h().chart} · app {h().appVersion}</Text>
          <If when={h().description}><Text class={`${font.caption} text-muted-foreground pl-12 select-text`}>{h().description}</Text></If>
        </View>;
      }}</Each>
      <If when={loading()&&!props.model.history.length}><Text class={`${font.caption} text-muted-foreground`}>Loading…</Text></If>
    </View></Scroll></If>
    <If when={props.model.section==="values"||props.model.section==="manifest"}><View class="flex-1 min-h-0 px-4 py-3 gap-2">
      <If when={props.model.section==="values"}><View class="flex-row items-center gap-2">
        <Choice outlined label={props.model.allValues?"All values":"User-supplied"} accessibilityLabel="Values shown" value={props.model.allValues?"all":"user"}
          items={[{value:"user",title:"User-supplied"},{value:"all",title:"All values"}]} onChoose={value=>props.send("allValues",{enabled:value==="all"})}/>
        <Control outlined compact label={props.model.valuesRevealed?"Hide values":"Show values"} onPress={()=>props.send("revealValues",{enabled:!props.model.valuesRevealed})}/>
      </View></If>
      <HelmDocument class="flex-1 min-h-0"/>
    </View></If>
  </View>;
}

/** A labelled native text field with its validation line. */
function Field(props:{label:string;value:string;placeholder?:string;error?:string;disabled?:boolean;onChange:(value:string)=>void}) {
  return <View class="gap-[6px] flex-1 min-w-0">
    <Text class={`${font.label} text-muted-foreground`}>{props.label}</Text>
    <View class="rounded-lg shadow-sm"><WorkspaceSearch label={props.label} placeholder={props.placeholder??""} value={props.value} disabled={!!props.disabled} onChange={({value})=>props.onChange(value)}/></View>
    <If when={props.error}><Text class={`${font.caption} text-destructive`}>{props.error}</Text></If>
  </View>;
}

/** A segmented control: one rounded track, the chosen segment raised. */
function Segmented(props:{label:string;value:string;items:{value:string;title:string}[];disabled?:boolean;onChoose:(value:string)=>void}) {
  return <View accessibilityLabel={props.label} class="h-8 p-[2px] flex-row self-start rounded-lg bg-card border border-line">
    <Each of={props.items} key={i=>i.value}>{i=>
      <Button accessibilityLabel={i().title} selected={props.value===i().value} disabled={props.disabled} onPress={()=>props.onChoose(i().value)}
        class="h-full px-3 justify-center rounded-md focus:outline-2 focus:outline-ring selected:bg-popover selected:shadow-sm hover:bg-hover disabled:opacity-50">
        <Text class={`${props.value===i().value?font.label:font.caption} ${props.value===i().value?"text-foreground":"text-muted-foreground"}`}>{i().title}</Text>
      </Button>}</Each>
  </View>;
}

const steps = [{id:"chart",title:"1. Chart"},{id:"values",title:"2. Release & values"},{id:"review",title:"3. Review"}];
function Steps(props:{step:string}) {
  return <View class="flex-row gap-2">
    <Each of={steps} key={s=>s.id}>{s=>
      <View class="h-6 px-[10px] justify-center rounded-full border" classList={{"bg-primary/12 border-primary/40":props.step===s().id,"border-line":props.step!==s().id}}>
        <Text class={`${props.step===s().id?font.label:font.caption}`} classList={{"text-primary":props.step===s().id,"text-muted-foreground":props.step!==s().id}}>{s().title}</Text>
      </View>}</Each>
  </View>;
}

/** Configured repositories: one line, Manage opens a small list. */
function Repositories(props:{model:HelmInstallView;send:SendHelm}) {
  const manage = signal(false);
  const name = signal("");
  const url = signal("");
  const i = () => props.model;
  return <View class="gap-2">
    <View class="flex-row items-center gap-2">
      <Text class={`${font.caption} text-muted-foreground flex-1 min-w-0 truncate`}>{i().repositories.length?`Repositories: ${i().repositories.map(r=>r.name).join(", ")}`:"No repositories"}</Text>
      <Control outlined compact label="Manage" accessibilityLabel="Manage repositories" selected={manage()} onPress={()=>manage.set(!manage())}/>
      <Control outlined compact label="Update" accessibilityLabel="Update repositories" disabled={i().repositoryBusy||!i().repositories.length} onPress={()=>props.send("updateRepositories")}/>
    </View>
    <If when={i().repositoryMessage}><Text class={`${font.caption} text-destructive select-text`}>{i().repositoryMessage}</Text></If>
    <If when={manage()}><View accessibilityLabel="Repository list" class="rounded-xl border border-line bg-card px-3 py-2 gap-1">
      <Each of={i().repositories} key={r=>r.name}>{r=>
        <View class="h-8 flex-row items-center gap-2 border-b border-line">
          <Text class={`${font.bodyStrong} text-foreground w-[140px] truncate`}>{r().name}</Text>
          <Text class={`${font.caption} text-muted-foreground flex-1 min-w-0 truncate select-text`}>{r().url}</Text>
          <Control compact variant="destructive" label="Remove" accessibilityLabel={`Remove repository ${r().name}`} disabled={i().repositoryBusy} onPress={()=>props.send("removeRepository",{value:r().name})}/>
        </View>}</Each>
      <View class="flex-row items-end gap-2 pt-1">
        <View class="w-[140px]"><Field label="Repository name" value={name()} placeholder="name" onChange={v=>name.set(v)}/></View>
        <Field label="Repository URL" value={url()} placeholder="https://" onChange={v=>url.set(v)}/>
        <Control outlined compact label="Add" accessibilityLabel="Add repository" disabled={i().repositoryBusy||!name()||!url()}
          onPress={()=>{props.send("addRepository",{value:name(),text:url()});name.set("");url.set("");}}/>
      </View>
    </View></If>
  </View>;
}

/** Signing in to an OCI registry; the password stays in the native masked field. */
function RegistrySignIn(props:{model:HelmInstallView;send:SendHelm}) {
  const f = () => props.model.signIn!;
  return <View accessibilityLabel="Registry sign-in" class="rounded-xl border border-line bg-card px-3 py-3 gap-3">
    <View class="flex-row gap-3">
      <Field label="Registry" value={f().registry} placeholder="registry.example.com" disabled={f().busy} onChange={text=>props.send("registryHost",{text})}/>
      <Field label="Username" value={f().username} disabled={f().busy} onChange={text=>props.send("registryUsername",{text})}/>
    </View>
    <View class="gap-[6px]">
      <Text class={`${font.label} text-muted-foreground`}>Password</Text>
      <View class="rounded-lg shadow-sm"><HelmRegistryPassword disabled={f().busy}/></View>
    </View>
    <If when={f().message}><Text role="alert" class={`${font.caption} text-destructive select-text`}>{f().message}</Text></If>
    <View class="flex-row justify-end gap-2">
      <Control outlined compact label="Cancel" accessibilityLabel="Cancel registry sign-in" disabled={f().busy} onPress={()=>props.send("cancelRegistrySignIn")}/>
      <Control compact variant="primary" label={f().busy?"Signing in…":"Sign in"} accessibilityLabel="Sign in to registry"
        disabled={f().busy||!f().registry||!f().username.trim()||!f().typed} onPress={()=>props.send("signInRegistry")}/>
    </View>
  </View>;
}

/** Registries signed in to, each with Sign out. */
function Registries(props:{model:HelmInstallView;send:SendHelm}) {
  const i = () => props.model;
  return <View class="gap-2">
    <If when={i().registries.length}><View class="flex-row flex-wrap items-center gap-x-2">
      <Text class={`${font.caption} text-muted-foreground`}>Registries:</Text>
      <Each of={i().registries} key={h=>h}>{h=><View class="flex-row items-center gap-1">
        <Text class={`${font.caption} text-foreground select-text`}>{h()}</Text>
        <Control compact label="Sign out" accessibilityLabel={`Sign out of ${h()}`} disabled={i().registryBusy} onPress={()=>props.send("signOutRegistry",{text:h()})}/>
      </View>}</Each>
    </View></If>
    <If when={i().registryMessage}><Text class={`${font.caption} text-destructive select-text`}>{i().registryMessage}</Text></If>
  </View>;
}

function ChartStep(props:{model:HelmInstallView;send:SendHelm}) {
  const i = () => props.model;
  return <View class="gap-3 flex-1 min-h-0">
    <Segmented label="Chart source" value={i().source} disabled={!!i().busy||!!i().signIn?.busy}onChoose={value=>props.send("chartSource",{value})}
      items={[{value:"repo",title:"Repositories"},{value:"oci",title:"OCI reference"},{value:"local",title:"Local package"}]}/>
    <If when={i().source==="repo"}><View class="gap-3 flex-1 min-h-0">
      <View class="rounded-lg shadow-sm"><WorkspaceSearch label="Search charts" placeholder="Search charts" value={i().query} disabled={!!i().busy} onChange={({value})=>props.send("searchCharts",{text:value})}/></View>
      {/* The results box appears once there is a search to answer. */}
      <If when={i().query.trim()||i().results.length||i().searching}><View class="flex-1 min-h-[120px] rounded-xl border border-line bg-card overflow-hidden">
        <Scroll class="flex-1 min-h-0"><View>
          <Each of={i().results} key={r=>r.name}>{r=>
            <Button accessibilityLabel={`Chart ${r().name}`} selected={i().chosen===r().name} disabled={!!i().busy} onPress={()=>props.send("chooseChart",{text:r().name})}
              class="px-3 py-2 flex-row items-center gap-3 border-b border-line hover:bg-hover focus:bg-hover selected:bg-selection">
              <View class="flex-1 min-w-0 gap-[2px]">
                <Text class={`${font.bodyStrong} text-foreground truncate`}>{r().name}</Text>
                <If when={r().description}><Text class={`${font.caption} text-muted-foreground truncate`}>{r().description}</Text></If>
              </View>
              <View class="items-end shrink-0">
                <Text class={`${font.caption} tabular-nums text-foreground`}>{r().version}</Text>
                <If when={r().appVersion}><Text class={`${font.meta} tabular-nums text-muted-foreground`}>app {r().appVersion}</Text></If>
              </View>
            </Button>}</Each>
          <View class="px-3 py-2">
            <If when={i().searching}><Text class={`${font.caption} text-muted-foreground`}>Searching…</Text></If>
            <If when={!i().searching&&i().query.trim()&&!i().results.length}><Empty message="No charts match"/></If>
            <If when={i().truncated}><Text class={`${font.caption} text-warning`}>First 200 charts</Text></If>
          </View>
        </View></Scroll>
      </View></If>
      <If when={i().chosen}><View class="flex-row items-center gap-2">
        <Text class={`${font.label} text-muted-foreground`}>Version</Text>
        <Choice outlined label={i().version||"Version"} accessibilityLabel="Chart version" value={i().version} disabled={!i().chosen||!!i().busy}
          items={i().versions.map(v=>({value:v,title:v}))} onChoose={value=>props.send("chartVersion",{value})}/>
      </View></If>
      <Repositories model={i()} send={props.send}/>
    </View></If>
    <If when={i().source==="oci"}><View class="gap-3">
      <View class="flex-row items-end gap-3">
        <Field label="Chart reference" value={i().reference} placeholder="oci://registry/repository/chart" disabled={!!i().busy} onChange={text=>props.send("chartReference",{text})}/>
        <View class="w-[140px]"><Field label="Chart version" value={i().referenceVersion} placeholder="1.0.0" disabled={!!i().busy} onChange={value=>props.send("chartVersion",{value:value.slice(0,64)})}/></View>
        <Control compact label="Sign in" accessibilityLabel="Sign in to a registry" disabled={!!i().busy||!!i().signIn} onPress={()=>props.send("openRegistrySignIn")}/>
      </View>
      <If when={i().signIn}><RegistrySignIn model={i()} send={props.send}/></If>
      <Registries model={i()} send={props.send}/>
    </View></If>
    <If when={i().source==="local"}><View class="flex-row items-center gap-2">
      <Control outlined compact icon="folder" label="Choose file" accessibilityLabel="Choose chart package" disabled={!!i().busy} onPress={()=>props.send("pickPackage")}/>
      <Text class={`${font.caption} font-mono text-foreground flex-1 min-w-0 truncate select-text`}>{i().package}</Text>
    </View></If>
  </View>;
}

function ValuesStep(props:{model:HelmInstallView;send:SendHelm}) {
  const i = () => props.model;
  return <View class="gap-3 flex-1 min-h-0">
    <If when={!i().upgrade}><View class="flex-row gap-3">
      <Field label="Release name" value={i().release} error={i().releaseError} disabled={!!i().busy} onChange={text=>props.send("releaseName",{text})}/>
      <Field label="Namespace" value={i().namespace} error={i().namespaceError} disabled={!!i().busy} onChange={text=>props.send("releaseNamespace",{text})}/>
    </View></If>
    <Text class={`${font.caption} text-muted-foreground`}>{i().chartName} {i().chartVersion}{i().appVersion?` · app ${i().appVersion}`:""}</Text>
    <If when={i().upgrade}><Control outlined compact label={i().valuesRevealed?"Hide sensitive values":"Show sensitive values"} disabled={!!i().busy} onPress={()=>props.send("toggleUpgradeValues")}/></If>
    <View class="flex-1 min-h-0 rounded-xl border border-line overflow-hidden"><HelmValues class="flex-1 min-h-0"/></View>
    <If when={i().valuesError}><Text class={`${font.caption} text-destructive`}>{i().valuesError}</Text></If>
  </View>;
}

function ReviewStep(props:{model:HelmInstallView;connection:string;send:SendHelm}) {
  const i = () => props.model;
  const to = () => `${i().chartName}-${i().chartVersion}`;
  return <Scroll class="flex-1 min-h-0"><View>
    <If when={i().upgrade}>
      <Fact label="Chart" value={`${i().fromChart} → ${to()}`}/>
      <Fact label="App version" value={`${i().fromAppVersion||"—"} → ${i().appVersion||"—"}`}/>
    </If>
    <If when={!i().upgrade}>
      <Fact label="Chart" value={`${i().chartName} ${i().chartVersion}`}/>
      <If when={i().appVersion}><Fact label="App version" value={i().appVersion}/></If>
    </If>
    <Fact label="SHA-256" value={i().digest} mono/>
    <Fact label="Release" value={`${i().release} in ${i().namespace} on ${props.connection}`}/>
    <View class="flex gap-3 py-[7px] border-b border-line items-center">
      <View class="w-[128px] shrink-0"><Text class={`${font.caption} text-muted-foreground`}>Kubernetes admission</Text></View>
      <StatusText label={i().admittedResources?"Dry run passed":"No resources"} tone="success"/>
    </View>
    <Fact label={i().upgrade?"Renders":"Creates"} value={i().kinds||"No resources"}/>
    <HelmReviewDiff lifecycle={false}/>
    <If when={i().notes}><View class="pt-4"><Notes model={i()} send={props.send}/></View></If>
  </View></Scroll>;
}

/** Install or upgrade: chart, release and values, then a server-checked review and one submit. */
function InstallSheet(props:{model:HelmView;send:SendHelm}) {
  const i = () => props.model.install!;
  const title = () => i().upgrade?`Upgrade ${i().release}`:"Install chart";
  const verb = () => i().upgrade?"Upgrade":"Install";
  const ready = () => {
    const x = i();
    if(x.busy) return false;
    if(x.step==="chart") return x.signIn?false:x.source==="repo"?!!x.chosen&&!!x.version:x.source==="oci"?x.reference.startsWith("oci://")&&!!x.referenceVersion:!!x.package;
    if(x.step==="values") return !!x.release&&!!x.namespace&&!x.releaseError&&!x.namespaceError&&!x.valuesError;
    return !x.message;
  };
  const busy = () => ({pulling:"Pulling chart…",preparing:"Checking with the server…",applying:i().upgrade?"Upgrading…":"Installing…"} as Record<string,string>)[i().busy] ?? "";
  return <Sheet label={title()} width="w-[680px]" closeOnEscape={i().busy!=="applying"} onClose={()=>props.send("closeInstall")}
    class={`max-h-full flex flex-col ${i().step!=="chart"||i().source!=="repo"||i().query.trim()||i().results.length>0||i().searching?"h-[620px]":""}`}>
    <View class="gap-[2px]">
      <Text role="header" class={`${font.title} text-foreground`}>{title()}</Text>
      <Text class={`${font.caption} text-muted-foreground`}>{props.model.connection}</Text>
    </View>
    <Steps step={i().step}/>
    <View class="flex-1 min-h-0">
      <If when={i().step==="chart"}><ChartStep model={i()} send={props.send}/></If>
      <If when={i().step==="values"}><ValuesStep model={i()} send={props.send}/></If>
      <If when={i().step==="review"}><ReviewStep model={i()} connection={props.model.connection} send={props.send}/></If>
    </View>
    <If when={i().message}><View class="flex-row items-center gap-3">
      <Text role="alert" class={`${font.caption} text-destructive select-text flex-1 min-w-0`}>{i().message}</Text>
      <If when={i().signInOffer&&!i().signIn&&i().step==="chart"}><Control outlined compact label={`Sign in to ${i().signInOffer}`}
        onPress={()=>props.send("openRegistrySignIn",{enabled:true})}/></If>
    </View></If>
    <View class="flex-row items-center gap-2">
      <Text class={`${font.caption} text-muted-foreground flex-1`}>{busy()}</Text>
      <Control outlined compact label="Cancel" accessibilityLabel="Cancel install" disabled={i().busy==="applying"} onPress={()=>props.send("closeInstall")}/>
      <If when={i().step!=="chart"}><Control outlined compact label="Back" disabled={!!i().busy} onPress={()=>props.send("backInstall")}/></If>
      <If when={i().step==="chart"}><Control compact variant="primary" label="Continue" disabled={!ready()} onPress={()=>props.send("continueInstall")}/></If>
      <If when={i().step==="values"}><Control compact variant="primary" label={`Review ${verb().toLowerCase()}`} disabled={!ready()} onPress={()=>props.send("reviewInstall")}/></If>
      <If when={i().step==="review"&&!i().message}><Control compact variant="primary" label={`${verb()} ${i().release} on ${props.model.connection}`} disabled={!ready()} onPress={()=>props.send("submitInstall")}/></If>
    </View>
  </Sheet>;
}

/** Helm releases on the connected cluster: list, inspector and reviewed changes. */
export function HelmPage(props:{model:HelmView;send:SendHelm;connected:boolean}) {
  const m = () => props.model;
  return <View class="flex-1 min-w-0 min-h-0 bg-background flex flex-col">
    <Header model={m()} send={props.send} connected={props.connected}/>
    <If when={m().state==="approve"}><Approve model={m()} send={props.send}/></If>
    <If when={m().state==="noHelm"}><View class="px-5 py-6 gap-2 items-start">
      <Text class={`${font.section} text-foreground`}>Helm was not found</Text>
      <Text class={`${font.caption} text-muted-foreground`}>Looked in /opt/homebrew/bin, /usr/local/bin and /usr/bin.</Text>
      <Control outlined compact label="Look again" onPress={()=>props.send("refresh")}/>
    </View></If>
    <If when={!props.connected}><View class="px-5 py-6"><Empty message="Connect a cluster to list its releases"/></View></If>
    <If when={props.connected&&(["finding","starting","inactive"].includes(m().state)||m().state==="loading"&&!m().releases.length)}><View class="px-5 py-6 flex-row items-center gap-2">
      <WorkspaceIcon name="refresh-cw" class="size-3"/><Text class={`${font.caption} text-muted-foreground`}>{m().state==="loading"?"Listing releases…":"Starting Helm…"}</Text>
    </View></If>
    <If when={m().message}><Notice danger={m().state==="failed"} warning={m().state!=="failed"} message={m().message}/></If>
    <If when={m().state==="ready"||m().releases.length>0}><View class="flex-1 min-h-0 flex-row">
      <Table model={m()} send={props.send}/>
      <If when={m().selected}><Inspector model={m()} send={props.send}/></If>
    </View></If>
    <If when={m().install}><InstallSheet model={m()} send={props.send}/></If>
  </View>;
}
