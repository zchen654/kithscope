import { platform, signal, Scroll, Text, View } from "nsh";
import { Link } from "nsh/base";
import { updateActionLabel, type useAppUpdate } from "../components/AppUpdate";
import { WorkspaceSearch, SettingsPane, type WorkspaceView } from "kithscope/workspace";
import { Control, Empty, IconButton, Inert, InertWhen, Section, font } from "../components/Controls";
import { Brand } from "./ClusterLibrary";
import { ConnectActions } from "../components/CloudConnect";
import { ConnectionsPage, type SendConnections } from "../components/Connections";
import type { ConnectionsView } from "kithscope/workspace";

/** Every shortcut the workspace binds (Workspace.tsx, its menus and native lists). */
const shortcuts:[string,string][] = [
  ["⌘O","Import kubeconfig"],
  ["⌘P","Go to a kind, a recent resource or an action"],
  ["⌘N","New resource for the list on screen"],
  ["⌘K","Search the current list"],
  ["⌘F","Find in logs, details or the draft editor"],
  ["↑ ↓ Home End","Move through rows"],
  ["Return","Inspect the selected row"],
  ["Shift-F10","Actions for the selected row"],
  ["⌥⌘F","Forward a port of the inspected resource"],
  ["Escape","Close the innermost menu, popup or inspector"],
  ["⌘1–⌘8","Select a tab by position"],
  ["⌘9","Select the last tab"],
  ["⌘⇧] / ⌘⇧[","Select the next or previous tab"],
  ["⌘W","Close the current tab or page"],
  ["⌘⇧W","Close the window"],
  ...(platform.os==="macos"?[["⌃`","Open Terminal"] as [string,string]]:[]),
  ["⌘,","Open Settings"],
  ["⌘/","Open Help"],
  ["⌘Escape","Return from the shell to application controls"],
  ["Ctrl-C / Ctrl-D","Interrupt / send EOF in the shell"],
];

/** Task guides in the product's own words: each names the controls it uses. */
const guides:{title:string;steps:string[]}[] = [
  {title:"Connect to a cluster",steps:[
    "Choose Import kubeconfig, or drop a file on Clusters and select the contexts to keep.",
    "Connect to cloud uses an existing CLI profile or a supported browser sign-in.",
    "Select a cluster, check the account and namespace, then press Return.",
    "Use the cluster menu to switch or disconnect. Settings › Connections manages files and approvals.",
  ]},
  {title:"Find a failing Pod",steps:[
    "Pods › Needs attention shows active problems and recently recovered Pods.",
    "Status filters by one status; each shows how many Pods it matches.",
    "⌘K searches names, namespaces and statuses. Return inspects the selected row.",
  ]},
  {title:"Read logs",steps:[
    "In the inspector, Current logs or Previous logs opens the log dock; each source gets its own Logs tab. Expand selects it.",
    "Current and Previous switch between the running and the last terminated container.",
    "A session keeps its original cluster and target, even after you switch connection.",
  ]},
  {title:"Open a Pod shell",steps:[
    "Pods › row actions (…) › Shell, or Shell beside a running container in its details.",
    "It opens in the bottom pane with the default shell (Auto finds Bash, Ash or Sh). The pane's selectors change the container or shell. Your access must allow Pod exec.",
    "Each shell tab keeps its original cluster, Pod and container while you browse. Closing its tab ends the shell; Stop detaches an Attach session. Hiding the window keeps it running.",
    "Ctrl-C interrupts, Ctrl-D sends EOF, and ⌘Escape returns to application controls. Click the terminal to resume typing. Failed sessions do not reconnect or replay input.",
  ]},
  {title:"Change a resource safely",steps:[
    "YAML › Edit opens a local draft. Apply writes the reviewed change to the cluster.",
    "Validate & review runs a server dry-run and shows Before → After and the exact YAML.",
    "Apply reviewed change rechecks the UID and version. Discard draft asks first.",
  ]},
  {title:"When access is denied",steps:[
    "A notice above the list says what failed and how old the rows are.",
    "The connection reads Limited access while other lists keep working.",
    "Ask for permission for that operation, or choose a namespace you can read.",
  ]},
  {title:"Browse other resource types",steps:[
    "The sidebar groups lists by purpose. All resource types shows every type this cluster serves.",
    "Choose a type to list it. Rows use the same inspector, actions (…) and YAML.",
  ]},
];

const sections=[
  {id:"connections",title:"Connections",icon:"network",label:"Settings Connections"},
  {id:"appearance",title:"Appearance",icon:"palette",label:"Settings Appearance"},
  {id:"shell",title:"Shell & logs",icon:"square-terminal",label:"Settings Shell and logs"},
  {id:"help",title:"Help",icon:"circle-help",label:"Settings Help"},
  {id:"about",title:"About",icon:"info",label:"Settings About"},
];
export function SettingsSidebar(props:{section:string;select:(id:string)=>void;clusters:()=>void}){
  return <View class="flex-1 min-h-0">
    <Brand title="Settings"/>
    <Scroll class="flex-1 min-h-0" contentClass="px-[14px] pt-3 pb-4 gap-1">
      <Control align="start" icon="arrow-left" label="Clusters" onPress={props.clusters}/>
      <Each of={sections} key={s=>s.id}>{s=><View>
        <If when={s().id==="connections"||s().id==="help"}><Text class={`${font.meta} font-semibold text-muted-foreground px-3 pt-6 pb-2`}>{s().id==="help"?"Kithscope":"Preferences"}</Text></If>
        <Control align="start" label={s().title} accessibilityLabel={s().label} icon={s().icon} weight="medium" selected={props.section===s().id} onPress={()=>props.select(s().id)}/>
      </View>}</Each>
    </Scroll>
  </View>;
}

/** The utility sidebar owns selection. The page keeps unsaved fields across navigation. */
export function SettingsPage(props:{update:ReturnType<typeof useAppUpdate>;model:WorkspaceView;close:()=>void;section:string;openCloud:()=>void;connections:ConnectionsView;sendConnections:SendConnections}) {
  const inert=Inert();
  const section=()=>props.section;
  const compact=signal(false);
  const search = signal("");
  const matches=(text:string)=>search().toLowerCase().trim().split(/\s+/).every(word=>text.toLowerCase().includes(word));
  const matchingGuides=()=>guides.filter(g=>matches([g.title,...g.steps].join(" ")));
  const matchingShortcuts=()=>shortcuts.filter(s=>matches(s.join(" ")));
  const title=()=>sections.find(s=>s.id===section())?.title??"Settings";
  return <View class="absolute inset-0 bg-background items-center" onLayout={({bounds})=>{if(bounds.size.width)compact.set(bounds.size.width<642);}}>
    <View class="flex-1 min-w-0 w-full max-w-[868px]">
      <View class="flex-row items-center gap-2 pt-[22px] pb-6 px-7 shrink-0" desktop={{windowDrag:true}}>
        <Text role="header" class="text-[24px] leading-[32px] font-semibold text-foreground truncate flex-1 min-w-0">{section()==="about"?"About Kithscope":title()}</Text>
        <If when={section()==="connections"}><ConnectActions send={props.sendConnections} open={props.openCloud} small={compact()}/></If>
        <IconButton label="Close settings" tooltip="Close settings (⌘W)" icon="x" regular onPress={props.close}/>
      </View>
      <View class="flex-1 min-h-0">
        <If when={section()==="shell"||section()==="appearance"}><SettingsPane connections={false} shell={section()==="shell"} class="flex-1 min-w-0"/></If>
        <InertWhen when={section()!=="connections"}><View accessibilityElementsHidden={section()!=="connections"} class={`absolute inset-0 bg-background ${section()==="connections"?"":"hidden"}`}><ConnectionsPage model={props.connections} send={props.sendConnections}/></View></InertWhen>
        <If when={section()==="about"}><Scroll class="absolute inset-0 bg-background"><View class="px-7 pb-7 gap-4 items-start">
          <View class="gap-1">
            <Text class={`${font.body} tabular-nums text-foreground`}>Version {props.model.version}</Text>
            <Text class={`${font.caption} text-muted-foreground`}>By zchen654 and contributors</Text>
          </View>
          <View class="flex-row flex-wrap items-center gap-4">
            <AboutLink label="GitHub repository" href="https://github.com/zchen654/kithscope"/>
            <AboutLink label="Apache 2.0 license" href="https://github.com/zchen654/kithscope/blob/main/LICENSE"/>
          </View>
          <If when={props.update.supported}><View class="items-start gap-2">
            <If when={props.update.state()} else={<Control compact outlined label={props.update.checking() ? "Checking for updates…" : "Check for updates"}
              disabled={props.update.checking()} onPress={()=>{void props.update.check(true);}}/>}>{state=>
              <Control compact outlined label={updateActionLabel(state())} disabled={state().phase==="downloading" || state().phase==="restarting"}
                onPress={()=>{void props.update.activate();}}/>}</If>
            <If when={props.update.checkStatus()}>{message=><Text accessibilityLiveRegion="polite" class={`${font.caption} text-muted-foreground`}>{message()}</Text>}</If>
          </View></If>
        </View></Scroll></If>
        <If when={section()==="help"}><Scroll class="absolute inset-0 bg-background"><View class="px-7 gap-6 pb-8 max-w-[656px]">
          <View class="flex gap-2 items-center"><WorkspaceSearch disabled={inert()} label="Search Help" placeholder="Search tasks and keyboard shortcuts" value={search()} onChange={({value})=>search.set(value)} class="flex-1 min-w-0"/><If when={search()}><Control compact label="Clear search" onPress={()=>search.set("")}/></If></View>
          <If when={!matchingGuides().length&&!matchingShortcuts().length}><Empty message="No matching help"/></If>
          <View class="gap-5"><Each of={matchingGuides()} key={g=>g.title}>{g=><View class="gap-[6px]">
            <Text role="header" class={`${font.section} text-foreground`}>{g().title}</Text>
            <Each of={g().steps.map((step,i)=>({step,i}))} key={x=>String(x.i)}>{x=><View class="flex gap-2">
              <Text class={`${font.caption} tabular-nums text-muted-foreground w-[14px] shrink-0`}>{x().i+1}</Text>
              <Text class={`${font.caption} text-foreground flex-1 min-w-0`}>{x().step}</Text>
            </View>}</Each>
          </View>}</Each></View>
          <If when={matchingShortcuts().length}><Section title="Keyboard shortcuts" last>
            <View><Each of={matchingShortcuts()} key={s=>s[0]}>{s=><View class="flex gap-3 py-[7px] border-b border-line">
              <Text class={`${font.caption} text-foreground w-[120px] shrink-0`}>{s()[0]}</Text>
              <Text class={`${font.caption} text-muted-foreground flex-1 min-w-0`}>{s()[1]}</Text>
            </View>}</Each></View>
          </Section></If>
        </View></Scroll></If>
      </View>
    </View>
  </View>;
}

function AboutLink(props:{label:string;href:string}) {
  const inert=Inert();
  return <Link href={props.href} accessibilityLabel={props.label} disabled={inert()}
    class="min-h-[24px] justify-center rounded-sm focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2">
    <Text class={`${font.body} underline text-primary`}>{props.label}</Text>
  </Link>;
}
