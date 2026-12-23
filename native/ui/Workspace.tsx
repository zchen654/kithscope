import { ResourceOperations } from "./components/ResourceOperations";
import { SignIn } from "./components/SignIn";
import { PluginReview, useConnections } from "./components/Connections";
import { PodShellPage } from "./pages/PodShellPage";
import { effect, keymap, mount, platform, signal, type Signal, Scroll, Text, untracked, View, type ScrollRef } from "nsh";
import { Button, Select, Tab, Tabs } from "nsh/base";
import { Application, Menu, currentWindow, titleBar } from "nsh/desktop";
import { ConfirmKeys, HelmHost, type HelmCommand, type HelmView, Workspace, WorkspaceSidebar, WorkspaceContent, PodShellLayout, PodShellDock, ResourceWorkflowHost, WorkspaceIcon, type ResourceTypeView, type ResourceWorkflowView, type TypeCountView, type ResourceWorkflowCommand, type WorkspaceView, type WorkspaceAction, type WorkspaceCommand } from "kithscope/workspace";
import { ConnectionPicker, MENU_ITEM, PopupLabel, Solid, popupSurface, popupGlass, Control, IconButton, InertWhen, Motion, connectionTone, font, isConnected, motion } from "./components/Controls";
import { AppUpdateButton, AppUpdateNotice, useAppUpdate } from "./components/AppUpdate";
import { ClusterLibrary, LibrarySidebar, useClusterLibrary } from "./pages/ClusterLibrary";
import { CloudConnect, ImportPreview } from "./components/CloudConnect";
import { SettingsPage, SettingsSidebar } from "./pages/SettingsPage";
import { ForwardsPage } from "./pages/ForwardsPage";
import { ResourcePage } from "./pages/ResourcePage";
import { ResourceNavigation, ResourceWorkflowPage, emptyWorkflow, typeTitle, type SendWorkflow } from "./pages/ResourceWorkflow";
import { Overview } from "./pages/Overview";
import { GoTo, servedTypes, type GoToChoice } from "./components/GoTo";
import { HelmPage, emptyHelm, type SendHelm } from "./pages/HelmPage";

/** One work tab, as the strip, its overflow menu and the keyboard all see it. */
type StripTab={key:string;title:string;label:string;tooltip?:string;selected:boolean;edited?:boolean;select:()=>void;closeLabel:string;close:()=>void};
type TabFrame={x:number;w:number};
/** The selected tab's pill (UI_DESIGN.md › Work tabs): the layer's own corner
 * radius, fill and hairline. It clips, so the hairline is the layer's own border,
 * which Core Animation reshapes with the frame while the pill travels. A stroke or
 * shadow is a sublayer that keeps its old shape mid-travel (square boxes), and a
 * clipping layer drops its own shadow, so the pill has none. */
const TAB_PILL="h-7 rounded-full border border-line overflow-hidden";
/** The pill's fill: raised on the glass strip, the window colour on the solid one. */
const pillFill=(solid:boolean)=>solid?"bg-background":"bg-raised";
function WorkTab(props:{tab:StripTab;still:boolean;solid:boolean;onFrame:(frame:TabFrame)=>void}) {
  // Tabs are pills inside one glass capsule. The selected pill is the strip's native
  // indicator: one pill that travels to a newly selected tab and is what rests
  // there. Under Reduce motion nothing travels and the selected tab draws it.
  // The title and its × share one hover and one pill. As Chrome's, the × shows on
  // the selected, hovered or keyboard-focused tab only. The title starts 12pt in,
  // left-aligned (no favicon lane); the × fades in over the 24pt trailing padding:
  // tabs never change width or shift under the pointer.
  const hovered=signal(false);
  const showClose=()=>props.tab.selected||hovered();
  return <View class="relative h-7 shrink-0 rounded-full" classList={{"hover:bg-hover":!props.tab.selected}}
    onMouseEnter={()=>hovered.set(true)} onMouseLeave={()=>hovered.set(false)}
    onAuxClick={({button})=>{if(button==="middle") props.tab.close();}}
    onLayout={({bounds})=>props.onFrame({x:bounds.origin.x,w:bounds.size.width})}>
    <If when={props.still&&props.tab.selected}><View accessibilityElementsHidden class={`absolute left-0 top-0 w-full pointer-events-none ${TAB_PILL} ${pillFill(props.solid)}`}/></If>
    <Tab accessibilityLabel={props.tab.label} selected={props.tab.selected} tooltip={props.tab.tooltip??props.tab.title} onPress={()=>props.tab.select()}
      class="pl-3 pr-6 h-7 max-w-[284px] min-w-0 justify-start rounded-full focus-visible:outline-2 focus-visible:outline-ring">
      <View class="h-full flex items-center gap-[6px] min-w-0 max-w-full">
        <If when={props.tab.edited}><View accessibilityLabel="Edited" class="size-[6px] rounded-full bg-warning shrink-0"/></If>
        <Text class={`${font.label} truncate max-w-[240px]`} classList={{"text-foreground":props.tab.selected,"text-muted-foreground":!props.tab.selected}}>{props.tab.title}</Text>
      </View>
    </Tab>
    <Button accessibilityLabel={props.tab.closeLabel} tooltip={`${props.tab.closeLabel} (⌘W when selected)`} onPress={()=>props.tab.close()}
      class="absolute right-[2px] top-1 size-5 items-center justify-center rounded-full text-muted-foreground hover:bg-hover hover:text-foreground focus-visible:opacity-100 focus-visible:outline-2 focus-visible:outline-ring"
      classList={{"opacity-0":!showClose()}} style={{transitionProperty:"opacity",transitionDuration:props.still?0:motion.control}}>
      <WorkspaceIcon name="x" class="size-3" />
    </Button>
  </View>;
}

/** Every open tab in one menu, shown only when the strip overflows. */
function TabsMenu(props:{entries:StripTab[]}) {
  const solid=Solid();
  // The tab on screen carries the check, as every popup's current choice does.
  const current=()=>props.entries.find(e=>e.selected)?.key??null;
  return <Select accessibilityLabel="All open tabs" items={props.entries.map(e=>({value:e.key,title:e.title}))} value={current()}
    onChange={({value})=>{const e=props.entries.find(e=>e.key===value);if(e&&!e.selected)e.select();}}
    popupClass={popupSurface(solid())} popupStyle={{minWidth:220,maxWidth:420,...popupGlass(solid())}}
    listClass="max-h-[360px]" itemClass={MENU_ITEM}
    renderItem={entry=><PopupLabel title={entry.title} current={entry.value===current()}/>}
    trigger={<Button accessibilityLabel="All open tabs" tooltip="All open tabs" class="size-[30px] shrink-0 items-center justify-center rounded-full hover:bg-hover focus:outline-2 focus:outline-ring"><WorkspaceIcon name="chevron-down" class="size-[14px]"/></Button>} />;
}

// Workspace composition is TSX. Native widgets retain their Rust state/services.
function App() {
  const appWindow = currentWindow();
  const model = signal<WorkspaceView>({ connection:"Disconnected", connections:[], status:"", session:"", settings:false, editing:false,nativeDraft:"",nativeDraftEdited:false,version:"",connectionState:"", signIn:[], tabs:[], resources:[], activeResource:null,shells:[],activeShell:null,shellExpanded:false,shellFocused:false, resourceMessage:"", activeTab:null, route:"overview", forwards:[], recentForwards:[], podCount:null, deploymentCount:null, reduceMotion:false,reduceTransparency:false, overview:{scopeKey:"",metrics:"Metrics: not requested. Connect a cluster to load them.",scope:"All permitted namespaces",kind:"Pods",fixture:false,loading:false,total:null,ready:null,activeIssues:null,recovered:null,issues:[],states:[],namespaces:[],usage:{samples:0,cpuCores:null,memoryBytes:null,cpu:[],memory:[]}} });
  const update = useAppUpdate(()=>!!model().version);
  const command = signal<WorkspaceCommand|null>(null);
  let sequence=0;
  const workflow = signal<ResourceWorkflowView>(emptyWorkflow);
  const sidebarCounts = signal(new Map<number, Signal<TypeCountView | null>>());
  const countSlot = (id:number) => {
    const slots=sidebarCounts();
    let slot=slots.get(id);
    if (!slot) {
      slot=signal<TypeCountView | null>(null);
      slots.set(id,slot);
    }
    return slot;
  };
  const replaceCounts = (counts:TypeCountView[]) => {
    const slots=new Map<number, Signal<TypeCountView | null>>();
    for (const count of counts) slots.set(count.id,signal<TypeCountView | null>(count));
    sidebarCounts.set(slots);
  };
  const workflowCommand = signal<ResourceWorkflowCommand>({sequence:0,action:"refreshCatalogue"});
  const generic = signal(false);
  // Generic list tabs, one per kind (`id` null: Resource types), each a work tab
  // like Pods and Deployments. Each kind keeps its query and scroll position
  // within the connection's current namespace scope.
  const listTabs = signal<{id:number|null;title:string}[]>([]);
  // Help › Kithscope Help (⌘/) opens Settings at Help: task guides and shortcuts.
  const section=signal("appearance");
  const libraryShown=()=>model().route==="connections";
  const settingsShown=()=>model().route==="settings";
  const canReturn=()=>!!model().connectionState||model().overview.fixture||!!model().tabs.length;
  // Settings is a page, not a tab. It stays mounted once opened, so a section
  // and an unsaved connection form survive a trip to a list and back.
  const settingsMounted = signal(false);
  // Port forwards are managed on a page like Settings; they start from a
  // resource's Ports, never here.
  const forwardsOpen = signal(false);
  const forwardAction = (a:WorkspaceAction) => a.startsWith("forward");
  function showForwards() { go("closeUtility"); forwardsOpen.set(true); }
  // Helm releases are a page like Forwards; Helm starts only once it is shown.
  const helmOpen = signal(false);
  const helm = signal<HelmView>(emptyHelm);
  // Go to › Install chart opens the sheet once Helm can install (it may be starting).
  const installPending = signal(false);
  effect(() => { if(!installPending()) return; if(!helmOpen()) { installPending.set(false); return; } if(helm().canInstall&&!helm().install) { installPending.set(false); untracked(()=>sendHelm("openInstall")); } });
  const helmCommand = signal<HelmCommand>({sequence:0,action:"refresh"});
  const sendHelm:SendHelm = (action,fields={})=>helmCommand.set({...fields,sequence:helmCommand().sequence+1,action});
  function showHelm() { go("closeUtility"); helmOpen.set(true); }
  effect(() => { if(settingsShown()) settingsMounted.set(true); });
  function showHelp() { section.set("help");go("settings"); }
  function manageConnections(){section.set("connections");go("settings");}
  function closeSettings(){go(canReturn()?"closeSettings":"connections");}
  function closeLibrary(){go("closeUtility");}
  const send:SendWorkflow = (action,fields={})=>{ if(action!=="listRecent"&&goToOpen()) goToOpen.set(false); workflowCommand.set({...fields,sequence:workflowCommand().sequence+1,action}); };
  // Pods and Deployments are native lists, not generic ones.
  function nativeGo(action:"pods"|"deployments") { generic.set(false); go(action); }
  // Overview's Nodes, Deployments and warnings are watched only while it is on screen.
  const overviewShown = () => model().route==="overview"&&!generic()&&!model().settings&&!model().editing&&!helmOpen()&&!forwardsOpen();
  let watchingOverview = "";
  effect(() => { const on=overviewShown()&&!!model().connectionState, key=on?`on|${model().overview.scopeKey}`:"off"; if(key===watchingOverview) return; watchingOverview=key; untracked(()=>send("watchOverview",{enabled:on})); });
  const listSelected = () => !shellFull() && generic() && workflow().activePage==null && !workflow().editing && !model().settings && !forwardsOpen() && !helmOpen();
  // Kinds are a connection's catalogue: another connection's list tabs go.
  let listConnection = "";
  effect(() => { const c=workflow().connection; if(c===listConnection) return; listConnection=c; untracked(()=>{ if(listTabs().some(l=>l.id!=null)) listTabs.set(listTabs().filter(l=>l.id==null)); }); });
  const listKey = (id:number|null) => id==null ? "list-types" : `list-${id}`;
  // The generic list on screen is this kind's (or the type catalogue, `id` null).
  const listSelectedFor = (id:number|null) => listSelected() && (id==null ? workflow().selectedType==null : workflow().selectedType===id);

  // Every open tab in strip order, with the one rule for which is selected: the
  // strip, its overflow menu, ⌘1–⌘9, ⌘⇧] / ⌘⇧[ and ⌘W all read this list, so they
  // never disagree about order, count or selection. A tab is selected only while
  // its surface is the one on screen (no page, Helm or Forwards over it).
  const covered = () => model().settings || forwardsOpen() || helmOpen();
  // The generic list (page null) or one of its resource pages. A shown resource
  // draft steps aside to its own tab, as ⌘W does, rather than hiding the target.
  function showWorkflow(page:number|null) {
    go("closeUtility"); generic.set(true);
    const w=workflow();
    if(page==null) { if(w.editing||w.activePage!=null) send("showList"); }
    else if(w.editing||w.activePage!==page) send("selectPage",{id:page});
  }
  const rawTabs = ():StripTab[] => [
    ...model().tabs.map(tab=>({key:`t${tab.id}`,title:tab.title,label:`Work tab ${tab.title}`,tooltip:tab.context||tab.title,
      selected:tab.route==="shell" ? shellFull()&&tab.shellId===model().activeShell : !shellFull()&&model().activeTab===tab.id&&!model().editing&&!generic()&&!covered(),
      select:()=>go("selectTab",tab.id),
      closeLabel:`Close ${tab.route==="logs"||tab.route==="resource"||tab.route==="shell" ? tab.title : tab.route}`,close:()=>closeWorkTab(tab.id)})),
    ...listTabs().map(l=>({key:listKey(l.id),title:l.title,label:`Work tab ${l.title}`,selected:listSelectedFor(l.id),
      select:()=>selectList(l.id),
      closeLabel:`Close ${l.title}`,close:()=>closeListTab(l.id)})),
    ...workflow().pages.map(page=>({key:`p${page.id}`,title:`${page.kind} · ${page.title}`,label:`Work tab ${page.kind} · ${page.title}`,
      tooltip:`${page.kind} · ${page.origin} / ${page.namespace||"Cluster-scoped"} / ${page.title} · UID ${page.uid}`,
      selected:!shellFull()&&generic()&&workflow().activePage===page.id&&!workflow().editing&&!covered(),
      select:()=>showWorkflow(page.id),
      closeLabel:`Close resource tab ${page.kind} · ${page.title}`,close:()=>closeResourceTab(page.id)})),
    ...(model().nativeDraft?[{key:"native-draft",title:`Draft: ${model().nativeDraft}`,label:"Resume kept draft",
      tooltip:model().nativeDraftEdited?"Draft with local changes":"Draft",
      selected:!shellFull()&&model().editing&&!generic()&&!covered(),edited:model().nativeDraftEdited,select:()=>go("resumeDraft"),
      closeLabel:`Close draft ${model().nativeDraft}`,close:()=>go("closeDraft")}]:[]),
    ...(workflow().draftTarget?[{key:"resource-draft",title:workflow().creating?`New ${workflow().draftTarget?.kind||"resource"}`:`Draft: ${workflow().draftTarget?.title}`,label:"Resume resource draft",
      selected:!shellFull()&&generic()&&workflow().editing&&!covered(),edited:workflow().editDirty,
      select:()=>{go("closeUtility");generic.set(true);send("beginEdit");},
      closeLabel:`Close draft ${workflow().draftTarget?.title}`,
      close:()=>{ if(!workflow().editDirty) send("discardEdit"); else {go("closeUtility");generic.set(true);send("beginEdit");} }}]:[]),
  ];
  // Tabs stay in the order they opened; a new one joins at the end.
  const tabOrder = signal<string[]>([]);
  effect(() => {
    const keys=rawTabs().map(t=>t.key), o=untracked(tabOrder);
    const kept=o.filter(k=>keys.includes(k)), added=keys.filter(k=>!kept.includes(k));
    if(added.length||kept.length!==o.length) tabOrder.set([...kept,...added]);
  });
  const stripTabs = ():StripTab[] => {
    const o=tabOrder(), at=(k:string)=>{const i=o.indexOf(k);return i<0?o.length:i;};
    return rawTabs().map((t,i)=>({t,i})).sort((a,b)=>at(a.t.key)-at(b.t.key)||a.i-b.i).map(x=>x.t);
  };
  // Closing the selected tab selects its right-hand neighbour, else the left one.
  const neighbour = (key:string) => { const all=stripTabs(), i=all.findIndex(t=>t.key===key); return i<0 ? undefined : all[i+1]??all[i-1]; };
  const tabCount = () => stripTabs().length;
  // Each tab's frame in the strip, for scrolling the selected one into view.
  const tabFrames = signal<Record<string,TabFrame>>({});
  function tabFrame(key:string, f:TabFrame) {
    const old=untracked(tabFrames)[key];
    if(old&&old.x===f.x&&old.w===f.w) return;
    // Only open tabs keep a frame, so a reopened key never starts from a stale one.
    const open=new Set(untracked(stripTabs).map(t=>t.key)), next:Record<string,TabFrame>={[key]:f};
    for(const [k,v] of Object.entries(untracked(tabFrames))) if(k!==key&&open.has(k)) next[k]=v;
    tabFrames.set(next);
  }
  // The strip never shows a scrollbar: the selected tab scrolls into view, the
  // overflowing edges fade, and an overflow menu lists every open tab.
  let tabScroll: ScrollRef|undefined;
  const strip = signal({offset:0,content:0,size:0});
  // Compare the tabs with the lane they sit in (less its 8pt padding and the
  // capsule's 4pt), never with the strip itself, which the menu button narrows.
  const lane = signal(0);
  const overflow = () => lane() > 0 && strip().content > lane() - 24 + 1;
  // Scroll only when the selection, its frame or the strip's width changes: a
  // model update or the user's own scrolling never pulls the strip back.
  let revealed = "";
  function revealSelectedTab() {
    const t = stripTabs().find(t=>t.selected), f = t ? tabFrames()[t.key] : undefined, size = strip().size, over = overflow();
    const key = t&&f&&over ? `${t.key}|${f.x}|${f.w}|${size}` : "";
    if(key===revealed) return;
    revealed = key;
    if(!f || !tabScroll || !over || size <= 0) return;
    const offset = untracked(strip).offset, animated = !untracked(model).reduceMotion;
    if(f.x < offset) tabScroll.scrollTo({x:Math.max(0,f.x-12),animated});
    else if(f.x+f.w > offset+size) tabScroll.scrollTo({x:f.x+f.w-size+12,animated});
  }
  const stripMask = () => {
    if(!overflow()) return undefined;
    const st = strip(), left = st.offset > 1, right = st.offset + st.size < st.content - 1;
    return `linear-gradient(to right, ${left?"transparent 0%, black 6%":"black 0%"}, ${right?"black 94%, transparent 100%":"black 100%"})`;
  };
  // Shell sessions that are still running; closing one asks first, then the
  // session ends itself gracefully before its connection is dropped.
  const runningShells = signal<number[]>([]);
  // Ending a running shell asks in the app, drawn in the same frame: a system
  // sheet dims and animates first. Return or ⌘W again ends it, Esc keeps it.
  const confirmEnd = signal<number|null>(null);
  function keepSession() { confirmEnd.set(null); }
  function closeWorkTab(id:number) {
    const tab=model().tabs.find(t=>t.id===id);
    if(tab?.route==="shell"&&tab.shellId!=null&&runningShells().includes(tab.shellId)) {
      if(confirmEnd()===id) endConfirmed(); else confirmEnd.set(id);
      return;
    }
    closeTabNow(id);
  }
  function endConfirmed() { const id=confirmEnd(); confirmEnd.set(null); if(id!=null) closeTabNow(id); }
  effect(() => {
    const id=confirmEnd();
    if(id==null) return;
    // A shell that ends or closes by itself needs no confirmation.
    const tab=model().tabs.find(t=>t.id===id);
    if(!tab||tab.shellId==null||!runningShells().includes(tab.shellId)) { confirmEnd.set(null); return; }
  });
  function closeTabNow(id:number) {
    const shell=model().tabs.some(tab=>tab.id===id&&tab.route==="shell");
    // The last tab closes to Overview (the app's base, which has no tab).
    const close=()=>command.set({sequence:++sequence,action:"closeTab",tabId:id});
    const key=`t${id}`, next=!shell&&stripTabs().find(t=>t.key===key)?.selected ? neighbour(key) : undefined;
    // The neighbour shows first; the tab, no longer selected, closes on the next turn.
    if(next) { next.select(); setTimeout(close,0); } else close();
  }
  function closeListTab(id:number|null) {
    const key=listKey(id), wasActive=listSelectedFor(id), next=wasActive ? neighbour(key) : undefined;
    listTabs.set(listTabs().filter(l=>l.id!==id));
    if(wasActive) { if(next) next.select(); else go("overview"); }
  }
  function selectList(id:number|null) {
    if(listSelectedFor(id)) return;
    if(id==null) openCatalogue();
    else if(workflow().selectedType===id) showWorkflow(null);
    else { go("closeUtility"); generic.set(true); send("selectType",{id}); }
  }
  function closeActive() {
    if(cloudShown()){closeCloud();return;}
    if(connections.model().preview){connections.send("cancelImport");return;}
    if(connections.model().review){connections.send("cancelReview");return;}
    if(library.editing()){library.edit.set(null);return;}
    if(shellVisible() && (model().shellExpanded || model().shellFocused)) {
      const tab=model().tabs.find(t=>t.shellId===model().activeShell);
      if(tab) closeWorkTab(tab.id);
    } else if(settingsShown()) {
      closeSettings();
    } else if(libraryShown()) {
      if(canReturn())closeLibrary();
      else if(platform.os==="macos")appWindow.hide();
      else appWindow.close();
    } else if(forwardsOpen()) {
      // Forwards and Helm are pages like Settings: the tab behind them stays.
      forwardsOpen.set(false);
    } else if(helmOpen()) {
      helmOpen.set(false);
    } else if(generic()) {
      if(workflow().editing) send("closeEdit");
      else if(workflow().activePage!=null) closeResourceTab(workflow().activePage!);
      else closeListTab(workflow().selectedType??null);
    } else if(model().activeTab!=null) closeWorkTab(model().activeTab!);
    else if(platform.os==="macos") appWindow.hide();
    else appWindow.close();
  }
  keymap.bind("mod+w",closeActive,{when:"always"});
  // A Dock click brings back the window ⌘W hid.
  Application.on("reopen",()=>appWindow.focus());
  // Go to (⌘P): Recent resources, kinds and actions. New resource (⌘N) starts
  // a create draft for the list on screen.
  const goToOpen = signal(false);
  // Opening is idempotent: the menu shortcut and the key binding may both see ⌘P.
  // It opens on the refreshed Recent (or after 150 ms), so its rows are final.
  let goToPending = false;
  function showGoTo() { if(goToPending) { goToPending=false; goToOpen.set(true); } }
  function openGoTo() { if(goToOpen()||goToPending) return; goToPending=true; send("listRecent"); setTimeout(showGoTo,150); }
  effect(() => { workflow(); if(goToPending) showGoTo(); });
  const nativeType = (kind:string) => servedTypes(workflow()).find(t=>t.kind===kind&&(kind==="Pod"?!t.group:t.group==="apps"));
  function newResource(type?:{id:number}) {
    const shown = listSelected() ? workflow().selectedResource : !generic()&&model().route==="deployments" ? nativeType("Deployment") : !generic()&&model().route==="pods" ? nativeType("Pod") : null;
    const target = type ?? (shown && (shown as {creatable?:boolean}).creatable ? shown : undefined);
    const namespaces = listSelected()&&workflow().namespaces.length===1 ? workflow().namespaces : undefined;
    const nativeList = !listSelected()&&!generic()&&(model().route==="pods"||model().route==="deployments");
    go("closeUtility"); generic.set(true);
    send("newResource",{id:target?.id,namespaces,value:nativeList?"native":undefined});
  }
  function chooseGoTo(choice:GoToChoice) {
    switch(choice.kind) {
      case "recent": go("closeUtility"); generic.set(true); send("openRecent",{value:choice.uid}); break;
      case "type": openType(choice.type); break;
      case "native": nativeGo(choice.route); break;
      case "new": newResource(choice.type); break;
      case "connect": go("connect",choice.id); break;
      case "terminal": openTerminal(choice.copy); break;
      case "helm": showHelm(); if(choice.install) installPending.set(true); break;
      case "page":
        if(choice.page==="types") openCatalogue();
        else if(choice.page==="forwards") showForwards();
        else go(choice.page);
        break;
    }
  }
  // Open Terminal: the user's terminal on this connection's context, in the
  // namespace on screen when there is one.
  function terminalNamespace():string|undefined {
    if(generic()&&!workflow().editing) {
      const page=workflow().activePage!=null?workflow().pages.find(p=>p.id===workflow().activePage):null;
      if(page) return page.namespace;
      return workflow().namespaces.length===1?workflow().namespaces[0]:"";
    }
    return undefined;
  }
  function openTerminal(copy=false) { command.set({sequence:++sequence,action:copy?"copyTerminalEnv":"openTerminal",namespace:terminalNamespace()}); }
  const noticeDismissed = signal(0);
  const notice = () => { const n=model().terminalNotice; return n&&n.id!==noticeDismissed()?n:null; };
  effect(() => { const n=model().terminalNotice; if(n&&!n.failed) setTimeout(()=>{ if(model().terminalNotice?.id===n.id) noticeDismissed.set(n.id); },4000); });
  function importConfig(){if(!connectionDialog()&&!goToOpen()){go("connections");connections.send("addFiles");}}
  keymap.bind("mod+o",importConfig,{when:"always"});
  keymap.bind("mod+p",openGoTo,{when:"always"});
  // Tabs by keyboard, in strip order: ⌘1–⌘8 by position, ⌘9 the last, ⌘⇧] and
  // ⌘⇧[ the next and previous.
  function stepTab(by:number) { const all=stripTabs(); if(!all.length) return; const at=all.findIndex(t=>t.selected); all[((at<0?(by>0?-1:0):at)+by+all.length)%all.length].select(); }
  function nthTab(n:number) { const all=stripTabs(); if(!all.length) return; (n>=9?all[all.length-1]:all[n-1])?.select(); }
  keymap.bind("mod+shift+]",()=>stepTab(1),{when:"always"});
  keymap.bind("mod+shift+[",()=>stepTab(-1),{when:"always"});
  for(let n=1;n<=9;n++) keymap.bind(`mod+${n}`,()=>nthTab(n),{when:"always"});
  if(platform.os==="macos") keymap.bind("ctrl+`",()=>openTerminal(),{when:"always"});
  keymap.bind("mod+n",()=>newResource(),{when:"always"});
  Menu.setApplicationMenu([
    {label:"Kithscope",submenu:[{role:"about"},{type:"separator"},{label:"Settings",shortcut:"mod+,",onSelect:()=>go("settings")},{type:"separator"},{role:"hide"},{role:"hideOthers"},{role:"showAll"},{type:"separator"},{role:"quit"}]},
    {label:"File",submenu:[{label:"Import kubeconfig…",shortcut:"mod+o",onSelect:importConfig},{label:"Go to",shortcut:"mod+p",onSelect:openGoTo},{label:"New Resource",shortcut:"mod+n",onSelect:()=>newResource()},...(platform.os==="macos"?[{label:"Open Terminal",shortcut:"ctrl+`",onSelect:()=>openTerminal()}]:[]),{type:"separator"},{label:"Close Tab",shortcut:"mod+w",onSelect:closeActive}]},
    {label:"Edit",submenu:[{role:"undo"},{role:"redo"},{type:"separator"},{role:"cut"},{role:"copy"},{role:"paste"},{role:"selectAll"}]},
    {label:"Window",submenu:[{role:"minimize"},{role:"zoom"},{role:"toggleFullScreen"},{type:"separator"},{label:"Close Window",role:"close",shortcut:"mod+shift+w"}]},
    {label:"Help",submenu:[{label:"Kithscope Help",shortcut:"mod+/",onSelect:showHelp}]},
  ]);

  function closeResourceTab(id:number) {
    const key=`p${id}`, shown=!!stripTabs().find(t=>t.key===key)?.selected, next=shown ? neighbour(key) : undefined;
    const close=()=>send("closePage",{id});
    // The neighbour shows first; the page, no longer shown, closes on the next turn.
    // Without one, the last tab closes to Overview.
    if(next) { next.select(); setTimeout(close,0); }
    else { close(); if(shown) go("overview"); }
  }

  function go(action: WorkspaceAction, tabId?:number, container?:string, previous?:boolean, related?:string) {
    // Going anywhere else keeps the session; only closing answers the question.
    if(confirmEnd()!=null&&action!=="closeTab") confirmEnd.set(null);
    if(forwardsOpen()&&!forwardAction(action)) forwardsOpen.set(false);
    if(helmOpen()) helmOpen.set(false);
    if(goToOpen()) goToOpen.set(false);
    const shellTab=action==="selectTab"&&model().tabs.some(tab=>tab.id===tabId&&tab.route==="shell");
    if(action!=="settings"&&action!=="connections"&&action!=="closeUtility"&&action!=="closeSettings"&&!shellTab) generic.set(false);
    command.set({sequence:++sequence, action, tabId, container, previous, related});
  }
  function openGeneric(id:number|null, title:string) {
    go("closeUtility"); generic.set(true);
    if(!listTabs().some(l=>l.id===id)) listTabs.set([...listTabs(),{id,title}]);
  }
  const nodeType=()=>workflow().navigationTypes.find(type=>type.group===""&&type.kind==="Node");
  function openType(type:ResourceTypeView) { openGeneric(type.id,typeTitle(type)); send("selectType",{id:type.id}); }
  function openCatalogue(scope?:string) { openGeneric(null,"All resource types"); send("showCatalogue",{value:scope}); }
  // A resource a native inspector's link opened in its own tab is shown.
  let revealedPages = 0;
  effect(() => { const reveal=workflow().reveal; if(reveal===revealedPages) return; revealedPages=reveal; untracked(()=>{ go("closeUtility"); generic.set(true); }); });
  // Workload logs opened from the browser show in their tab.
  let shownLogs = 0;
  effect(() => { const logs=workflow().logs; if(logs===shownLogs) return; shownLogs=logs; untracked(()=>go("logs")); });
  const connections = useConnections();
  const library = useClusterLibrary(connections.model);
  const choosingCloud = signal(false);
  const cloudShown=()=>choosingCloud()||!!connections.model().cloud;
  const connectionDialog=()=>cloudShown()||!!connections.model().review||!!connections.model().preview||!!library.editing();
  function openCloud(){choosingCloud.set(true);}
  function closeCloud(){choosingCloud.set(false);connections.send("cloudCancel");}
  let previousStage="";
  effect(()=>{
    const stage=connections.model().cloud?.stage??"";
    if(!stage&&previousStage==="connecting")choosingCloud.set(false);
    previousStage=stage;
  });
  let managing=false;
  effect(()=>{
    const active=libraryShown()||settingsShown()&&section()==="connections";
    if(active&&!managing)untracked(()=>connections.send("refresh"));
    managing=active;
  });
  effect(()=>{if(!libraryShown())library.edit.set(null);});
  const hasTerminal=()=>platform.os==="macos"&&isConnected(model().connectionState)&&library.current()?.method!=="cli"&&library.current()?.method!=="browser";
  const currentConnection = () => model().connections.find(c=>c.live);
  const pickerState = () => model().connectionState;
  const pickerOpened = signal(Date.now()/1000);
  const lastUsed = (at:number) => {
    const minutes=Math.max(0,Math.floor((pickerOpened()-at)/60));
    if(minutes===0) return "just now";
    if(minutes<60) return `${minutes}m ago`;
    const hours=Math.floor(minutes/60);
    return hours<24?`${hours}h ago`:`${Math.floor(hours/24)}d ago`;
  };
  const pickerConnections = () => {
    const all=model().connections, current=currentConnection(), others=all.filter(c=>c!==current);
    const displayKey=(c:typeof all[number])=>JSON.stringify([c.name,c.badge,c.detail,c.scope]);
    const sources=new Map<string,typeof all>();
    for(const connection of all){
      const key=displayKey(connection);
      const peers=sources.get(key);
      if(peers) peers.push(connection);
      else sources.set(key,[connection]);
    }
    const filename=(file:string)=>file.split(/[/\\]/).pop()||file;
    const sourceFor=(c:typeof all[number])=>{
      const peers=sources.get(displayKey(c))??[];
      if(peers.length<2) return "";
      const otherFiles=peers.filter(peer=>peer.file!==c.file);
      const basename=filename(c.file);
      const file=otherFiles.some(peer=>filename(peer.file)===basename)?c.file:basename;
      const context=peers.length-otherFiles.length>1?c.context:"";
      return [otherFiles.length?file:"",context].filter(Boolean).join(" · ");
    };
    const recent=others.filter(c=>c.recent>0).sort((a,b)=>a.recent-b.recent).slice(0,3);
    const favorites=new Set(library.all().filter(c=>c.favorite).map(c=>c.id));
    return [...(current?[current]:[]),...recent,...others.filter(c=>!recent.includes(c))].map(c=>({
      value:String(c.id),title:c.name,badge:c.badge,tint:c.tint,detail:c.detail,scope:c.scope,source:sourceFor(c),file:c.file,
      favorite:favorites.has(c.id),
      group:c.live?"Current":recent.includes(c)?"Recent":filename(c.file),
      state:c.live?pickerState():undefined,lastUsed:!c.live&&c.lastUsed!=null?lastUsed(c.lastUsed):undefined,
    }));
  };
  // Hidden layers stay mounted (they keep forms, drafts and scroll) but leave the
  // keyboard focus order and the accessibility tree.
  const layer = (shown:boolean) => shown ? "" : "hidden";
  const logsEmpty = () => !generic()&&!model().settings&&!model().editing&&model().route==="logs"&&!model().session;
  const shellVisible = () => model().activeShell!==null&&!model().settings&&!model().editing&&!workflow().editing;
  const shellFull = () => shellVisible()&&model().shellExpanded;
  const nativeShown = () => !generic() && !model().settings && (model().editing || (model().route!=="overview" && model().route!=="shell" && !logsEmpty()));
  // Only under Overview, keep the native table laid out so returning to Pods
  // can reuse its viewport and cells. NSH's invisible blocks focus and presses.
  // InertWhen and accessibilityElementsHidden still apply to the whole pane.
  const nativeLayer = () => overviewShown() ? "invisible" : layer(nativeShown());
  effect(revealSelectedTab);
  return <Workspace command={command()} workAreaCovered={helmOpen()||forwardsOpen()||goToOpen()} onChange={({value}) => model.set(value)} class="flex-1 min-w-0"><Motion.Provider value={() => model().reduceMotion}><Solid.Provider value={() => model().reduceTransparency}><ResourceWorkflowHost active={generic()} command={workflowCommand()} onChange={({value})=>workflow.set(value)} onCounts={({value})=>replaceCounts(value)} onCount={({id,count})=>countSlot(id).set(count??null)} class="flex-1 min-w-0"><View class="flex flex-1 text-foreground" classList={{"bg-sidebar":model().reduceTransparency}} macos={model().reduceTransparency?undefined:{backdrop:{material:"sidebar",blending:"behindWindow",state:"followsWindowActiveState"}}}>
    <WorkspaceSidebar>
      {/* The window buttons keep their own lane (2pt in full screen, where the
          system hides them); the connection card sits under it at full width. */}
      <View desktop={{windowDrag:true}} class="shrink-0" style={{height:titleBar().left>0?30:2}}/>
      <If when={libraryShown()}><LibrarySidebar lib={library} settings={()=>go("settings")} help={showHelp} back={canReturn()?closeLibrary:undefined}/></If>
      <If when={settingsShown()}><SettingsSidebar section={section()} select={v=>section.set(v)} clusters={()=>go("connections")}/></If>
      <InertWhen when={model().settings}><View accessibilityElementsHidden={model().settings} class={`flex-1 min-h-0 ${layer(!model().settings)}`}>
      <View class="px-2 shrink-0"><ConnectionPicker label={model().connection}
        accessibilityLabel={model().connectionState?`${model().connection} · ${model().connectionState}`:model().connection}
        tooltip={[model().connection,pickerState(),currentConnection()?.detail].filter(Boolean).join(" · ")}
        badge={currentConnection()?.badge} tint={currentConnection()?.tint}
        subtitle={pickerState()==="Live"?"Connected":pickerState()?[pickerState(),currentConnection()?.detail].filter(Boolean).join(" · "):undefined}
        tone={connectionTone(model().connectionState)}
        connections={pickerConnections()}
        current={currentConnection()?String(currentConnection()!.id):null}
        onOpen={()=>{pickerOpened.set(Date.now()/1000);connections.send("refresh");}}
        onChoose={value=>value==="manage"?manageConnections():value==="all"?go("connections"):value==="disconnect"?connections.send("disconnect"):go("connect",Number(value))} /></View>
      <Scroll class="flex-1 min-h-0"><View class="px-2 gap-1 pt-2 pb-3">
        <Control compact align="start" weight="medium" label="Overview" icon="layout-dashboard" selected={!generic()&&model().route==="overview"&&!model().settings&&!helmOpen()&&!forwardsOpen()} onPress={() => go("overview")} />
        <ResourceNavigation countForKind={id=>countSlot(id)()} model={workflow()} fixture={model().overview.fixture} connected={workflow().state!=="Disconnected"||model().overview.fixture} active={generic()&&!model().settings&&!helmOpen()&&!forwardsOpen()} nativeRoute={model().settings||helmOpen()||forwardsOpen()?"":model().route} podCount={model().podCount} deploymentCount={model().deploymentCount} send={send} nativeGo={nativeGo}
          select={openType} discover={()=>openCatalogue("all")} />
        <Control compact align="start" weight="medium" label="Helm releases" icon="hexagon" selected={helmOpen()} onPress={()=>helmOpen()?helmOpen.set(false):showHelm()}>
          <If when={helm().failed>0}><Text accessibilityLabel={`${helm().failed} failed`} class={`${font.meta} tabular-nums text-destructive`}>{String(helm().failed)}</Text></If>
        </Control>
      </View></Scroll>
      <View class="p-2 border-t border-line gap-[2px]">
        <If when={model().forwards.length||model().recentForwards.length}>
          <Control align="start" weight="medium" label="Forwards" icon="arrow-left-right" selected={forwardsOpen()}
            accessibilityLabel={`Forwards · ${model().forwards.filter(f=>f.state==="live"||f.state==="starting").length} running`}
            onPress={()=>forwardsOpen()?forwardsOpen.set(false):showForwards()}>
            <If when={model().forwards.length}><Text class={`${font.meta} tabular-nums text-muted-foreground`}>{model().forwards.length}</Text></If>
            <If when={model().forwards.some(f=>f.state==="live")}><View accessibilityElementsHidden class="size-[7px] rounded-full bg-success shrink-0"/></If>
            <If when={model().forwards.some(f=>f.state==="failed"||f.state==="replaced")}><View accessibilityElementsHidden class="size-[7px] rounded-full bg-destructive shrink-0"/></If>
          </Control>
        </If>
        <Control align="start" weight="medium" label="Clusters" icon="layers" onPress={()=>go("connections")}/>
        <View class="flex-row items-center gap-1">
          <View class="flex-1 min-w-0"><Control align="start" weight="medium" label="Settings" tooltip="Settings (⌘,) · Help (⌘/)" icon="settings" selected={model().settings} onPress={() => go("settings")} /></View>
          <If when={update.state()}>{state=><AppUpdateButton state={state()} onPress={update.activate}/>}</If>
          <If when={hasTerminal()}><IconButton regular icon="square-terminal" label="Open Terminal" tooltip="Open Terminal (⌃`)" onPress={()=>openTerminal()}/></If>
        </View></View>
      </View></InertWhen>
    </WorkspaceSidebar>
    <View class="flex-1 min-w-0">
      <If when={model().settings}><View desktop={{windowDrag:true}} class="h-[6px] shrink-0"/></If>
      <View desktop={{windowDrag:true}} accessibilityElementsHidden={model().settings} class={`h-11 shrink-0 flex-row items-center pl-2 gap-2 pr-2 ${layer(!model().settings)}`}>
      <If when={!!model().connectionState}><Button accessibilityLabel="Show Overview" selected={overviewShown()} onPress={()=>go("overview")} class="h-7 rounded-full px-3 shrink-0 justify-center hover:bg-hover selected:border selected:border-line selected:bg-raised focus-visible:outline-2 focus-visible:outline-ring">
        <View class="flex-row items-center gap-[6px]"><WorkspaceIcon name="layout-dashboard" tone={overviewShown()?undefined:"muted"} class="size-3"/><Text class={font.caption} classList={{"text-foreground":overviewShown(),"text-muted-foreground":!overviewShown()}}>Overview</Text></View>
      </Button></If>
      <View class="flex-row flex-1 min-w-0 items-center" onLayout={({bounds})=>{if(lane()!==bounds.size.width)lane.set(bounds.size.width);}}>
        <If when={tabCount()>0}><View class="h-8 min-w-0 max-w-full flex-row items-center rounded-full p-[2px] shadow-sm"
          classList={{"bg-glass":!model().reduceTransparency,"bg-raised border border-line":model().reduceTransparency}}
          style={model().reduceTransparency?{}:{glassEffect:"regular",backdropFilter:"blur(24px) saturate(1.8)"}}>
        <Scroll horizontal scrollbar={false} ref={r=>{tabScroll=r;}} class="min-w-0 shrink" style={{maskImage:stripMask()}} contentClass="flex-row items-center"
          onScroll={e=>{const n={offset:e.offset.x,content:e.contentSize.width,size:e.size.width};const o=strip();if(o.offset!==n.offset||o.content!==n.content||o.size!==n.size)strip.set(n);}}
          onLayout={({bounds})=>{const o=strip();if(o.size!==bounds.size.width)strip.set({...o,size:bounds.size.width});}}>
        <Tabs testID="Work tabs" class="flex-row items-center gap-[2px]" indicatorClass={model().reduceMotion?null:`top-0 ${TAB_PILL} ${pillFill(model().reduceTransparency)}`}>
          <Each of={stripTabs()} key={tab=>tab.key}>{tab=><WorkTab tab={tab()} still={model().reduceMotion} solid={model().reduceTransparency} onFrame={f=>tabFrame(tab().key,f)}/>}</Each>
          <View class="w-0 h-0 shrink-0" onLayout={({bounds})=>{const o=strip();const c=bounds.origin.x;if(o.content!==c)strip.set({...o,content:c});}}/>
        </Tabs>
        </Scroll>
        <If when={overflow()}><TabsMenu entries={stripTabs()} /></If>
        </View></If>
      </View>
      <If when={!!model().connectionState}><Control compact label="Go to" accessibilityLabel="Go to a resource or action" icon="search" onPress={openGoTo}><Text class={`${font.meta} text-muted-foreground`}>⌘P</Text></Control></If>
      </View>
      {/* Content sits on one inset rounded panel above the window material. */}
      <View class="flex-1 min-w-0 min-h-0 mr-[6px] mb-[6px] rounded-xl overflow-hidden bg-background shadow-sm border border-line">
      <PodShellLayout class="flex-1 min-w-0 min-h-0">
      <InertWhen when={shellFull()}><View accessibilityElementsHidden={shellFull()} class={`flex-1 min-w-0 min-h-0 ${layer(!shellFull())}`}>
        <InertWhen when={!nativeShown()}><View accessibilityElementsHidden={!nativeShown()} class={`flex-1 min-w-0 ${nativeLayer()}`}><WorkspaceContent class="flex-1 min-w-0" />
        <Each of={model().resources} key={id=>id}>{id =>
          <InertWhen when={!(model().activeResource===id() && !model().settings && !model().editing)}><View accessibilityElementsHidden={!(model().activeResource===id() && !model().settings && !model().editing)} class={`absolute inset-0 bg-background ${layer(model().activeResource===id() && !model().settings && !model().editing)}`}>
            <ResourcePage id={id()} navigate={go} />
          </View></InertWhen>
        }</Each>
        <If when={model().resourceMessage}><View class="absolute bottom-0 inset-x-0 bg-warning-surface px-5 py-3 flex items-center gap-2"><WorkspaceIcon name="triangle-alert" class="size-4 shrink-0"/><Text class={`${font.caption} text-foreground flex-1`}>{model().resourceMessage}</Text></View></If>
        </View></InertWhen>
        <InertWhen when={!(generic()&&!model().settings)}><View accessibilityElementsHidden={!(generic()&&!model().settings)} class={`absolute inset-0 bg-background ${layer(generic()&&!model().settings)}`}><ResourceWorkflowPage countForKind={id=>countSlot(id)()} model={workflow()} send={send} openType={openType}/></View></InertWhen>
        <If when={logsEmpty()}><View class="absolute inset-0 bg-background px-5 py-6 gap-2 items-start">
          <Text role="header" class={`${font.display} text-foreground`}>Logs</Text>
          <Text class={`${font.section} text-foreground pt-2`}>No log sessions</Text>
          <View class="pt-2"><Control label="Open Pods" icon="box" onPress={()=>go("pods")}/></View>
        </View></If>
        <If when={libraryShown()}><View class="absolute inset-0 bg-background">
          <ClusterLibrary lib={library} model={connections.model()} send={connections.send} open={openCloud} manage={manageConnections} back={canReturn()?closeLibrary:undefined} covered={connectionDialog()||goToOpen()}/>
        </View></If>
        <If when={settingsMounted()}><InertWhen when={!settingsShown()}><View accessibilityElementsHidden={!settingsShown()} class={`absolute inset-0 bg-background ${layer(settingsShown())}`}><SettingsPage update={update} model={model()} close={closeSettings} section={section()} openCloud={openCloud} connections={connections.model()} sendConnections={connections.send} /></View></InertWhen></If>
        <If when={model().route==="overview"&&!generic()&&!model().settings&&!model().editing}>
          <View class="absolute inset-0 bg-background"><Overview sortNodes={(value,enabled)=>send("sortNodes",{value,enabled})} context={library.current()} identity={connections.model().identity} openTypes={()=>openCatalogue("cluster")} openNodes={nodeType()?()=>{const t=nodeType();if(t)openType(t);}:undefined} pageIssues={step=>send("pageAttention",{value:String(step)})} model={model()} cluster={workflow().summary} warnings={workflow().warnings} attention={workflow().attention} inspect={uid=>{go("closeUtility");generic.set(true);send("openAttention",{value:uid});}} openEvents={workflow().canonicalEventType!=null?()=>{const t=servedTypes(workflow()).find(t=>t.id===workflow().canonicalEventType);if(t)openType(t);}:undefined} navigate={go} /></View>
        </If>
        <InertWhen when={!helmOpen()}><View accessibilityElementsHidden={!helmOpen()} class={`absolute inset-0 bg-background ${layer(helmOpen())}`}>
          <HelmHost active={helmOpen()} command={helmCommand()} onChange={({value})=>helm.set(value)} class="flex-1 min-h-0"><HelmPage model={helm()} send={sendHelm} connected={isConnected(model().connectionState)}/></HelmHost>
        </View></InertWhen>
        <If when={forwardsOpen()}><ForwardsPage model={model()} navigate={(action,id)=>go(action,id)} close={()=>forwardsOpen.set(false)}/></If>
      </View></InertWhen>
      <PodShellDock active={shellVisible()} expanded={model().shellExpanded}>
        <Each of={model().shells} key={id=>id}>{id=>{
          const active=()=>shellVisible()&&model().activeShell===id();
          return <InertWhen when={!active()}><View accessibilityElementsHidden={!active()} class={`absolute inset-0 bg-background ${layer(active())}`}>
            <PodShellPage id={id()} active={active()} expanded={model().shellExpanded}
              onRunning={running=>{const others=runningShells().filter(s=>s!==id());const next=running?[...others,id()]:others;if(next.length!==runningShells().length||running!==runningShells().includes(id()))runningShells.set(next);}}
              onClose={()=>{
              const tab=model().tabs.find(t=>t.shellId===id());if(tab)closeWorkTab(tab.id);
            }}/>
          </View></InertWhen>;
        }}</Each>
      </PodShellDock>
      </PodShellLayout>
      {/* Instant: no system sheet, no dimmed window, no animation, drawn in the frame
          of the key. It sits under the tab strip; Esc keeps the session, Return or ⌘W
          again ends it. */}
      <If when={confirmEnd()!=null}><View class="absolute top-3 inset-x-0 items-center pointer-events-none">
        <View role="alert" class="w-[380px] max-w-full pointer-events-auto rounded-xl bg-popover border border-line shadow-lg px-4 pt-[14px] pb-3 gap-3">
          <View class="gap-1">
            <Text class={`${font.section} text-foreground`}>End shell session?</Text>
            <Text class={`${font.caption} text-muted-foreground`}>Anything still running in it will be stopped.</Text>
          </View>
          <View class="flex-row justify-end gap-2">
            <Control outlined compact label="Cancel" tooltip="Keep the session (Esc)" onPress={keepSession}/>
            <Control outlined compact variant="destructive" label="End session" tooltip="End session (↩ or ⌘W)" onPress={endConfirmed}/>
          </View>
        </View>
      </View></If>
      <If when={update.notice()?null:notice()}>{n=><View class="absolute bottom-3 inset-x-0 items-center pointer-events-none">
        <View role={n().failed?"alert":undefined} class="max-w-[560px] pointer-events-auto rounded-xl bg-popover border border-line shadow-lg pl-3 pr-1 py-1 flex-row items-center gap-2">
          <WorkspaceIcon name={n().failed?"triangle-alert":"check"} class="size-[14px] shrink-0"/>
          <Text class={`${font.caption} text-foreground flex-1 min-w-0 select-text`}>{n().text}</Text>
          <IconButton label="Dismiss" icon="x" onPress={()=>noticeDismissed.set(n().id)}/>
        </View>
      </View>}</If>
      <If when={update.notice()}>{reason=><AppUpdateNotice reason={reason()} onDismiss={()=>update.notice.set("")}/>}</If>
      <If when={goToOpen()}><GoTo model={model()} workflow={workflow()} choose={chooseGoTo} close={()=>goToOpen.set(false)}/></If>
      </View>
    </View>
    <ResourceOperations/>
    <SignIn/>
    {connections.host()}
    <If when={cloudShown()}><CloudConnect model={connections.model()} send={connections.send} close={closeCloud} connected={library.current()?.name??""}/></If>
    <If when={connections.model().preview}>{preview=><ImportPreview value={preview()} send={connections.send}/>}</If>
    <PluginReview model={connections.model()} send={connections.send}/>
    {/* Its keys bind last in the tree, so they outrank the workspace's own Return
        and Escape while the confirmation shows. */}
    <If when={confirmEnd()!=null}><ConfirmKeys onKey={({value})=>value==="enter"?endConfirmed():keepSession()}/></If>
  </View></ResourceWorkflowHost></Solid.Provider></Motion.Provider></Workspace>;
}
mount(App);
