import { computed, context, createMotion, signal, Text, View, type JSX, type ViewRef } from "nsh";
import { Button, Checkbox, Command, Dialog, Popover, Select, Tab, Tabs, type SelectItem } from "nsh/base";
import { WorkspaceIcon } from "kithscope/workspace";

export const Motion = context<() => boolean>(() => false);
/** Settings › Reduce transparency: menus and chrome draw solid, without glass or blur. */
export const Solid = context<() => boolean>(() => false);
/** One popup surface for every menu: frosted glass, or solid with Reduce transparency. */
export const popupSurface = (solid:boolean) => solid ? "bg-popover border border-line rounded-xl overflow-hidden p-1 shadow-xl" : "bg-popover/95 border border-line rounded-xl overflow-hidden p-1 shadow-xl";
/** One row look for every popup list and menu; Rust `presentation::MENU_ITEM` is the same string. */
export const MENU_ITEM = "h-[30px] px-2 justify-center text-foreground rounded-md focus:bg-hover disabled:opacity-50";
export const popupGlass = (solid:boolean) => solid ? {} : {glassEffect:"regular" as const,backdropFilter:"blur(24px) saturate(1.5)"};
/**
 * True inside a mounted but hidden layer. NSH keeps hidden buttons in the Tab
 * order, so shared controls disable themselves there: the layer keeps its state
 * and leaves the keyboard focus order. Nested providers combine with their parent.
 */
export const Inert = context<() => boolean>(() => false);
export function InertWhen(props:{when:boolean;children:JSX.Element}) {
  const outer=Inert();
  return <Inert.Provider value={()=>outer()||props.when}>{props.children}</Inert.Provider>;
}

/**
 * Semantic text styles (UI_DESIGN.md › Typography); Rust mirrors them in
 * `presentation::TextStyle`. Colour is separate: pair a style with a tone class.
 */
export const font = {
  /** Page title: Logs, a resource page, Edit and Review. */
  display: "text-[20px] leading-[26px] font-semibold",
  /** List header title, inspector resource name. */
  title: "text-[15px] leading-[20px] font-semibold",
  /** Section headings in pages, inspectors and Settings. */
  section: "text-[13px] leading-[18px] font-semibold",
  /** Table cells, fact values, control labels. */
  body: "text-[13px] leading-[18px]",
  /** Stress inside body: notice titles, container names. */
  bodyStrong: "text-[13px] leading-[18px] font-medium",
  /** Secondary lines, fact labels, descriptions, status text, section tabs. */
  caption: "text-[12px] leading-4",
  /** Selected section tab, compact outlined actions. */
  label: "text-[12px] leading-4 font-medium",
  /** Count badges, keyboard hints, session context. */
  meta: "text-[11px] leading-[14px]",
} as const;

/** Authored motion (UI_DESIGN.md › Motion); Reduce Motion makes every one immediate. */
export const motion = { control: 120, chevron: 150, menu: 120, surface: 180, exit: 100 } as const;

type ControlProps = {
  label: string;
  accessibilityLabel?: string;
  icon?: string;
  selected?: boolean;
  disabled?: boolean;
  onPress: () => void;
  children?: JSX.Element;
  compact?: boolean;
  align?: "start" | "center";
  tooltip?: string;
  outlined?: boolean;
  /** primary: the one action a surface is for. destructive: loses local work. */
  variant?: "primary" | "destructive";
  /** Emphasis for a label that names a place or an identity (sidebar roots, the connection). */
  weight?: "medium" | "semibold";
  /** Extra classes for the label (a minimum width where trailing parts would squeeze it away). */
  labelClass?: string;
  ref?: ViewRef | ((node: ViewRef) => void);
};

/** Shared compact desktop control: keyboard, focus and press behavior is NSH's. */
export function Control(props: ControlProps) {
  const reduced=Motion();
  const inert=Inert();
  // The selected item in a list of destinations (sidebar, Settings sections) reads heavier.
  const strong=()=>props.weight==="semibold"||(props.align==="start"&&!!props.selected&&!props.variant&&!props.outlined);
  return <Button ref={props.ref} accessibilityLabel={props.accessibilityLabel ?? props.label} selected={props.selected} disabled={props.disabled||inert()}
    style={{transitionProperty:"colors,opacity",transitionDuration:reduced()?0:motion.control,transitionTimingFunction:"ease-out"}}
    onPress={props.onPress} tooltip={props.tooltip}
    classList={{"h-[30px]":props.compact,"h-8":!props.compact,"shrink-0":props.align!=="start","border border-border px-2":props.outlined,"px-3":!props.outlined,
      "bg-primary text-primary-foreground hover:opacity-90 focus:outline-offset-2":props.variant==="primary",
      "text-destructive hover:bg-danger-surface focus:bg-danger-surface":props.variant==="destructive",
      "text-foreground hover:bg-hover focus:bg-hover selected:bg-selection selected:text-sidebar-accent-foreground":!props.variant}}
    class="items-center justify-center rounded-(--radius) focus:outline-2 focus:outline-ring active:opacity-80 disabled:opacity-50">
    <View class="h-full flex items-center justify-center gap-2 min-w-0 max-w-full" classList={{"w-full":props.align==="start"}}>
      <If when={props.icon}>{name => <WorkspaceIcon name={name()} inverse={props.variant==="primary"} class={props.outlined?"size-[14px] shrink-0":"size-4 shrink-0"} />}</If>
      <Text class={`${props.outlined?font.caption:font.body} shrink min-w-0 truncate ${props.labelClass??""}`} classList={{"text-primary-foreground":props.variant==="primary","text-destructive":props.variant==="destructive","text-sidebar-accent-foreground":!props.variant&&!!props.selected,"text-foreground":!props.variant&&!props.selected,"font-medium":(props.variant==="primary"||props.weight==="medium")&&!strong(),"font-semibold":strong(),"flex-1":props.align==="start"}}>{props.label}</Text>
      {props.children}
    </View>
  </Button>;
}

/** Section tabs share NSH keyboard/AX behavior and the reference's single underline:
 * the list's native indicator, which travels to a newly selected tab and lands at
 * once on first sight and on a re-layout (Kithscope Glass). Under Reduce motion the
 * selected tab draws the underline in place. */
export function SectionTabs(props:{items:{id:string;title:string;count?:number|null}[];value:string;onSelect:(id:string)=>void;prefix?:string;inset?:"page"|"inspector"}) {
  const inert=Inert();
  const reduced=Motion();
  return <Tabs indicatorClass={reduced()?null:"bottom-0 h-[2px] rounded-full bg-primary"} class="h-10 shrink-0 flex border-b border-line" classList={{"gap-[6px]":props.inset==="inspector"&&props.items.length>5,"gap-3":props.inset==="inspector"&&props.items.length>3&&props.items.length<=5,"gap-[22px]":props.inset!=="inspector"||props.items.length<=3,"px-5":props.inset!=="inspector","px-4":props.inset==="inspector"}}>
    <Each of={props.items} key={item=>item.id}>{item=><Tab
      accessibilityLabel={`${props.prefix??""}${item().id}`} selected={props.value===item().id} disabled={inert()} onPress={()=>props.onSelect(item().id)}
      classList={{"hover:text-foreground":props.value!==item().id,"selected:border-primary":reduced()}}
      class="h-[39px] justify-center border-b-2 border-transparent text-muted-foreground selected:text-primary focus:outline-2 focus:outline-offset-2 focus:outline-ring">
      <View class="h-full flex items-center gap-[6px]">
        <Text class={`${props.value===item().id?font.label:font.caption} ${props.value===item().id?"text-primary":"text-muted-foreground"}`}>{item().title}</Text>
        <If when={item().count!=null&&item().count!>0}><Text class={`${font.meta} tabular-nums px-[5px] rounded bg-card text-muted-foreground`}>{String(item().count)}</Text></If>
      </View>
    </Tab>}</Each>
  </Tabs>;
}

/** Collapsible's documented trigger is a focusable button-role view. */
export function Disclosure(props:{label:string;icon:string;expanded:boolean;onPress:()=>void}) {
  const reduced=Motion();
  const inert=Inert();
  return <View role="button" focusable={!inert()} accessibilityLabel={props.label} accessibilityState={{expanded:props.expanded}}
    onPress={props.onPress} class="h-[30px] px-3 flex items-center gap-2 rounded-(--radius) text-foreground hover:bg-hover focus:bg-hover focus:outline-2 focus:outline-ring active:opacity-80"
    style={{transitionProperty:"colors,opacity",transitionDuration:reduced()?0:motion.control}}>
    <WorkspaceIcon name={props.icon} class="size-4 shrink-0"/>
    <Text class={`${props.expanded?font.section:font.bodyStrong} text-foreground flex-1 min-w-0 truncate`}>{props.label}</Text>
    <WorkspaceIcon name="chevron-right" class="size-3 shrink-0" style={{rotate:props.expanded?"90deg":"0deg",transitionProperty:"transform",transitionDuration:reduced()?0:motion.chevron}}/>
  </View>;
}

/** A list's size beside its sidebar entry, updated in place; issues show as a red badge. */
export function ListCount(props:{total:number;issues?:number}) {
  return <View accessibilityElementsHidden class="flex-row items-center gap-[6px] shrink-0">
    <Text class={`${font.meta} tabular-nums text-muted-foreground`}>{props.total}</Text>
    <If when={(props.issues??0)>0}><View class="h-[18px] min-w-[18px] px-[5px] rounded-full items-center justify-center bg-destructive/12">
      <Text class={`${font.meta} font-semibold tabular-nums text-destructive`}>{props.issues}</Text>
    </View></If>
  </View>;
}
export function IconButton(props: { label: string; icon: string; disabled?:boolean; regular?:boolean; tooltip?:string; onPress: () => void }) {
  const reduced=Motion();
  const inert=Inert();
  return <Button accessibilityLabel={props.label} tooltip={props.tooltip??props.label} disabled={props.disabled||inert()} onPress={props.onPress}
    style={{transitionProperty:"colors,opacity",transitionDuration:reduced()?0:motion.control,transitionTimingFunction:"ease-out"}}
    class="size-7 items-center justify-center rounded-(--radius) text-muted-foreground hover:bg-hover focus:bg-hover focus:outline-2 focus:outline-ring active:opacity-80 disabled:opacity-50">
    <WorkspaceIcon name={props.icon} class={props.regular?"size-4":"size-3"} />
  </Button>;
}

/** The current value carries a leading check; focus keeps the hover fill alone. */
export function PopupLabel(props:{title:string;current:boolean;check?:boolean}) {
  const reduced=Motion();
  const entrance=createMotion(reduced()?undefined:{enter:"fadeIn",duration:motion.menu});
  return <View style={entrance.style} class="h-full w-full flex items-center gap-2 min-w-0">
    <If when={props.check!==false}><View class="size-3 shrink-0"><If when={props.current}><WorkspaceIcon name="check" class="size-3"/></If></View></If>
    <Text class={`${font.caption} text-foreground min-w-0 flex-1 truncate`}>{props.title}</Text>
  </View>;
}

/** App-styled native choice popup, including keyboard and dismissal behavior. */
export function Choice(props: {label:string;accessibilityLabel?:string;tooltip?:string;items:SelectItem[];value?:string|null;disabled?:boolean;outlined?:boolean;onChoose:(value:string)=>void}) {
  let trigger:ViewRef|undefined;
  const inert=Inert();
  const solid=Solid();
  return <Select accessibilityLabel={props.accessibilityLabel ?? props.label} items={props.items} value={props.value??null} disabled={props.disabled||inert()}
    onChange={({value})=>{if(value!==null)props.onChoose(value);}}
    onOpen={()=>{trigger?.focus();trigger?.blur();}}
    popupClass={popupSurface(solid())}
    popupStyle={{minWidth:160,maxWidth:640,...popupGlass(solid())}}
    listClass="max-h-[320px]" itemClass={MENU_ITEM}
    renderItem={entry=><PopupLabel title={entry.title} current={entry.value===(props.value??null)}/>}
    trigger={<Control ref={node=>{trigger=node;}} label={props.label} accessibilityLabel={props.accessibilityLabel} tooltip={props.tooltip} outlined={props.outlined} disabled={props.disabled} align="start" onPress={()=>{}}><WorkspaceIcon name="chevron-down" class="size-3 shrink-0" /></Control>} />;
}

/** A document's YAML or JSON format. */
export function FormatChoice(props:{format:string;accessibilityLabel:string;disabled?:boolean;onChoose:(value:string)=>void}) {
  return <Choice outlined label={props.format.toUpperCase()} accessibilityLabel={props.accessibilityLabel} value={props.format} disabled={props.disabled} items={[{value:"yaml",title:"YAML"},{value:"json",title:"JSON"}]} onChoose={props.onChoose}/>;
}

/** A long document's 32 KiB pages: Previous, the byte offset, Next. */
export function DocumentPager(props:{offset:number;total:number;next?:number|null;inset:string;onPage:(offset:number)=>void}) {
  return <If when={props.total>32768||props.offset>0}><View class={`${props.inset} py-2 flex items-center gap-2 border-t border-line`}>
    <Control compact label="Previous" accessibilityLabel="Previous document page" disabled={!props.offset} onPress={()=>props.onPage(Math.max(0,props.offset-32768))}/>
    <Text class={`${font.meta} tabular-nums text-muted-foreground flex-1 min-w-0 truncate`}>{props.offset} of {props.total} bytes</Text>
    <Control compact label="Next" accessibilityLabel="Next document page" disabled={props.next==null} onPress={()=>props.onPage(props.next??0)}/>
  </View></If>;
}

/** Up to two letters naming a cluster: "payments-ack" reads PA, "prod" PR. */
const initials=(name:string)=>{const words=name.split(/[^A-Za-z0-9]+/).filter(Boolean);return (words.length>1?words[0][0]+words[1][0]:(words[0]??"").slice(0,2)).toUpperCase();};
/** Provider tints for flavour badges: text, never a logo. */
const tints:Record<string,string>={
  eks:"bg-[#fcebdc] text-[#9a4a00] dark:bg-[#3b2a1b] dark:text-[#f7a85a]",
  aks:"bg-[#dfeefa] text-[#0b5cad] dark:bg-[#1b2f42] dark:text-[#7cb8f2]",
  gke:"bg-[#e3edfc] text-[#1a5fc4] dark:bg-[#1d2b42] dark:text-[#8ab4f8]",
  ack:"bg-[#ffeadb] text-[#b4480a] dark:bg-[#3d2617] dark:text-[#ff9a55]",
  tke:"bg-[#dcf0fb] text-[#00609c] dark:bg-[#17303f] dark:text-[#6cc4f5]",
  openshift:"bg-[#fbe0e1] text-[#b0141a] dark:bg-[#3d1d1f] dark:text-[#ff8080]",
  doks:"bg-[#dfeaff] text-[#0050c8] dark:bg-[#1b2a45] dark:text-[#7fb0ff]",
  lke:"bg-[#dff3e8] text-[#0b7a3e] dark:bg-[#183326] dark:text-[#6fd59c]",
  oke:"bg-[#fbe4dc] text-[#a3341a] dark:bg-[#3a221b] dark:text-[#f59a7e]",
  local:"bg-neutral-surface text-muted-foreground",
};
/** A context's tile: its flavour badge, else its name's initials. */
export function FlavourTile(props:{badge?:string;tint?:string;name:string;size?:"sm"|"md"|"lg"}) {
  const box=()=>props.size==="sm"?"size-6 rounded-[6px]":props.size==="lg"?"size-[34px] rounded-[8px]":"size-7 rounded-[7px]";
  const tone=()=>props.badge?(tints[props.tint??""]??tints.local):"bg-primary/15 text-primary";
  return <View accessibilityElementsHidden class={`${box()} shrink-0 items-center justify-center ${tone()}`}>
    <Text class={`${props.size==="sm"?"text-[9.5px] leading-[12px]":"text-[10.5px] leading-[14px]"} font-bold tracking-wide`}>{props.badge==="DOKS"?"DO":props.badge||initials(props.name)}</Text>
  </View>;
}

/**
 * The sidebar connection card and picker. The current context shows its
 * browsing state and other contexts show when they were last used.
 */
type PickerContext = {value:string;title:string;badge:string;tint:string;detail:string;scope:string;source:string;file:string;group:string;favorite?:boolean;state?:string;lastUsed?:string};

export function ConnectionPicker(props:{label:string;badge?:string;tint?:string;accessibilityLabel?:string;tooltip?:string;subtitle?:string;tone?:Tone;connections:PickerContext[];current?:string|null;onOpen?:()=>void;onChoose:(value:string)=>void}) {
  const inert=Inert(),solid=Solid();
  const open=signal(false),width=signal(0),query=signal("");
  const rows=computed(()=>new Map(props.connections.map(c=>[c.value,c])));
  const items=()=>props.connections.map(c=>({
    id:c.value,group:query().trim()?"Matches":c.group,checked:!!c.state,
    keywords:[c.file,c.title,c.badge,c.detail,c.scope],
    label:[c.title,c.badge,c.detail,c.scope,c.source,c.state,c.lastUsed?`Last used ${c.lastUsed}`:undefined].filter(Boolean).join(" · "),
  }));
  const show=(next:boolean)=>{
    open.set(next);
    if(next){query.set("");props.onOpen?.();}
  };
  const select=(value:string)=>{
    show(false);
    if(value!==props.current)props.onChoose(value);
  };
  const longMenu=()=>Math.max(width(),378);
  return <View class="w-full" onLayout={({bounds})=>{if(width()!==bounds.size.width)width.set(bounds.size.width);}}>
    <Popover placement="bottom" align="start" offset={4} open={open()&&!inert()} onOpenChange={({open})=>show(open)}
      popupClass={popupSurface(solid())} popupStyle={{width:longMenu(),...popupGlass(solid())}}
      trigger={<Button accessibilityLabel={props.accessibilityLabel ?? props.label} tooltip={props.tooltip} disabled={inert()} onPress={()=>{}}
        class="w-full h-[50px] px-[10px] rounded-[10px] bg-hover border border-line text-foreground hover:bg-hover focus:bg-hover focus:outline-2 focus:outline-ring active:opacity-80 disabled:opacity-50">
        <View class="h-full w-full flex-row items-center gap-2 min-w-0">
          <If when={props.badge} else={
            <View accessibilityElementsHidden class="size-7 shrink-0 rounded-[8px] items-center justify-center bg-muted-foreground/15">
              <WorkspaceIcon name="cluster" class="size-[17px]"/>
            </View>}>
            <FlavourTile name={props.label} tint={props.tint} badge={props.badge}/>
          </If>
          <View class="flex-1 min-w-0 gap-[1px]">
            <Text class={`${font.section} text-foreground truncate`}>{props.label}</Text>
            <If when={props.subtitle}><View class="flex-row items-center gap-[5px] min-w-0">
              <View accessibilityElementsHidden class={`size-[6px] rounded-full shrink-0 ${TONE_DOT[props.tone??"muted"]}`}/>
              <Text class={`${font.meta} text-muted-foreground truncate flex-1 min-w-0`}>{props.subtitle}</Text>
            </View></If>
          </View>
          <WorkspaceIcon name="chevrons-up-down" class="size-3 shrink-0 text-muted-foreground" />
        </View>
      </Button>}>
      <If when={open()}>
        <Command autoFocus filterable searchable accessibilityLabel="Switch cluster" searchAccessibilityLabel="Find a context"
          placeholder="Find a cluster or account…" query={query()} items={items()}
          onSelect={({id})=>select(id)} onQueryChange={({query:q})=>query.set(q)} onCancel={()=>show(false)}
          searchBarClass="h-[38px] flex-row items-center gap-2 mx-1 mt-1 mb-1 px-3 rounded-[8px] border border-line bg-neutral-surface"
          searchPrefix={<WorkspaceIcon name="search" tone="muted" class="size-4"/>}
          searchClass={`${font.body} flex-1 min-w-0 h-8 text-foreground`}
          listClass="max-h-[340px] min-h-0" itemClass="h-[46px] px-2 justify-center rounded-lg focus:bg-hover checked:bg-selection"
          groupClass={`${font.meta} font-semibold text-muted-foreground px-2 pt-[9px] pb-1`}
          renderItem={entry=>{
            const row=()=>rows().get(entry.id);
            const line=()=>[row()?.detail,row()?.scope,row()?.source].filter(Boolean).join(" · ")||row()?.file||"";
            return <If when={row()}>{v=>
              <View class="flex-row items-center gap-[10px] w-full min-w-0">
                <FlavourTile name={v().title} badge={v().badge} tint={v().tint}/>
                <View class="flex-1 min-w-0 gap-[1px]">
                  <Text class={`${font.bodyStrong} truncate`} classList={{"text-sidebar-accent-foreground":!!v().state,"text-foreground":!v().state}}>{v().title}</Text>
                  <Text tooltip={entry.label} class={`${font.meta} text-muted-foreground truncate`}>{line()}</Text>
                </View>
                <If when={v().state} else={<View class="flex-row gap-[6px] items-center shrink-0">
                  <If when={v().lastUsed}><Text class={`${font.meta} text-muted-foreground tabular-nums`}>{v().lastUsed}</Text></If>
                  <If when={v().favorite}><WorkspaceIcon name="star-fill" tone="warning" class="size-3"/></If>
                </View>}><WorkspaceIcon name="check" accent class="size-[14px]"/></If>
              </View>}
            </If>;
          }}
          empty={<View class="h-10 justify-center px-3"><Text class={`${font.caption} text-muted-foreground`}>No matching clusters</Text></View>}
          footer={<View class="mt-1 border-t border-line pt-1">
            <Control align="start" icon="layers" label="All clusters" onPress={()=>select("all")}/>
            <Control align="start" icon="settings" label="Manage connections" onPress={()=>select("manage")}/>
            <If when={props.current}><Control align="start" icon="logout" label="Disconnect" onPress={()=>select("disconnect")}/></If>
          </View>}/>
      </If>
    </Popover>
  </View>;
}

/**
 * One notice for every list, page and editor: inset, rounded, a title and an
 * optional detail. danger names a failure; plain is neutral information.
 */
/** A notice's own recovery buttons ("Sign in with AWS", Try again). */
export type NoticeAction={label:string;accessibilityLabel?:string;onPress:()=>void};
export function Notice(props: {message:string; danger?:boolean; warning?:boolean; detail?:string; trust?:string; label?:string; actions?:NoticeAction[]}) {
  const expanded=signal(false);
  const compact=()=>props.message.startsWith("Cannot watch ")&&!!props.trust;
  return <If when={props.message}><View accessibilityLabel={props.label} class="mx-3 mt-2 px-3 py-2 rounded-md flex items-start gap-[10px]"
    classList={{"bg-danger-surface":props.danger,"bg-warning-surface":!props.danger&&props.warning,"bg-card":!props.danger&&!props.warning}}>
    <If when={props.danger||props.warning}><View class="h-[18px] justify-center"><WorkspaceIcon name="triangle-alert" class="size-4 shrink-0"/></View></If>
    <View class="flex-1 min-w-0 gap-[2px]"><Text class={`${props.danger||props.warning?font.bodyStrong:font.body} text-foreground select-text`}>{compact()?`Live updates denied · ${props.trust}`:props.message}</Text>
      <If when={compact()?expanded():!!props.detail}><Text class={`${font.caption} text-muted-foreground select-text`}>{compact()?[props.message,props.detail].filter(Boolean).join(". "):props.detail}</Text></If>
      <If when={props.trust&&!compact()}><Text class={`${font.caption} text-foreground select-text`}>{props.trust}</Text></If></View>
    <If when={compact()}><Control compact label={expanded()?"Hide details":"Details"} onPress={()=>expanded.set(!expanded())}/></If>
    <Each of={props.actions??[]} key={a=>a.label}>{action=><View class="shrink-0"><Control compact outlined label={action().label} accessibilityLabel={action().accessibilityLabel} onPress={action().onPress}/></View>}</Each>
  </View></If>;
}

export type Tone = "success"|"warning"|"danger"|"muted";
/** A status dot's fill in each tone. */
export const TONE_DOT:Record<Tone,string> = {success:"bg-success",warning:"bg-warning",danger:"bg-destructive",muted:"bg-muted-foreground"};
/** A connection with a working client: Refreshing and Retrying keep it. */
export const isConnected = (state:string) => ["Live","Limited access","Refreshing","Retrying"].includes(state);
/** A connection's state as one tone: live, limited, in progress, or failed. */
export function connectionTone(state:string):Tone {
  return state==="Live"?"success":state==="Limited access"?"warning":["Connecting","Refreshing","Retrying"].includes(state)?"muted":"danger";
}
/** Mirrors Rust `presentation::classify_status`: one classifier for every status. */
export function statusTone(status:string):Tone {
  const s=status.trim();
  if(["Running","Available","Ready","Succeeded","Completed","Active","Bound","Complete","True","Healthy"].includes(s)) return "success";
  if(["Pending","Running · Not ready","Not ready","Progressing","ContainerCreating","PodInitializing","Terminating","Scaling","Suspended"].includes(s)) return "warning";
  if(["","Unknown","Not reported","Runtime unavailable","No health reported","No health conditions reported","Scaled to 0"].includes(s)) return "muted";
  return "danger";
}

/** Kithscope Glass status pill: a 6pt dot and words in one tone over a 12% wash of it
 * (Rust `presentation::status_text`), so state never relies on colour alone. */
export function StatusText(props:{label:string;tone:Tone}) {
  return <View class="h-5 pl-[7px] pr-2 flex items-center gap-[6px] shrink-0 rounded-full"
    classList={{"bg-success/12":props.tone==="success","bg-warning/12":props.tone==="warning","bg-destructive/12":props.tone==="danger","bg-muted-foreground/12":props.tone==="muted"}}>
    <View class={`size-[6px] rounded-full ${TONE_DOT[props.tone]}`}/>
    <Text class={`${font.label}`} classList={{"text-success":props.tone==="success","text-warning":props.tone==="warning","text-destructive":props.tone==="danger","text-muted-foreground":props.tone==="muted"}}>{props.label}</Text>
  </View>;
}

/** A count badge beside a title: tabular, quiet, and words when the count is unknown. */
function CountBadge(props:{value:string}) {
  return <View class="h-5 px-[6px] shrink-0 flex items-center justify-center rounded bg-card"><Text accessibilityLabel={`Count ${props.value}`} class={`${font.meta} tabular-nums text-muted-foreground shrink-0 truncate`}>{props.value}</Text></View>;
}

/**
 * The one scope header: title with its count beside it, then the joined scope and search, then
 * tools at the trailing edge. Native lists (Rust `resource_header`), generic
 * lists and resource pages share its height, gutter and type.
 */
export function ScopeHeader(props:{title:string;count?:string;children?:JSX.Element;tools?:JSX.Element}) {
  return <View accessibilityLabel="Resource header" class="h-12 shrink-0 px-5 flex items-center gap-[10px] border-b border-border">
    {/* One fixed 222pt lane (124 title + 10 + 88 count) keeps scope and search in
        place; inside it the count hugs its title and the rest stays invisible. */}
    <View class="w-[222px] shrink-0 flex items-center gap-2">
      <Text role="header" tooltip={props.title} class={`${font.title} text-foreground min-w-0 shrink truncate`}>{props.title}</Text>
      <If when={props.count}>{count=><CountBadge value={count()}/>}</If>
    </View>
    {props.children}
    {/* The scope bar grows to its cap first; the tools take the trailing edge. */}
    <View class="ml-auto shrink-0 flex-row items-center">{props.tools}</View>
  </View>;
}

/** A joined namespace and search bar, one field look: input boundary, card fill. */
export function ScopeBar(props:{children:JSX.Element}) {
  return <View class={`min-w-[260px] max-w-[540px] flex-1 ${SCOPE_BAR}`}>{props.children}</View>;
}
/** The scope pill's frame; Rust `presentation::SCOPE_BAR` is the same string. */
export const SCOPE_BAR="h-[30px] flex-row items-center rounded-[9px] border border-line bg-raised shadow-sm overflow-hidden";

/** A section: 24pt heading lane, 12 below it, 28 after. */
export function Section(props:{title:string;count?:number|null;children:JSX.Element;last?:boolean}) {
  return <View class="gap-3" classList={{"mb-7":!props.last}}>
    <View class="min-h-6 flex items-center gap-[6px]"><Text role="header" class={`${font.section} text-foreground`}>{props.title}</Text>
      <If when={props.count!=null}><Text class={`${font.meta} tabular-nums text-muted-foreground`}>{String(props.count)}</Text></If></View>
    {props.children}
  </View>;
}

/** A fact row: a structural label lane, the value selectable beside it. */
export function Fact(props:{label:string;value:string;mono?:boolean;tone?:Tone}) {
  return <View class="flex gap-3 py-[7px] border-b border-line">
    <View class="w-[128px] shrink-0"><Text class={`${font.caption} text-muted-foreground`}>{props.label}</Text></View>
    <View class="flex-1 min-w-0"><Text class={`${font.caption} select-text`} classList={{"font-mono":!!props.mono,"text-foreground":!props.tone,"text-destructive":props.tone==="danger","text-warning":props.tone==="warning"}}>{props.value}</Text></View>
  </View>;
}

/** A page's 52pt header (Settings, Forwards): its title, then trailing controls. */
export function PageHeader(props:{title:string;children?:JSX.Element}) {
  return <View class="h-[52px] shrink-0 flex-row items-center gap-2 pl-7 pr-[14px]">
    <Text role="header" class="text-[17px] leading-[22px] font-semibold tracking-tight text-foreground flex-1 min-w-0 truncate">{props.title}</Text>
    {props.children}
  </View>;
}

/** One modal sheet at a time: popover surface, 14pt radius, hairline border, soft shadow. */
export function Sheet(props:{label:string;width:string;class?:string;closeOnEscape?:boolean;onClose:()=>void;children:JSX.Element}) {
  return <Dialog open animation="none" accessibilityLabel={props.label} closeOnEscape={props.closeOnEscape??true} closeOnBackdropPress={false}
    onOpenChange={({open})=>{if(!open)props.onClose();}} backdropClass="bg-background opacity-80"
    class={`m-auto ${props.width} max-w-full p-5 gap-4 bg-popover border border-line rounded-[14px] shadow-xl ${props.class??""}`}>{props.children}</Dialog>;
}

/** A labelled checkbox row, as sheets use them. */
export function CheckOption(props:{label:string;accessibilityLabel?:string;checked:boolean;disabled?:boolean;onChange:(checked:boolean)=>void}) {
  return <Checkbox checked={props.checked} disabled={props.disabled} onChange={({checked})=>props.onChange(checked)} accessibilityLabel={props.accessibilityLabel??props.label}
    class="flex-row items-center gap-2 py-1 rounded-md focus:outline-2 focus:outline-ring disabled:opacity-50"
    indicatorClass="size-4 rounded-[4px] border border-border items-center justify-center checked:bg-primary checked:border-primary"
    indicator={<If when={props.checked}><WorkspaceIcon name="check" inverse class="size-3"/></If>}>
    <Text class={`${font.body} text-foreground`}>{props.label}</Text>
  </Checkbox>;
}

/** An empty or unavailable section says so in words. */
export function Empty(props:{message:string}) {
  return <Text class={`${font.caption} text-muted-foreground`}>{props.message}</Text>;
}
