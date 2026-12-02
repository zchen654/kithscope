import { computed, effect, platform, signal, Scroll, Text, View } from "nsh";
import { Link } from "nsh/base";
import { updateActionLabel, type useAppUpdate } from "../components/AppUpdate";
import { WorkspaceSearch, SettingsPane, type WorkspaceAction, type WorkspaceView } from "kithscope/workspace";
import { Control, Empty, IconButton, Inert, PageHeader, Section, font } from "../components/Controls";
import { ConnectionsPage, type SendConnections } from "../components/Connections";
import type { ConnectionsView } from "kithscope/workspace";

/** Every shortcut the workspace binds (Workspace.tsx, its menus and native lists). */
const shortcuts:[string,string][] = [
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
    "Settings › Connections › Add kubeconfig or Use ~/.kube/config. Only the file's reference is saved; credentials stay in that file.",
    "Connect on a context's row, or choose the context from the sidebar's connection menu.",
    "Kithscope never connects on its own. Disconnect from the connection's row.",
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
  {id:"appearance",title:"Appearance",icon:"palette",label:"Settings Appearance"},
  {id:"shell",title:"Shell & logs",icon:"square-terminal",label:"Settings Shell and logs"},
  {id:"connections",title:"Connections",icon:"server",label:"Settings Connections"},
  {id:"help",title:"Help",icon:"circle-help",label:"Settings Help"},
  {id:"about",title:"About",icon:"info",label:"Settings About"},
] as const;

/** Settings is a page in the workspace: it replaces the content while open,
 *  keeps its section and any unsaved form, and adds no work tab. */
export function SettingsPage(props:{update:ReturnType<typeof useAppUpdate>;model:WorkspaceView;navigate:(action:WorkspaceAction)=>void;helpRequest?:number;connections:ConnectionsView;sendConnections:SendConnections}) {
  const inert=Inert();
  const section = signal<string>("appearance");
  const search = signal("");
  const matches=(text:string)=>search().toLowerCase().trim().split(/\s+/).every(word=>text.toLowerCase().includes(word));
  const matchingGuides=()=>guides.filter(g=>matches([g.title,...g.steps].join(" ")));
  const matchingShortcuts=()=>shortcuts.filter(s=>matches(s.join(" ")));
  effect(()=>{if((props.helpRequest??0)>0)section.set("help");});
  const route = computed(()=>props.model.route);
  effect(()=>{if(route()==="connections")section.set("connections");});
  effect(()=>{if(section()==="connections")props.sendConnections("refresh");});
  const title=()=>sections.find(s=>s.id===section())?.title??"Settings";
  return <View class="absolute inset-0 bg-background flex-row">
    <View class="w-[196px] shrink-0 border-r border-line px-[10px] py-4 gap-[2px]">
      <Each of={[...sections]} key={s=>s.id}>{s=>
        <Control align="start" label={s().title} accessibilityLabel={s().label} icon={s().icon} weight="medium" selected={section()===s().id} onPress={()=>section.set(s().id)} />}</Each>
    </View>
    <View class="flex-1 min-w-0">
      <PageHeader title={section()==="about"?"About Kithscope":title()}>
        <IconButton label="Close settings" tooltip="Close settings (⌘W)" icon="x" regular onPress={()=>props.navigate("closeUtility")} />
      </PageHeader>
      <View class="flex-1 min-h-0">
        <View class={`flex-1 min-w-0 ${section()==="about"||section()==="help"||section()==="connections"?"hidden":""}`}><SettingsPane connections={false} shell={section()==="shell"} class="flex-1 min-w-0" /></View>
        <View accessibilityElementsHidden={section()!=="connections"} class={`absolute inset-0 bg-background ${section()==="connections"?"":"hidden"}`}><ConnectionsPage model={props.connections} send={props.sendConnections}/></View>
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
